//! Opt-in, stateless direct OpenAI turns. No website bridge, OAuth or remote
//! fallback, no change to the separate loopback-only chat.send service.
//! See parity/openai-direct.md for contracts, test scope and limitations.
use super::*;

const API: &str = "https://api.openai.com/v1";
const ASTRA: &str = "gpt-6.3-astra";
const MAX_OUTPUT: u64 = 128_000;
const MAX_RESPONSE: usize = 4 * 1024 * 1024;
const MAX_INPUT: usize = 16 * 1024 * 1024;
const MAX_CALLS: usize = 64;
const BAD_REPLY: &str = "invalid direct OpenAI response";
const BAD_OPTIONS: &str = "invalid or unsupported direct OpenAI request options";
const BAD_CHAIN: &str = "incomplete direct OpenAI tool continuation";
const PERSISTENT_ERROR: &str = "persistent requires the direct openai/gpt-6.3-astra Responses API";

// The model catalog is not a provider probe. Keep display names separate
// from sort keys so that adding a model cannot change the default provider.
pub(super) const PROFILES: &[(&str, &str)] = &[
    (ASTRA, "GPT-6.3 Astra"),
    ("gpt-6.2-astra", "GPT-6.2 Astra"),
    ("gpt-6.2-sol", "GPT-6.2 Sol"),
    ("gpt-6.1-terra", "GPT-6.1 Terra"),
    ("gpt-6-astra", "GPT-6 Astra"),
    ("gpt-6.1-sol", "GPT-6.1 Sol"),
    ("gpt-6-sol", "GPT-6 Sol"),
    ("gpt-6-luna", "GPT-6 Luna"),
];

fn levels(model: &str) -> &'static [&'static str] {
    match model {
        ASTRA => &["low", "medium", "high", "xhigh", "max"],
        "gpt-6.1-terra" | "gpt-6-sol" | "gpt-6-luna" => {
            &["off", "minimal", "low", "medium", "high", "xhigh", "max"]
        }
        _ => &["minimal", "low", "medium", "high", "xhigh", "max"],
    }
}

pub(super) fn enrich_catalog(row: &mut Value, model: &str, persistent: bool) {
    let Some((_, name)) = PROFILES.iter().find(|(id, _)| *id == model) else {
        return;
    };
    if row["name"] == model {
        row["name"] = json!(name);
    }
    if row["contextWindow"].is_null() {
        row["contextWindow"] = json!(1_050_000);
    }
    if row["reasoning"].is_null() {
        row["reasoning"] = json!(true);
    }
    row["contextTokens"] = json!(272_000_u64.min(row["contextWindow"].as_u64().unwrap_or(272_000)));
    row["input"] = json!(["text", "image"]);
    let mut choices = levels(model).to_vec();
    if model == ASTRA {
        row["input"] = json!(["text", "image", "document"]);
        row["serviceTiers"] = json!(["default", "priority"]);
        row["supportsFastMode"] = json!(true);
        if persistent {
            choices.push("persistent");
        }
    }
    row["thinkingLevels"] = json!(choices
        .into_iter()
        .map(|id| json!({"id":id,"label":id}))
        .collect::<Vec<_>>());
    row["thinkingDefault"] = json!("medium");
}

pub(super) fn is_responses(runtime: &ProviderRuntimeConfig) -> bool {
    runtime.api_mode.eq_ignore_ascii_case("openai-responses")
}

// Read the mode without materialising any API keys for listing / routing.
fn configured_mode(config: &Value, provider: &str) -> Option<String> {
    let entry = resolve_provider_entry_config(config, provider);
    read_provider_config_string(
        entry,
        entry.and_then(provider_config_options_object),
        &["api", "apiMode", "api_mode", "mode"],
        128,
    )
}

pub(super) fn responses_configured(config: &Value, provider: &str) -> bool {
    configured_mode(config, provider).is_some_and(|v| v.eq_ignore_ascii_case("openai-responses"))
}

pub(super) fn persistent_available(config: &Value) -> bool {
    responses_configured(config, "openai") && official_endpoint(config)
}

pub(super) fn pin_selection(config: &Value, provider: &str, model: &str) -> bool {
    responses_configured(config, provider)
        || (provider == "openai"
            && PROFILES.iter().any(|(id, _)| *id == model)
            && configured_mode(config, provider).is_none_or(|api| chat_api(&api))
            && official_endpoint(config))
}

fn official_endpoint(config: &Value) -> bool {
    let entry = resolve_provider_entry_config(config, "openai");
    read_provider_config_string(
        entry,
        entry.and_then(provider_config_options_object),
        &[
            "chatCompletionsUrl",
            "chat_completions_url",
            "chatEndpoint",
            "chat_endpoint",
            "baseUrl",
            "baseURL",
            "base_url",
            "url",
            "endpoint",
        ],
        2048,
    )
    .is_none_or(|v| v.trim_end_matches('/') == API)
}

#[derive(Debug, Clone)]
pub(super) struct SessionDefaults {
    pub(super) base: ModelChoice,
    pub(super) persistent_available: bool,
}
impl SessionDefaults {
    // Validate the post-edit state under the same lock as the mutation.
    pub(super) fn check(
        &self,
        current: Option<&SessionEntry>,
        model: &PatchValue<ModelOverridePatch>,
        level: &PatchValue<String>,
    ) -> Result<(), String> {
        let after = match level {
            PatchValue::Set(level) => Some(level.as_str()),
            PatchValue::Clear => None,
            PatchValue::Keep => current.and_then(|entry| entry.thinking_level.as_deref()),
        };
        let (provider, model) = match model {
            PatchValue::Set(patch) => (
                patch.provider_override.as_deref(),
                Some(patch.model_override.as_str()),
            ),
            PatchValue::Clear => (None, None),
            PatchValue::Keep => (
                current.and_then(|entry| entry.provider_override.as_deref()),
                current.and_then(|entry| entry.model_override.as_deref()),
            ),
        };
        let provider = provider.unwrap_or(&self.base.provider);
        let model = model.unwrap_or(&self.base.id);
        if after == Some("persistent")
            && !(self.persistent_available && provider == "openai" && model == ASTRA)
        {
            return Err(PERSISTENT_ERROR.into());
        }
        if provider == "openai"
            && model == ASTRA
            && after.is_some_and(|level| level != "persistent" && !levels(model).contains(&level))
        {
            return Err("invalid thinkingLevel for GPT-6.3 Astra".into());
        }
        Ok(())
    }
}

impl RpcDispatcher {
    pub(super) async fn openai_session_defaults(&self) -> SessionDefaults {
        let config = self.config.get_snapshot().await.config;
        let catalog = self.models.resolve_catalog(Some(&config));
        SessionDefaults {
            base: ModelRegistry::primary_model_from_catalog(&catalog),
            persistent_available: persistent_available(&config),
        }
    }
}

fn chat_api(api: &str) -> bool {
    matches!(
        normalize(api).as_str(),
        "openai-completions" | "openai-chat" | "openai-compatible"
    )
}
pub(super) fn direct_route(rt: &ProviderRuntimeConfig, model: &str) -> bool {
    is_responses(rt)
        || (rt.provider == "openai"
            && chat_api(&rt.api_mode)
            && rt.base_url.trim_end_matches('/') == API
            && PROFILES.iter().any(|(id, _)| *id == model))
}

// Canonical and camel-case aliases are alternatives, not two layers of
// policy. Reject conflicting inputs rather than silently choosing the last.
type Options = serde_json::Map<String, Value>;
fn take(map: &mut Options, keys: &[&str]) -> Result<Option<Value>, String> {
    let mut result = None;
    for key in keys {
        if let Some(value) = map.remove(*key) {
            if result.as_ref().is_some_and(|prev| prev != &value) {
                return Err(BAD_OPTIONS.into());
            }
            result = Some(value);
        }
    }
    Ok(result)
}

fn reasoning(model: &str, opts: &mut Options, level: Option<&str>) -> Result<String, String> {
    let mut raw = take(
        opts,
        &["reasoning_effort", "reasoningEffort", "thinkingLevel"],
    )?;
    if let Some(r) = opts.remove("reasoning") {
        if raw.is_some() {
            return Err(BAD_OPTIONS.into());
        }
        raw = Some(
            if r == json!({"experimental":{"persistent":{"deadline":"24h"}}}) {
                json!("persistent")
            } else if r
                .as_object()
                .is_some_and(|o| o.len() == 1 && o.contains_key("effort"))
            {
                r["effort"].clone()
            } else {
                return Err(BAD_OPTIONS.into());
            },
        );
    }
    let configured = raw
        .as_ref()
        .map(|v| v.as_str().ok_or(BAD_OPTIONS))
        .transpose()?;
    let value = level.or(configured).unwrap_or("medium");
    if value == "persistent" {
        return Ok(value.into());
    }
    let display = match value {
        "none" => "off",
        _ => value,
    };
    if !levels(model).contains(&display) {
        return Err(BAD_OPTIONS.into());
    }
    Ok(match display {
        "off" => "none",
        "minimal" => "low",
        other => other,
    }
    .to_owned())
}

fn common(
    opts: &mut Options,
    model: &str,
    responses: bool,
    has_tools: bool,
) -> Result<Value, String> {
    let mut body = json!({"model":model,"stream":false,"store":false});
    // No stateful/background continuation, sampling, nested tool overrides
    // or custom recipient fields can enter through requestDefaults.
    for key in ["stream", "store", "background"] {
        if opts.remove(key).is_some_and(|v| v != false) {
            return Err(BAD_OPTIONS.into());
        }
    }
    let parallel =
        take(opts, &["parallel_tool_calls", "parallelToolCalls"])?.unwrap_or(json!(true));
    if !parallel.is_boolean() {
        return Err(BAD_OPTIONS.into());
    }
    if has_tools {
        body["parallel_tool_calls"] = parallel;
    }
    if let Some(tier) = take(opts, &["service_tier", "serviceTier"])? {
        if !matches!(tier.as_str(), Some("default" | "priority")) {
            return Err(BAD_OPTIONS.into());
        }
        body["service_tier"] = tier;
    }
    if let Some(limit) = take(
        opts,
        &[
            "max_tokens",
            "maxTokens",
            "max_output_tokens",
            "max_completion_tokens",
        ],
    )? {
        if !limit
            .as_u64()
            .is_some_and(|n| (16..=MAX_OUTPUT).contains(&n))
        {
            return Err(BAD_OPTIONS.into());
        }
        body[if responses {
            "max_output_tokens"
        } else {
            "max_completion_tokens"
        }] = limit;
    }
    let mut verbosity = take(opts, &["text_verbosity", "textVerbosity", "verbosity"])?;
    let mut format = opts.remove("response_format");
    if let Some(mut text) = opts.remove("text") {
        let fields = text.as_object_mut().ok_or(BAD_OPTIONS)?;
        if let Some(v) = fields.remove("verbosity") {
            if verbosity.replace(v).is_some() {
                return Err(BAD_OPTIONS.into());
            }
        }
        if let Some(f) = fields.remove("format") {
            if !responses || format.is_some() {
                return Err(BAD_OPTIONS.into());
            }
            format = Some(f);
        }
        if !fields.is_empty() {
            return Err(BAD_OPTIONS.into());
        }
    }
    let verbosity = verbosity.unwrap_or(json!("low"));
    if !matches!(verbosity.as_str(), Some("low" | "medium" | "high")) {
        return Err(BAD_OPTIONS.into());
    }
    if responses {
        body["text"] = json!({"verbosity":verbosity});
    } else {
        body["verbosity"] = verbosity;
    }
    if let Some(mut f) = format {
        match f["type"].as_str() {
            Some("json_object" | "text") if f.as_object().is_some_and(|v| v.len() == 1) => {}
            Some("json_schema") => {
                if responses && f.get("json_schema").is_some() {
                    if f.as_object().is_none_or(|o| o.len() != 2) {
                        return Err(BAD_OPTIONS.into());
                    }
                    f = f["json_schema"].take();
                    if !f.is_object() || f.get("type").is_some() {
                        return Err(BAD_OPTIONS.into());
                    }
                    f["type"] = json!("json_schema");
                }
                let schema = if responses { &f } else { &f["json_schema"] };
                if !schema["schema"].is_object() || !schema["name"].is_string() {
                    return Err(BAD_OPTIONS.into());
                }
            }
            _ => return Err(BAD_OPTIONS.into()),
        }
        if responses {
            body["text"]["format"] = f;
        } else {
            body["response_format"] = f;
        }
    }
    if !opts.is_empty() {
        return Err(BAD_OPTIONS.into());
    }
    Ok(body)
}

pub(super) fn check_runtime(runtime: &ProviderRuntimeConfig, model: &str) -> Result<(), String> {
    if runtime.provider != "openai"
        || runtime.base_url.trim_end_matches('/') != API
        || !PROFILES.iter().any(|(id, _)| *id == model)
        || !runtime
            .auth_header_name
            .eq_ignore_ascii_case("authorization")
        || runtime.auth_header_prefix != "Bearer "
        || runtime.headers.iter().any(|(name, _)| {
            !matches!(
                name.to_ascii_lowercase().as_str(),
                "openai-organization" | "openai-project"
            )
        })
    {
        return Err(
            "direct OpenAI requires a supported model, official v1 endpoint and bearer auth".into(),
        );
    }
    if runtime.api_key.as_ref().is_none_or(|v| v.trim().is_empty()) {
        return Err("direct OpenAI API key required".into());
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) enum Endpoint {
    Responses,
    Chat,
    #[cfg(test)]
    Fixture(std::net::SocketAddr, bool),
}

pub(super) async fn post_json(
    runtime: &ProviderRuntimeConfig,
    target: Endpoint,
    payload: Value,
) -> Result<Value, String> {
    let body = serde_json::to_vec(&payload).map_err(|_| BAD_OPTIONS)?;
    if body.len() > MAX_INPUT {
        return Err("direct OpenAI turn input too large".into());
    }
    let endpoint = match target {
        Endpoint::Responses => format!("{API}/responses"),
        Endpoint::Chat => format!("{API}/chat/completions"),
        #[cfg(test)]
        Endpoint::Fixture(addr, responses) => {
            assert!(addr.ip().is_loopback());
            assert_eq!(runtime.api_key.as_deref(), Some("direct-fixture-key"));
            let suffix = if responses {
                "responses"
            } else {
                "chat/completions"
            };
            format!("http://{addr}/v1/{suffix}")
        }
    };
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .timeout(Duration::from_millis(runtime.timeout_ms.max(1_000)))
        .build()
        .map_err(|_| "direct OpenAI client unavailable")?;
    let mut req = client
        .post(endpoint)
        .bearer_auth(runtime.api_key.as_deref().ok_or(BAD_OPTIONS)?)
        .header("Content-Type", "application/json");
    for (name, value) in &runtime.headers {
        req = req.header(name, value);
    }
    let mut response = req
        .body(body)
        .send()
        .await
        .map_err(|_| "direct OpenAI request failed")?;
    if !response.status().is_success() {
        return Err(format!("direct OpenAI HTTP {}", response.status().as_u16()));
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_RESPONSE as u64)
    {
        return Err("direct OpenAI response too large".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| BAD_REPLY)? {
        if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE {
            return Err("direct OpenAI response too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| BAD_REPLY.to_owned())
}

pub(super) struct Turn<'a> {
    runtime: &'a ProviderRuntimeConfig,
    responses: bool,
    persistent: bool,
    body: Value,
    allowed: HashSet<String>,
    seen: HashSet<String>,
    pending: Vec<String>,
    cursor: usize,
    input: Vec<Value>,
    deadline: Option<String>,
    exhausted: bool,
}

impl<'a> Turn<'a> {
    pub(super) fn begin(
        runtime: &'a ProviderRuntimeConfig,
        model: &str,
        tools: &[Value],
        thinking: Option<&str>,
    ) -> Result<Option<Self>, String> {
        if !direct_route(runtime, model) {
            if thinking.is_some_and(|level| normalize(level) == "persistent") {
                return Err(PERSISTENT_ERROR.into());
            }
            return Ok(None);
        }
        check_runtime(runtime, model)?;
        let responses = is_responses(runtime);
        let mut opts = runtime.request_overrides.clone();
        let effort = reasoning(model, &mut opts, thinking)?;
        let persistent = effort == "persistent";
        if persistent && !(responses && model == ASTRA) {
            return Err(PERSISTENT_ERROR.into());
        }
        let mut body = common(&mut opts, model, responses, persistent || !tools.is_empty())?;
        let mut allowed = HashSet::new();
        let mut definitions = Vec::new();
        for definition in tools {
            let function = &definition["function"];
            let name = function["name"].as_str().ok_or(BAD_OPTIONS)?;
            if definition["type"] != "function" || !allowed.insert(name.to_owned()) {
                return Err(BAD_OPTIONS.into());
            }
            definitions.push(if responses {
                json!({"type":"function","name":name,"description":function["description"],
                    "parameters":function["parameters"],"strict":false})
            } else {
                definition.clone()
            });
        }
        if responses {
            body["include"] = json!(["reasoning.encrypted_content"]);
            if persistent {
                body["reasoning"] = json!({"experimental":{"persistent":{"deadline":"24h"}}});
                definitions.push(json!({"type":"clock"}));
            } else {
                body["reasoning"] = json!({"effort":effort});
            }
        } else {
            body["reasoning_effort"] = json!(effort);
        }
        if !definitions.is_empty() {
            body["tools"] = Value::Array(definitions);
            body["tool_choice"] = json!("auto");
        }
        Ok(Some(Self {
            runtime,
            responses,
            persistent,
            body,
            allowed,
            seen: HashSet::new(),
            pending: Vec::new(),
            cursor: 0,
            input: Vec::new(),
            deadline: None,
            exhausted: false,
        }))
    }

    // Consume only the assistant/tools suffix authored by the local loop.
    // Prior wire items (including encrypted reasoning, timing and clock
    // records) stay in this Turn, never in the public session transcript.
    fn request(&mut self, messages: &[Value]) -> Result<Value, String> {
        if self.exhausted || messages.is_empty() {
            return Err(BAD_CHAIN.into());
        }
        self.exhausted = true;
        let mut body = self.body.clone();
        if self.cursor == 0 {
            for m in messages {
                if !matches!(
                    m["role"].as_str(),
                    Some("user" | "assistant" | "system" | "developer")
                ) || !m["content"].is_string()
                    || m.get("tool_calls").is_some()
                {
                    return Err(BAD_CHAIN.into());
                }
            }
            if self.responses {
                self.input = messages.to_vec();
            }
        } else {
            let suffix = messages.get(self.cursor..).ok_or(BAD_CHAIN)?;
            if self.pending.is_empty()
                || suffix.len() != self.pending.len() + 1
                || suffix[0]["role"] != "assistant"
            {
                return Err(BAD_CHAIN.into());
            }
            let calls = suffix[0]["tool_calls"].as_array().ok_or(BAD_CHAIN)?;
            if calls.len() != self.pending.len() {
                return Err(BAD_CHAIN.into());
            }
            for ((id, out), call) in self.pending.iter().zip(&suffix[1..]).zip(calls) {
                if call["id"].as_str() != Some(id)
                    || out["role"] != "tool"
                    || out["tool_call_id"].as_str() != Some(id)
                    || !out["content"].is_string()
                {
                    return Err(BAD_CHAIN.into());
                }
                if self.responses {
                    self.input.push(
                        json!({"type":"function_call_output","call_id":id,"output":out["content"]}),
                    );
                }
            }
        }
        self.pending.clear();
        self.cursor = messages.len();
        if self.responses {
            body["input"] = Value::Array(self.input.clone());
        } else {
            body["messages"] = Value::Array(messages.to_vec());
        }
        Ok(body)
    }

    pub(super) async fn complete(
        &mut self,
        messages: &[Value],
        meter: &openai_meter::Meter,
        scope: &openai_meter::Scope,
    ) -> Result<OpenAiChatCompletionResponse, String> {
        let endpoint = if self.responses {
            Endpoint::Responses
        } else {
            Endpoint::Chat
        };
        self.send_to(endpoint, messages, meter, scope).await
    }

    // endpoint is selected solely by complete(); tests inject loopback.
    async fn send_to(
        &mut self,
        endpoint: Endpoint,
        messages: &[Value],
        meter: &openai_meter::Meter,
        scope: &openai_meter::Scope,
    ) -> Result<OpenAiChatCompletionResponse, String> {
        let payload = self.request(messages)?;
        let response = post_json(self.runtime, endpoint, payload).await?;
        // A completed HTTP exchange may consume tokens even if its model
        // output later fails validation. Count once per provider response.
        meter
            .record(
                scope,
                self.body["model"].as_str().ok_or(BAD_OPTIONS)?,
                self.body["service_tier"].as_str().unwrap_or("default"),
                &response,
            )
            .await;
        self.accept(response)
    }

    fn accept(&mut self, response: Value) -> Result<OpenAiChatCompletionResponse, String> {
        if !self.exhausted || self.cursor == 0 || !response["error"].is_null() {
            return Err(BAD_REPLY.into());
        }
        let message = if self.responses {
            self.parse_response(response)?
        } else {
            if !matches!(
                response["choices"][0]["finish_reason"].as_str(),
                Some("stop" | "tool_calls")
            ) {
                return Err(BAD_REPLY.into());
            }
            let reply: OpenAiChatCompletionResponse =
                serde_json::from_value(response).map_err(|_| BAD_REPLY)?;
            if reply.choices.len() != 1 {
                return Err(BAD_REPLY.into());
            }
            reply.choices.into_iter().next().ok_or(BAD_REPLY)?.message
        };
        if message.tool_calls.len() > MAX_CALLS
            || (message.tool_calls.is_empty()
                && extract_openai_message_text(message.content.as_ref()).is_none())
        {
            return Err(BAD_REPLY.into());
        }
        // Validate the entire batch before giving even the first call to
        // the runtime. ToolRuntimeHost still performs its normal checks.
        for call in &message.tool_calls {
            let id = call.id.as_ref().ok_or(BAD_REPLY)?;
            if id.is_empty()
                || id.len() > 128
                || !id.bytes().all(|b| b.is_ascii_graphic())
                || !self.seen.insert(id.clone())
                || !self.allowed.contains(&call.function.name)
                || !serde_json::from_str::<Value>(&call.function.arguments)
                    .is_ok_and(|v| v.is_object())
            {
                return Err(BAD_REPLY.into());
            }
            self.pending.push(id.clone());
        }
        self.exhausted = self.pending.is_empty();
        Ok(OpenAiChatCompletionResponse {
            choices: vec![OpenAiChatCompletionChoice { message }],
        })
    }

    fn parse_response(
        &mut self,
        mut response: Value,
    ) -> Result<OpenAiChatCompletionMessage, String> {
        if response["status"] != "completed"
            || !response["incomplete_details"].is_null()
            || response["store"] == true
        {
            return Err("direct OpenAI response was not completed statelessly".into());
        }
        let Value::Array(output) = response["output"].take() else {
            return Err(BAD_REPLY.into());
        };
        let mut calls = Vec::new();
        let mut chunks = Vec::new();
        let mut missing_state = false;
        for item in &output {
            if item.get("status").is_some_and(|s| s != "completed") {
                return Err(BAD_REPLY.into());
            }
            match item["type"].as_str() {
                Some("message") if item["role"] == "assistant" => {
                    for part in item["content"].as_array().ok_or(BAD_REPLY)? {
                        let text = match part["type"].as_str() {
                            Some("output_text") => part["text"].as_str(),
                            Some("refusal") => part["refusal"].as_str(),
                            _ => None,
                        }
                        .ok_or(BAD_REPLY)?;
                        chunks.push(text);
                    }
                }
                Some("function_call") => calls.push(OpenAiChatToolCall {
                    id: Some(item["call_id"].as_str().ok_or(BAD_REPLY)?.to_owned()),
                    function: OpenAiChatToolFunction {
                        name: item["name"].as_str().ok_or(BAD_REPLY)?.to_owned(),
                        arguments: item["arguments"].as_str().ok_or(BAD_REPLY)?.to_owned(),
                    },
                }),
                Some("reasoning") => {
                    missing_state |= item["encrypted_content"].as_str().is_none_or(str::is_empty)
                }
                Some("reasoning_deadline") if self.persistent => {
                    let value = item["deadline"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or(BAD_REPLY)?;
                    if self.deadline.as_ref().is_some_and(|old| old != value) {
                        return Err(BAD_CHAIN.into());
                    }
                    self.deadline = Some(value.to_owned());
                }
                Some("current_time_reminder" | "clock_call" | "clock_call_output")
                    if self.persistent => {}
                _ => return Err(BAD_REPLY.into()),
            }
        }
        let content = (!chunks.is_empty()).then(|| Value::String(chunks.join("")));
        if !calls.is_empty() {
            if missing_state || (self.persistent && self.deadline.is_none()) {
                return Err(BAD_CHAIN.into());
            }
            self.input.extend(output);
        }
        Ok(OpenAiChatCompletionMessage {
            content,
            tool_calls: calls,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::chat_reads::tests::{read, request};
    use super::super::tests::patch_config;
    use super::*;
    use tokio::net::TcpListener;

    fn runtime(api: &str, params: Value) -> ProviderRuntimeConfig {
        resolve_provider_runtime_config(
            &json!({"models":{"providers":{"openai":{
                "api":api,"apiKey":"direct-fixture-key","params":params
            }}}}),
            "openai",
        )
        .unwrap()
    }
    fn messages() -> Vec<Value> {
        vec![json!({"role":"user","content":"lookup"})]
    }
    fn tools() -> Vec<Value> {
        vec![openai_agent_tool_definition("read", "Inspect a file.")]
    }
    fn answer() -> Value {
        json!({"type":"message","role":"assistant","status":"completed",
        "content":[{"type":"output_text","text":"Ready"},{"type":"output_text","text":"."}]})
    }
    fn reply(output: Value) -> Value {
        json!({"status":"completed","output":output,"store":false})
    }
    fn call(id: &str) -> Value {
        json!({"type":"function_call","status":"completed","call_id":id,"id":format!("fc_{id}"),"name":"read","arguments":"{}"})
    }
    fn timing() -> Value {
        json!({"type":"reasoning_deadline","id":"rd_1","deadline":"2026-12-12T12:00:00Z","reason":"activated"})
    }
    fn append_outputs(messages: &mut Vec<Value>, message: &OpenAiChatCompletionMessage) {
        messages.push(build_openai_assistant_tool_call_message(
            None,
            &message.tool_calls,
        ));
        for c in &message.tool_calls {
            messages.push(json!({"role":"tool","tool_call_id":c.id,"content":"42"}));
        }
    }

    #[tokio::test]
    async fn pinned_profile_catalog_and_atomic_thinking_edits() {
        let rpc = RpcDispatcher::new();
        let key = "agent:main:session:profile";
        let create = json!({"key":key,"thinkingLevel":"persistent","model":"openai/gpt-6.3-astra"});
        assert!(matches!(
            request(&rpc, "sessions.create", create.clone()).await,
            RpcDispatchOutcome::Error { code: 400, .. }
        ));
        assert!(rpc.sessions.model_runtime_state(key).await.is_none());
        patch_config(
            &rpc,
            json!({"models":{"providers":{"openai":{"api":"openai-responses"}}}}),
        )
        .await;
        let catalog = read(
            &rpc,
            "models.list",
            json!({"provider":"openai","includeDetails":true}),
        )
        .await;
        let models = catalog["models"].as_array().unwrap();
        for (id, name) in PROFILES {
            let row = models.iter().find(|m| m["id"] == *id).unwrap();
            assert_eq!(row["name"], *name);
            assert_eq!(row["contextWindow"], 1_050_000);
            assert_eq!(row["contextTokens"], 272_000);
            assert_eq!(
                row["thinkingLevels"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|option| option["id"] == "persistent"),
                *id == ASTRA
            );
        }
        let created = read(&rpc, "sessions.create", create).await;
        println!("direct-fixture:{}", json!([catalog, created]));
        let state = rpc.resolve_session_model_failover(key).await;
        assert_eq!(state.thinking.as_deref(), Some("persistent"));
        assert!(state.fallback_providers.is_empty());
        for patch in [
            json!({"key":key,"model":"openai/gpt-6.2-astra"}),
            json!({"key":key,"model":"somewhere/gpt-6.3-astra"}),
            json!({"key":key,"thinkingLevel":"off"}),
            json!({"key":key,"thinkingLevel":"minimal"}),
        ] {
            assert!(matches!(
                request(&rpc, "sessions.patch", patch).await,
                RpcDispatchOutcome::Error { code: 400, .. }
            ));
            let entry = rpc.sessions.model_runtime_state(key).await.unwrap();
            assert_eq!(entry.model_override.as_deref(), Some(ASTRA));
            assert_eq!(entry.thinking.as_deref(), Some("persistent"));
        }
        read(
            &rpc,
            "sessions.patch",
            json!({"key":key,"model":"openai/gpt-6.2-sol","thinkingLevel":"high"}),
        )
        .await;
        let entry = rpc.sessions.model_runtime_state(key).await.unwrap();
        assert_eq!(entry.model_override.as_deref(), Some("gpt-6.2-sol"));
        assert_eq!(entry.thinking.as_deref(), Some("high"));
    }

    #[tokio::test]
    async fn unsupported_endpoint_cannot_fall_back_or_report_success() {
        let rpc = RpcDispatcher::new();
        let key = "agent:main:session:invalidroute";
        patch_config(&rpc,json!({"models":{"providers":{"openai":{
            "api":"openai-responses","apiKey":"direct-fixture-key","baseUrl":"https://invalid.invalid/v1",
            "allowUnauthenticated":true,"bridgeCandidates":["https://invalid.invalid"]
        }}}})).await;
        read(
            &rpc,
            "sessions.create",
            json!({"key":key,"model":"openai/gpt-6.3-astra"}),
        )
        .await;
        let dispatch = read(
            &rpc,
            "agent",
            json!({"idempotencyKey":"request-route","message":"hello",
            "sessionKey":key,"thinking":"persistent"}),
        )
        .await;
        assert_eq!(dispatch["runtime"]["executed"], false);
        assert!(dispatch["resolved"].get("fallbackProviders").is_none());
        assert_eq!(dispatch["runtime"]["selfHealing"]["enabled"], false);
        assert!(dispatch["runtime"]["selfHealing"].get("attempts").is_none());
        assert!(dispatch["runtime"]["reason"]
            .as_str()
            .is_some_and(|msg| msg.contains("official v1 endpoint")));
        let end = read(
            &rpc,
            "agent.wait",
            json!({"runId":"request-route","timeoutMs":1000}),
        )
        .await;
        assert_eq!(end["status"], "error");
        assert!(!end.to_string().contains("direct-fixture-key"));
        let replay = read(
            &rpc,
            "agent",
            json!({"idempotencyKey":"request-route","message":"hello",
            "sessionKey":key,"thinking":"persistent"}),
        )
        .await;
        assert_eq!(replay, json!({"runId":"request-route","status":"error"}));
    }

    #[test]
    fn bounded_aliases_fixed_efforts_and_structured_output() {
        let fmt = json!({"type":"json_schema","json_schema":{"name":"answer","strict":true,
            "schema":{"type":"object","properties":{},"additionalProperties":false}}});
        for api in ["openai-completions", "openai-responses"] {
            let rt = runtime(
                api,
                json!({"maxTokens":1024,"textVerbosity":"medium","parallelToolCalls":false,
                "serviceTier":"priority","response_format":fmt}),
            );
            for (model, _) in PROFILES {
                for level in levels(model) {
                    let mut turn = Turn::begin(&rt, model, &tools(), Some(level))
                        .unwrap()
                        .unwrap();
                    let body = turn.request(&messages()).unwrap();
                    assert_eq!(body["service_tier"], "priority");
                    assert_eq!(body["parallel_tool_calls"], false);
                    assert_eq!(body["store"], false);
                    assert_eq!(body["stream"], false);
                    let effort = match *level {
                        "off" => "none",
                        "minimal" => "low",
                        other => other,
                    };
                    if api == "openai-completions" {
                        assert_eq!(body["verbosity"], "medium");
                        assert_eq!(body["reasoning_effort"], effort);
                        assert_eq!(body["response_format"], fmt);
                        assert_eq!(body["max_completion_tokens"], 1024);
                        assert_eq!(body["messages"], json!(messages()));
                        assert_eq!(body["tools"], json!(tools()));
                    } else {
                        assert_eq!(body["text"]["verbosity"], "medium");
                        assert_eq!(body["reasoning"]["effort"], effort);
                        assert_eq!(body["max_output_tokens"], 1024);
                        assert_eq!(body["text"]["format"]["name"], "answer");
                        assert_eq!(
                            body["text"]["format"]["schema"],
                            fmt["json_schema"]["schema"]
                        );
                        assert_eq!(body["input"], json!(messages()));
                        assert_eq!(body["tools"][0]["name"], "read");
                        assert!(body["tools"][0].get("function").is_none());
                    }
                }
            }
        }
    }

    #[test]
    fn deny_foreign_routes_calls_controls_and_silent_downgrades() {
        assert!(pin_selection(&json!({}), "openai", ASTRA));
        assert!(!pin_selection(&json!({}), "openai", "gpt-5.3"));
        assert!(!pin_selection(
            &json!({"models":{"providers":{"openai":{"baseUrl":"https://example.invalid/v1"}}}}),
            "openai",
            ASTRA
        ));
        let mut rt = runtime("openai-responses", json!({}));
        for model in [
            "gpt-6.3-astra-preview",
            "gpt-6.2-astra",
            "gpt-6-sol",
            "gpt-5.3",
        ] {
            assert!(Turn::begin(&rt, model, &[], Some("persistent")).is_err());
        }
        for opts in [
            json!({"service_tier":"ultrafast"}),
            json!({"temperature":0.2}),
            json!({"top_p":0.5}),
            json!({"store":true}),
            json!({"stream":true}),
            json!({"background":true}),
            json!({"include":[]}),
            json!({"parallel_tool_calls":false,"parallelToolCalls":true}),
            json!({"model":"other"}),
            json!({"reasoning_effort":"off"}),
            json!({"max_output_tokens":128001}),
            json!({"previous_response_id":"other"}),
            json!({"conversation":"other"}),
            json!({"tools":[{"type":"web_search"}]}),
            json!({"input":[]}),
            json!({"truncation":"auto"}),
            json!({"reasoning":{"experimental":{"persistent":{"deadline":"1h"}}}}),
            json!({"reasoning":{"experimental":{"persistent":{"deadline":"24h"}},"effort":"high"}}),
        ] {
            rt.request_overrides = opts.as_object().unwrap().clone();
            assert!(Turn::begin(&rt, ASTRA, &[], None).is_err(), "{opts}");
        }
        rt.request_overrides.clear();
        for url in [
            "https://api.openai.com/v1?x",
            "http://api.openai.com/v1",
            "https://api.openai.com.example.org/v1",
            "https://chatgpt.com",
            "https://api.openai.com@other/v1",
        ] {
            rt.base_url = url.into();
            assert!(Turn::begin(&rt, ASTRA, &[], None).is_err());
        }
        rt.base_url = API.into();
        rt.api_key = None;
        assert!(Turn::begin(&rt, ASTRA, &[], None).is_err());
        let mut rt = runtime("openai-completions", json!({}));
        assert!(Turn::begin(&rt, ASTRA, &[], Some("persistent")).is_err());
        rt.provider = "openai-codex".into();
        assert!(Turn::begin(&rt, ASTRA, &[], None).unwrap().is_none());
        rt.api_mode = "openai-responses".into();
        assert!(Turn::begin(&rt, ASTRA, &[], Some("persistent")).is_err());
        rt.provider = "openai".into();
        rt.headers.push(("Authorization".into(), "fixture".into()));
        assert!(Turn::begin(&rt, ASTRA, &[], None).is_err());
    }

    #[tokio::test]
    async fn persistent_replays_all_wire_items_and_only_new_tool_outputs() {
        let rt = runtime("openai-responses", json!({}));
        let mut turn = Turn::begin(&rt, ASTRA, &tools(), Some("persistent"))
            .unwrap()
            .unwrap();
        let mut context = messages();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = Endpoint::Fixture(listener.local_addr().unwrap(), true);
        let outputs = json!([
            timing(),
            {"type":"current_time_reminder","id":"ctr_1","current_time":"2026-12-11T12:00:00Z"},
            {"type":"clock_call","id":"cc_1","call_id":"time"},
            {"type":"clock_call_output","id":"cco_1","call_id":"time","output":"2026-12-11T12:00:01Z"},
            {"type":"reasoning","id":"rs_1","summary":[],"encrypted_content":"opaque-test-state"},
            call("call_1"),call("call_2")
        ]);
        let meter = openai_meter::Meter::default();
        let scope = openai_meter::Scope::test();
        let exchange = async {
            let (wire, completion) = tokio::join!(
                local_chat::tests::fixture_contract(
                    &listener,
                    reply(outputs.clone()),
                    Some("responses")
                ),
                turn.send_to(endpoint, &context, &meter, &scope)
            );
            let choices = completion.unwrap().choices;
            assert_eq!(choices[0].message.tool_calls.len(), 2);
            assert!(choices[0].message.content.is_none());
            append_outputs(&mut context, &choices[0].message);
            assert!(!json!(context).to_string().contains("opaque-test-state"));
            let (next, completion) = tokio::join!(
                local_chat::tests::fixture_contract(
                    &listener,
                    reply(json!([answer()])),
                    Some("responses")
                ),
                turn.send_to(endpoint, &context, &meter, &scope)
            );
            assert_eq!(
                completion.unwrap().choices[0].message.content,
                Some(json!("Ready."))
            );
            assert!(turn.request(&context).is_err());
            (wire.unwrap(), next.unwrap())
        };
        let (wire, next) = tokio::time::timeout(Duration::from_secs(5), exchange)
            .await
            .unwrap();
        let charged = meter
            .report(&resolve_usage_window(None, None, None), Some("main"))
            .await;
        assert_eq!(charged["totals"]["requests"], 2);
        assert_eq!(charged["totals"]["missingCostEntries"], 2);
        for body in [&wire, &next] {
            assert_eq!(body["store"], false);
            assert_eq!(body["parallel_tool_calls"], true);
            assert_eq!(body["text"]["verbosity"], "low");
            assert_eq!(
                body["reasoning"],
                json!({"experimental":{"persistent":{"deadline":"24h"}}})
            );
            assert_eq!(body["include"], json!(["reasoning.encrypted_content"]));
            assert_eq!(body["tools"].as_array().unwrap().len(), 2);
            assert_eq!(body["tools"][1], json!({"type":"clock"}));
            for field in [
                "previous_response_id",
                "messages",
                "reasoning_effort",
                "top_p",
                "temperature",
                "conversation",
            ] {
                assert!(body.get(field).is_none());
            }
        }
        let mut expected = messages();
        expected.extend(outputs.as_array().unwrap().clone());
        expected.extend(
            ["call_1", "call_2"]
                .map(|id| json!({"type":"function_call_output","call_id":id,"output":"42"})),
        );
        assert_eq!(next["input"], json!(expected));
        println!("responses-wire-fixture:{}", json!([wire, next]));
    }

    #[tokio::test]
    async fn official_chat_uses_chat_fields_and_no_empty_tool_options() {
        let rt = runtime("openai-completions", json!({}));
        let mut turn = Turn::begin(&rt, ASTRA, &[], None).unwrap().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = Endpoint::Fixture(listener.local_addr().unwrap(), false);
        let context = messages();
        let meter = openai_meter::Meter::default();
        let scope = openai_meter::Scope::test();
        let exchange = async {
            tokio::join!(
                local_chat::tests::fixture_contract(
                    &listener,
                    json!({"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"ok"}}],
                        "usage":{"prompt_tokens":1000,"completion_tokens":10,"total_tokens":1010},"service_tier":"priority"}),
                    Some("chat/completions")
                ),
                turn.send_to(endpoint, &context, &meter, &scope)
            )
        };
        let (wire, result) = tokio::time::timeout(Duration::from_secs(5), exchange)
            .await
            .unwrap();
        let charged = meter
            .report(&resolve_usage_window(None, None, None), Some("main"))
            .await;
        assert_eq!(charged["totals"]["requests"], 1);
        assert_eq!(charged["totals"]["totalTokens"], 1010);
        assert!((charged["summary"]["totalCost"].as_f64().unwrap() - 0.0168).abs() < 1e-10);
        assert_eq!(
            wire.unwrap(),
            json!({"model":ASTRA,"messages":context,"stream":false,
            "store":false,"reasoning_effort":"medium","verbosity":"low"})
        );
        assert_eq!(
            result.unwrap().choices[0].message.content,
            Some(json!("ok"))
        );
    }

    #[test]
    fn validate_entire_batch_before_releasing_calls() {
        let rt = runtime("openai-responses", json!({}));
        let mut bad_name = call("call_b");
        bad_name["name"] = json!("unapproved");
        let mut bad_json = call("call_b");
        bad_json["arguments"] = json!("not-json");
        for response in [
            reply(json!([timing(), call("call_a"), bad_name])),
            reply(json!([timing(), call("call_a"), bad_json])),
            reply(json!([timing(), call("call_a"), call("call_a")])),
            reply(json!([timing(),{"type":"reasoning","summary":[]},call("call_a")])),
            reply(json!([timing(),{"type":"unexpected_action"}])),
            reply(json!([call("missing_deadline")])),
            json!({"status":"incomplete","incomplete_details":{"reason":"reasoning_deadline_exceeded"},"output":[answer()]}),
            json!({"status":"failed","error":{"message":"sensitive-provider-text"}}),
            json!({"status":"completed","store":true,"output":[answer()]}),
            json!({"status":"completed","output":[]}),
        ] {
            let mut turn = Turn::begin(&rt, ASTRA, &tools(), Some("persistent"))
                .unwrap()
                .unwrap();
            turn.request(&messages()).unwrap();
            assert!(!turn
                .accept(response)
                .unwrap_err()
                .contains("sensitive-provider-text"));
            assert!(turn.request(&messages()).is_err());
        }
    }

    #[test]
    fn lost_or_reordered_results_reused_ids_and_deadline_resets_stop_replay() {
        let rt = runtime(
            "openai-responses",
            json!({"reasoning":{"experimental":{"persistent":{"deadline":"24h"}}}}),
        );
        for defect in ["lost", "order", "reuse", "deadline"] {
            let mut turn = Turn::begin(&rt, ASTRA, &tools(), None).unwrap().unwrap();
            let mut context = messages();
            turn.request(&context).unwrap();
            let completion = turn
                .accept(reply(json!([timing(), call("first"), call("second")])))
                .unwrap();
            append_outputs(&mut context, &completion.choices[0].message);
            match defect {
                "lost" => {
                    context.pop();
                    assert!(turn.request(&context).is_err());
                }
                "order" => {
                    context.swap(2, 3);
                    assert!(turn.request(&context).is_err());
                }
                "reuse" => {
                    turn.request(&context).unwrap();
                    assert!(turn.accept(reply(json!([call("first")]))).is_err());
                }
                _ => {
                    turn.request(&context).unwrap();
                    assert!(turn.accept(reply(json!([{"type":"reasoning_deadline","deadline":"changed"},call("third")]))).is_err());
                }
            }
        }
    }
}
