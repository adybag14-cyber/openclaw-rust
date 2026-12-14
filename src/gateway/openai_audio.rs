//! Explicit, inline-only OpenAI Astra transcription for edge.voice.transcribe.
//! Never fetch a URL or upload a server-side path. All other providers use
//! the original offline implementation, never a fallback for this action.
use super::*;

const MAX_AUDIO: usize = 4 * 1024 * 1024;
const FAILURE: &str = "Astra did not return a complete transcript";

fn mime(value: &str) -> Option<&'static str> {
    match value
        .split(';')
        .next()?
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "audio/wav" | "audio/x-wav" | "audio/wave" => Some("audio/wav"),
        "audio/mpeg" | "audio/mp3" => Some("audio/mpeg"),
        "audio/mp4" | "audio/m4a" | "audio/x-m4a" => Some("audio/mp4"),
        "audio/ogg" => Some("audio/ogg"),
        "audio/webm" => Some("audio/webm"),
        _ => None,
    }
}

fn build(params: EdgeVoiceTranscribeParams) -> Result<(Value, Option<String>), &'static str> {
    let model = params.model.as_deref().unwrap_or_default().trim();
    if params.provider.as_deref().map(str::trim) != Some("openai")
        || !matches!(model, "gpt-6.3-astra" | "openai/gpt-6.3-astra")
    {
        return Err("inline audio requires explicit openai and gpt-6.3-astra");
    }
    if params.audio_path.is_some() {
        return Err("direct audio does not accept paths or URLs");
    }
    let format = params
        .mime_type
        .as_deref()
        .and_then(mime)
        .ok_or("expected a WAV, MP3, M4A, OGG or WebM audio MIME type")?;
    let data = params.audio_base64.ok_or("audioBase64 is required")?;
    if data.is_empty()
        || data.len() > 4 * MAX_AUDIO.div_ceil(3)
        || !BASE64_STANDARD
            .decode(&data)
            .is_ok_and(|v| !v.is_empty() && v.len() <= MAX_AUDIO)
    {
        return Err("invalid or oversized audioBase64 (4 MiB decoded limit)");
    }
    let mut text=String::from("Transcribe the recording verbatim. Return only the transcript, or an empty string if there is no speech.");
    let language = params
        .language
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "auto");
    if let Some(lang) = language {
        if lang.len() > 32
            || !lang
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | ' ' | '_'))
        {
            return Err("invalid transcription language");
        }
        text.push_str("\nLanguage: ");
        text.push_str(lang);
    }
    if let Some(hint) = params
        .hint_text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if hint.len() > 4096 || hint.chars().any(char::is_control) {
            return Err("invalid transcription hint");
        }
        text.push_str("\nSpelling and context: ");
        text.push_str(hint);
    }
    let body = json!({"model":"gpt-6.3-astra","store":false,"input":[{
        "role":"user","content":[{"type":"input_audio","audio_url":format!("data:{format};base64,{data}")},
        {"type":"input_text","text":text}]
    }]});
    Ok((body, language.map(str::to_owned)))
}

fn transcript(reply: &Value) -> Result<String, &'static str> {
    if reply["status"] != "completed"
        || !reply["error"].is_null()
        || !reply["incomplete_details"].is_null()
        || reply["store"] == true
    {
        return Err(FAILURE);
    }
    let mut parts = Vec::new();
    for item in reply["output"].as_array().ok_or(FAILURE)? {
        if item["type"] == "reasoning" {
            continue;
        }
        if item["type"] != "message"
            || item["status"] != "completed"
            || item.get("role").is_some_and(|v| v != "assistant")
        {
            return Err(FAILURE);
        }
        for part in item["content"].as_array().ok_or(FAILURE)? {
            if part["type"] != "output_text" {
                return Err(FAILURE);
            }
            parts.push(part["text"].as_str().ok_or(FAILURE)?);
        }
    }
    if parts.is_empty() {
        return Err(FAILURE);
    }
    Ok(parts.concat().trim().to_owned())
}

impl RpcDispatcher {
    pub(super) async fn transcribe_astra(
        &self,
        params: EdgeVoiceTranscribeParams,
    ) -> RpcDispatchOutcome {
        let (body, language) = match build(params) {
            Ok(v) => v,
            Err(err) => return RpcDispatchOutcome::bad_request(err),
        };
        let cfg = self.config.get_snapshot().await.config;
        let enabled = resolve_provider_entry_config(&cfg, "openai")
            .and_then(|entry| entry.get("allowAudioTranscription"))
            .and_then(Value::as_bool)
            == Some(true);
        if !enabled || !openai_direct::persistent_available(&cfg) {
            return RpcDispatchOutcome::bad_request("Astra audio requires opt-in allowAudioTranscription and the direct OpenAI Responses API");
        }
        let Some(runtime) = resolve_provider_runtime_config(&cfg, "openai") else {
            return RpcDispatchOutcome::bad_request("OpenAI provider unavailable");
        };
        if let Err(err) = openai_direct::check_runtime(&runtime, "gpt-6.3-astra") {
            return RpcDispatchOutcome::bad_request(err);
        }
        let reply = match openai_direct::post_json(
            &runtime,
            openai_direct::Endpoint::Responses,
            body,
        )
        .await
        {
            Ok(reply) => reply,
            Err(err) => return RpcDispatchOutcome::internal_error(err),
        };
        match transcript(&reply) {
            Ok(text) => RpcDispatchOutcome::Handled(json!({
                "runtimeProfile":runtime_feature_profile_from_config(&cfg).as_str(),
                "providerRequested":"openai","providerUsed":"openai","source":"openai-responses",
                "model":"gpt-6.3-astra","language":language,"transcript":text
            })),
            Err(err) => RpcDispatchOutcome::internal_error(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::chat_reads::tests::request;
    use super::super::tests::patch_config;
    use super::*;
    use openai_direct::{post_json, Endpoint};

    fn input() -> Value {
        json!({"provider":"openai","model":"openai/gpt-6.3-astra","mimeType":"audio/x-wav",
            "audioBase64":BASE64_STANDARD.encode(b"RIFF_test_audio_WAVE"),"language":"en-GB","hintText":"Ada"})
    }
    fn message(text: &str) -> Value {
        json!({"type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":text}]})
    }

    #[tokio::test]
    async fn inline_audio_uses_responses_and_joins_complete_messages_only() {
        let (body, lang) = build(serde_json::from_value(input()).unwrap()).unwrap();
        assert_eq!(lang.as_deref(), Some("en-GB"));
        let rt = resolve_provider_runtime_config(
            &json!({"models":{"providers":{"openai":{
                "api":"openai-responses","apiKey":"direct-fixture-key"
            }}}}),
            "openai",
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = Endpoint::Fixture(listener.local_addr().unwrap(), true);
        let exchange = async {
            tokio::join!(
                local_chat::tests::fixture_contract(
                    &listener,
                    json!({
                        "status":"completed","output":[{"type":"reasoning"},message("  Hello"),message(" Ada. ")]
                    }),
                    Some("responses")
                ),
                post_json(&rt, endpoint, body.clone())
            )
        };
        let (wire, reply) = tokio::time::timeout(Duration::from_secs(5), exchange)
            .await
            .unwrap();
        let wire = wire.unwrap();
        assert_eq!(wire, body);
        assert_eq!(wire["store"], false);
        assert_eq!(wire["model"], "gpt-6.3-astra");
        let content = &wire["input"][0]["content"];
        assert_eq!(content[0]["type"], "input_audio");
        assert!(content[0]["audio_url"]
            .as_str()
            .unwrap()
            .starts_with("data:audio/wav;base64,"));
        assert!(content[1]["text"]
            .as_str()
            .unwrap()
            .ends_with("Language: en-GB\nSpelling and context: Ada"));
        assert_eq!(transcript(&reply.unwrap()).unwrap(), "Hello Ada.");
        assert_eq!(
            transcript(&json!({"status":"completed","output":[message("")]})).unwrap(),
            ""
        );
    }

    #[test]
    fn no_partial_refused_or_missing_output() {
        let mut unfinished = message("partial");
        unfinished["status"] = json!("incomplete");
        let mut refused = message("partial");
        refused["content"][0]["type"] = json!("refusal");
        for reply in [
            json!({"status":"completed","output":[]}),
            json!({"status":"completed","output":[{"type":"reasoning"}]}),
            json!({"status":"incomplete","output":[message("partial")]}),
            json!({"status":"completed","output":[message("start"),unfinished]}),
            json!({"status":"completed","output":[message("start"),refused]}),
            json!({"status":"completed","output":[message("start")],"incomplete_details":{"reason":"max_output_tokens"}}),
        ] {
            assert_eq!(transcript(&reply), Err(FAILURE));
        }
    }

    #[tokio::test]
    async fn never_auto_upload_local_paths_or_fall_back_to_simulation() {
        let rpc = RpcDispatcher::new();
        let method = "edge.voice.transcribe";
        assert!(matches!(
            request(&rpc, method, input()).await,
            RpcDispatchOutcome::Error { code: 400, .. }
        ));
        patch_config(&rpc,json!({"models":{"providers":{"openai":{"api":"openai-responses",
            "apiKey":"direct-fixture-key","allowAudioTranscription":true,"baseUrl":"https://invalid.invalid/v1"}}}})).await;
        assert!(matches!(
            request(&rpc, method, input()).await,
            RpcDispatchOutcome::Error { code: 400, .. }
        ));
        for (field, invalid) in [
            ("model", "other"),
            ("provider", "other"),
            ("mimeType", "video/mp4"),
            ("audioPath", "local-recording.wav"),
            ("audioBase64", "https://invalid.invalid/audio"),
            ("audioBase64", ""),
            ("language", "two\nlines"),
            ("hintText", "invalid\u{0}hint"),
        ] {
            let mut p = input();
            p[field] = json!(invalid);
            assert!(build(serde_json::from_value(p.clone()).unwrap()).is_err());
            assert!(matches!(
                request(&rpc, method, p).await,
                RpcDispatchOutcome::Error { code: 400, .. }
            ));
        }
        for mime in [
            "audio/wav",
            "audio/mpeg",
            "audio/mp4",
            "audio/ogg",
            "audio/webm; codecs=opus",
        ] {
            let mut p = input();
            p["mimeType"] = json!(mime);
            p["language"] = json!("auto");
            assert!(build(serde_json::from_value(p).unwrap()).is_ok());
        }
        let mut huge = input();
        huge["audioBase64"] = json!("A".repeat(4 * MAX_AUDIO.div_ceil(3) + 1));
        assert!(build(serde_json::from_value(huge).unwrap()).is_err());
    }
}
