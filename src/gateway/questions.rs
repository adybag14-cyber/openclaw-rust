//! Ordinary, device-private v4 questions. No submitted secrets, tools,
//! external delivery, or producer impersonation. The caller must have a
//! verified signing key *and* operator.questions (or administrator scope).
use super::*;
use crate::gateway_wire::Wire;
use futures_util::{future::BoxFuture, stream::FuturesUnordered, StreamExt};
use std::collections::BTreeMap;
use tokio::sync::{broadcast, watch, Notify};
use tokio::time::Instant;

const MAX_ACTIVE: usize = 96;
const MAX_PER_DEVICE: usize = 12;
const MAX_INPUT: usize = 96 * 1024;
const MAX_QUEUED: usize = 256 * 1024;
const MAX_WAITS: usize = 8;
const MAX_WAITERS: usize = 32;
const GRACE: Duration = Duration::from_secs(15);
const DEFAULT_TIMEOUT: u64 = 15 * 60 * 1000;
const MAX_TIMEOUT: u64 = 24 * 60 * 60 * 1000;
type Sessions = HashMap<String, SessionEntry>;
type Checked<T> = Result<T, RpcDispatchOutcome>;

pub(crate) fn handles(method: &str) -> bool {
    matches!(
        method,
        "question.request"
            | "question.resolve"
            | "question.get"
            | "question.list"
            | "question.waitanswer"
    )
}
fn invalid() -> RpcDispatchOutcome {
    RpcDispatchOutcome::bad_request("invalid or unsupported local question request")
}
fn rejected(reason: &str) -> RpcDispatchOutcome {
    RpcDispatchOutcome::Error {
        code: 400,
        message: "question operation rejected".into(),
        details: Some(json!({"reason":reason})),
    }
}
fn missing() -> RpcDispatchOutcome {
    rejected("QUESTION_NOT_FOUND")
}
fn invalid_answer() -> RpcDispatchOutcome {
    rejected("QUESTION_INVALID_ANSWER")
}
fn busy() -> RpcDispatchOutcome {
    RpcDispatchOutcome::Error {
        code: 429,
        message: "local question capacity reached".into(),
        details: None,
    }
}
fn text(v: &Value, max: usize) -> Checked<&str> {
    v.as_str()
        .filter(|s| !s.is_empty() && s.encode_utf16().count() <= max && !s.contains('\0'))
        .ok_or_else(invalid)
}
// ECMAScript trim includes BOM but not the Unicode NEL control.
fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}
fn scalar(v: &Value, max: usize) -> Checked<&str> {
    text(v, max).and_then(|s| {
        if js_trim(s).is_empty() || s.chars().any(char::is_control) {
            Err(invalid())
        } else {
            Ok(s)
        }
    })
}
fn fields(p: &Value, keys: &[&str]) -> Checked<()> {
    if !p.as_object().is_some_and(|obj| {
        obj.iter()
            .all(|(k, v)| !v.is_null() && keys.contains(&k.as_str()))
    }) {
        return Err(invalid());
    }
    Ok(())
}
fn flag(p: &Value, key: &str) -> Checked<bool> {
    p.get(key)
        .map(|v| v.as_bool().ok_or_else(invalid))
        .unwrap_or(Ok(false))
}
fn duration(p: &Value, default: u64) -> Checked<Duration> {
    let ms = match p.get("timeoutMs") {
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=MAX_TIMEOUT).contains(n))
            .ok_or_else(invalid)?,
        None => default,
    };
    Ok(Duration::from_millis(ms))
}
fn id() -> Checked<String> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes)
        .map_err(|_| RpcDispatchOutcome::internal_error("question ID unavailable"))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = format!("{:032x}", u128::from_be_bytes(bytes));
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}
fn validate_questions(items: &Value) -> Checked<()> {
    let items = items
        .as_array()
        .filter(|v| (1..=3).contains(&v.len()))
        .ok_or_else(invalid)?;
    let mut ids = HashSet::new();
    for q in items {
        fields(
            q,
            &[
                "questionId",
                "header",
                "question",
                "url",
                "options",
                "presentation",
                "multiSelect",
                "answerFormat",
                "allowEmpty",
                "defaultAnswers",
                "isOther",
                "isSecret",
            ],
        )?;
        let name = scalar(&q["questionId"], 128)?;
        if !name.as_bytes()[0].is_ascii_lowercase()
            || !name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
            || !ids.insert(name)
            || matches!(name, "constructor" | "prototype")
        {
            return Err(invalid());
        }
        let header = q["header"].as_str().ok_or_else(invalid)?;
        if header.encode_utf16().count() > 12 || header.contains('\0') || flag(q, "isSecret")? {
            return Err(invalid());
        }
        text(&q["question"], 65536)?;
        let multi = flag(q, "multiSelect")?;
        let other = flag(q, "isOther")?;
        flag(q, "allowEmpty")?;
        if q.get("answerFormat")
            .is_some_and(|v| v != "lines" || !multi || !other)
        {
            return Err(invalid());
        }
        if let Some(link) = q.get("url") {
            let raw = scalar(link, 2048)?;
            let url = Url::parse(raw).map_err(|_| invalid())?;
            if !["https://", "http://"]
                .iter()
                .any(|p| raw.to_ascii_lowercase().starts_with(p))
                || raw.contains('\\')
                || url.host_str().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return Err(invalid());
            }
        }
        if let Some(values) = q.get("defaultAnswers") {
            if !values.as_array().is_some_and(|a| {
                a.len() <= 64
                    && a.iter().all(|v| {
                        v.as_str()
                            .is_some_and(|s| s.encode_utf16().count() <= 4096 && !s.contains('\0'))
                    })
            }) {
                return Err(invalid());
            }
        }
        let form = q.get("presentation").is_some();
        if form && q["presentation"] != "form" {
            return Err(invalid());
        }
        let opts = q["options"].as_array().ok_or_else(invalid)?;
        if opts.len() > 64 || (!form && !matches!(opts.len(), 0 | 2..=4)) {
            return Err(invalid());
        }
        let (mut labels, mut values) = (HashSet::new(), HashSet::new());
        for opt in opts {
            fields(opt, &["label", "description", "value"])?;
            let label = scalar(&opt["label"], 4096)?;
            if opt.get("description").is_some_and(|v| !v.is_string()) {
                return Err(invalid());
            }
            let value = opt
                .get("value")
                .map(|v| text(v, 4096))
                .transpose()?
                .unwrap_or(label);
            if !labels.insert(js_trim(label).to_lowercase()) || !values.insert(value) {
                return Err(invalid());
            }
        }
    }
    Ok(())
}
fn answers(record: &Value, input: &Value) -> Checked<Value> {
    fields(input, &["answers"]).map_err(|_| invalid_answer())?;
    let submitted = input["answers"].as_object().ok_or_else(invalid_answer)?;
    let mut canonical = serde_json::Map::new();
    for q in record["questions"].as_array().ok_or_else(invalid)? {
        let name = q["questionId"].as_str().ok_or_else(invalid)?;
        let raw = match submitted.get(name) {
            Some(value) => value.as_array().ok_or_else(invalid_answer)?.as_slice(),
            None => &[],
        };
        if (raw.is_empty() && q["allowEmpty"] != true)
            || (raw.len() > 1 && q["multiSelect"] != true)
            || raw.len() > 64
        {
            return Err(invalid_answer());
        }
        let opts = q["options"].as_array().ok_or_else(invalid)?;
        let mut out = Vec::new();
        for token in raw {
            let s = text(token, 65536).map_err(|_| invalid_answer())?;
            let preserve = q["presentation"] == "form";
            let candidate = if preserve { s } else { js_trim(s) };
            if candidate.is_empty() {
                return Err(invalid_answer());
            }
            let matched = opts.iter().find(|o| o["value"] == s).or_else(|| {
                opts.iter().find(|o| {
                    let label = o["label"].as_str().unwrap_or_default();
                    (if preserve { label } else { js_trim(label) }) == candidate
                })
            });
            let normalized = matched
                .map(|v| v.get("value").unwrap_or(&v["label"]).clone())
                .unwrap_or_else(|| json!(candidate));
            if !opts.is_empty()
                && q["isOther"] != true
                && !opts
                    .iter()
                    .any(|o| o.get("value").unwrap_or(&o["label"]) == &normalized)
            {
                return Err(invalid_answer());
            }
            out.push(normalized);
        }
        canonical.insert(name.to_owned(), Value::Array(out));
    }
    if submitted.keys().any(|k| !canonical.contains_key(k)) {
        return Err(invalid_answer());
    }
    let result = json!({"answers":canonical});
    if result.to_string().len() > MAX_INPUT {
        return Err(invalid_answer());
    }
    Ok(result)
}

struct Record {
    data: Value,
    deadline: Instant,
    session: Option<(String, String)>,
    result: watch::Sender<Option<Arc<Value>>>,
}
struct Notice {
    session_only: bool,
    frame: Value,
}
struct Inbox {
    items: BTreeMap<String, Record>,
    events: broadcast::Sender<Arc<Notice>>,
}
impl Default for Inbox {
    fn default() -> Self {
        Self {
            items: BTreeMap::new(),
            events: broadcast::channel(32).0,
        }
    }
}

impl Record {
    fn pending(&self) -> bool {
        self.data["status"] == "pending"
    }
    fn stale(&self, sessions: &Sessions) -> bool {
        self.session.as_ref().is_some_and(|(key, id)| {
            sessions
                .get(key)
                .is_none_or(|entry| entry.session_id != *id || entry.sidebar.archived())
        })
    }
    fn finish(
        &mut self,
        events: &broadcast::Sender<Arc<Notice>>,
        at: Instant,
        mut value: Value,
        by: Option<&str>,
        resolution: Option<&Value>,
    ) {
        self.deadline = at + GRACE;
        self.data["status"] = value["status"].clone();
        if let Some(a) = value.get("answers") {
            self.data["answers"] = a.clone();
        }
        let mut event = value.clone();
        event["id"] = self.data["id"].clone();
        if let Some(name) = by {
            self.data["resolvedBy"] = json!(name);
            event["resolvedBy"] = json!(name);
        }
        if let Some(v) = resolution {
            value["resolutionId"] = v.clone();
        }
        self.result.send_replace(Some(Arc::new(value)));
        publish(events, self.session.is_some(), "question.resolved", event);
    }
}
fn publish(tx: &broadcast::Sender<Arc<Notice>>, session_only: bool, name: &str, payload: Value) {
    let _ = tx.send(Arc::new(Notice {
        session_only,
        frame: json!({"type":"event","event":name,"payload":payload}),
    }));
}
impl Inbox {
    fn sweep(&mut self, sessions: &Sessions, at: Instant) {
        self.items.retain(|_, v| {
            let stale = v.stale(sessions);
            if v.pending() && (stale || at >= v.deadline) {
                let value = if stale {
                    json!({"status":"cancelled"})
                } else {
                    json!({"status":"expired"})
                };
                v.finish(&self.events, at, value, None, None);
            }
            !stale && v.deadline > at
        });
    }
    fn request(
        &mut self,
        sessions: &Sessions,
        key_access: bool,
        p: &Value,
        at: Instant,
        full: bool,
    ) -> Checked<Value> {
        fields(
            p,
            &[
                "id",
                "questions",
                "message",
                "sessionKey",
                "agentId",
                "timeoutMs",
            ],
        )?;
        validate_questions(&p["questions"])?;
        let key = p
            .get("id")
            .map(|v| scalar(v, 128).map(str::to_owned))
            .unwrap_or_else(id)?;
        if self.items.contains_key(&key) {
            return Err(rejected("QUESTION_ID_IN_USE"));
        }
        let ttl = duration(p, DEFAULT_TIMEOUT)?;
        let created = now_ms();
        let expires = created.saturating_add(ttl.as_millis() as u64);
        let mut record = json!({"id":key,"questions":p["questions"],"createdAtMs":created,"expiresAtMs":expires,"status":"pending"});
        if let Some(msg) = p.get("message") {
            record["message"] = json!(text(msg, 65536)?)
        }
        if let Some(agent) = p.get("agentId") {
            if agent != DEFAULT_AGENT_ID {
                return Err(invalid());
            }
            record["agentId"] = agent.clone()
        }
        let mut session = None;
        if let Some(input) = p.get("sessionKey") {
            if !key_access {
                return Err(invalid());
            }
            let target = local_chat::check_agent(scalar(input, 512)?, p["agentId"].as_str())
                .map_err(|_| invalid())?;
            let row = sessions
                .get(&target)
                .filter(|s| !s.sidebar.archived())
                .ok_or_else(invalid)?;
            record["sessionKey"] = json!(target);
            record["agentId"] = json!(DEFAULT_AGENT_ID);
            session = Some((target, row.session_id.clone()));
        }
        if full
            || self.items.len() >= MAX_PER_DEVICE
            || record.to_string().len()
                + self
                    .items
                    .values()
                    .map(|v| v.data.to_string().len())
                    .sum::<usize>()
                > MAX_QUEUED
        {
            return Err(busy());
        }
        publish(
            &self.events,
            session.is_some(),
            "question.requested",
            record.clone(),
        );
        self.items.insert(
            key.clone(),
            Record {
                data: record,
                deadline: at + ttl,
                session,
                result: watch::channel(None).0,
            },
        );
        Ok(json!({"id":key,"expiresAtMs":expires}))
    }
    fn handle(
        &mut self,
        client: &mut Client,
        req: &RpcRequestFrame,
        sessions: &Sessions,
        full: bool,
        at: Instant,
    ) -> Checked<Option<Value>> {
        let p = &req.params;
        if p.to_string().len() > MAX_INPUT {
            return Err(invalid());
        }
        let method = normalize(&req.method);
        let visible = |v: &Record| v.session.is_none() || client.session_access;
        if method == "question.request" {
            return self
                .request(sessions, client.session_access, p, at, full)
                .map(Some);
        }
        if method == "question.list" {
            fields(p, &[])?;
            let mut records = self
                .items
                .values()
                .filter(|v| visible(v) && v.pending())
                .map(|r| &r.data)
                .collect::<Vec<_>>();
            // BTreeMap iteration already breaks equal timestamps by id.
            records.sort_by_key(|v| v["createdAtMs"].as_u64());
            return Ok(Some(json!({"questions":records})));
        }
        let key = scalar(&p["id"], 128)?;
        let entry = self
            .items
            .get_mut(key)
            .filter(|e| visible(e))
            .ok_or_else(missing)?;
        match method.as_str() {
            "question.get" => {
                fields(p, &["id"])?;
                Ok(Some(json!({"question":entry.data})))
            }
            "question.waitanswer" => {
                fields(p, &["id", "timeoutMs", "includeResolutionId"])?;
                let timeout = duration(p, MAX_TIMEOUT)?;
                let include = flag(p, "includeResolutionId")?;
                if let Some(reply) = entry.result.borrow().as_ref() {
                    return Ok(Some(wait_result(reply, include)));
                }
                if client.waits.len() >= MAX_WAITS
                    || entry.result.receiver_count() >= MAX_WAITERS
                    || req.id.len() > 512
                {
                    return Err(busy());
                }
                let mut updates = entry.result.subscribe();
                let request = req.id.clone();
                let until = at + timeout;
                client.waits.push(Box::pin(async move {
                    let _ = tokio::time::timeout_at(until, updates.changed()).await;
                    let outcome = updates
                        .borrow()
                        .as_ref()
                        .map(|v| wait_result(v, include))
                        .unwrap_or_else(|| json!({"status":"pending"}));
                    Wire::V4.success(&request, outcome)
                }));
                Ok(None)
            }
            "question.resolve" => {
                if !entry.pending() {
                    return Err(rejected("QUESTION_ALREADY_TERMINAL"));
                }
                let by = p.get("resolvedBy").map(|v| scalar(v, 256)).transpose()?;
                let outcome = if p["cancel"] == true {
                    fields(p, &["id", "cancel", "resolvedBy"])?;
                    json!({"status":"cancelled"})
                } else {
                    fields(p, &["id", "answers", "resolvedBy", "resolutionId"])?;
                    if let Some(v) = p.get("resolutionId") {
                        scalar(v, 128)?;
                    }
                    json!({"status":"answered","answers":answers(&entry.data,&p["answers"])?})
                };
                let by =
                    by.filter(|value| p["cancel"] != true || *value != "chat-composer-replacement");
                entry.finish(&self.events, at, outcome.clone(), by, p.get("resolutionId"));
                Ok(Some(outcome))
            }
            _ => Err(invalid()),
        }
    }
}
fn wait_result(value: &Value, include: bool) -> Value {
    let mut value = value.clone();
    if !include {
        if let Some(o) = value.as_object_mut() {
            o.remove("resolutionId");
        }
    }
    value
}

/// One mailbox per verified key. Neither private payloads nor even pressure
/// from another device's events share its channel. Waiters are owned by
/// their connection, not detached tasks; dropping it releases every watch.
#[derive(Default)]
pub(crate) struct Hub {
    owners: Mutex<HashMap<String, Inbox>>,
    changed: Notify,
}
pub(crate) struct Client {
    owner: String,
    session_access: bool,
    events: broadcast::Receiver<Arc<Notice>>,
    waits: FuturesUnordered<BoxFuture<'static, Value>>,
}
impl Hub {
    pub(crate) async fn connect(&self, owner: &str, session_access: bool) -> Client {
        let mut owners = self.owners.lock().await;
        owners.retain(|_, o| !o.items.is_empty() || o.events.receiver_count() > 0);
        let inbox = owners.entry(owner.to_owned()).or_default();
        Client {
            owner: owner.to_owned(),
            session_access,
            events: inbox.events.subscribe(),
            waits: FuturesUnordered::new(),
        }
    }
    pub(crate) async fn dispatch(
        &self,
        rpc: &RpcDispatcher,
        client: Option<&mut Client>,
        req: &RpcRequestFrame,
    ) -> Option<RpcDispatchOutcome> {
        let Some(client) = client else {
            return Some(unavailable());
        };
        let sessions = rpc.sessions.entries.lock().await;
        let mut owners = self.owners.lock().await;
        let at = Instant::now();
        let full = owners
            .values()
            .map(|inbox| inbox.items.len())
            .sum::<usize>()
            >= MAX_ACTIVE;
        let Some(inbox) = owners.get_mut(&client.owner) else {
            return Some(unavailable());
        };
        inbox.sweep(&sessions, at);
        let outcome = inbox.handle(client, req, &sessions, full, at);
        self.changed.notify_one();
        match outcome {
            Ok(reply) => reply.map(RpcDispatchOutcome::Handled),
            Err(e) => Some(e),
        }
    }
    /// This future lives in the accept loop. No sleeping task survives a
    /// server shutdown. Recheck session incarnations on every RPC as well.
    pub(crate) async fn maintain(&self, rpc: &RpcDispatcher) {
        loop {
            let deadline = {
                let sessions = rpc.sessions.entries.lock().await;
                let mut owners = self.owners.lock().await;
                let now = Instant::now();
                owners.retain(|_, inbox| {
                    inbox.sweep(&sessions, now);
                    !inbox.items.is_empty() || inbox.events.receiver_count() > 0
                });
                owners
                    .values()
                    .flat_map(|o| o.items.values())
                    .map(|v| {
                        if v.session.is_some() {
                            v.deadline.min(now + Duration::from_secs(1))
                        } else {
                            v.deadline
                        }
                    })
                    .min()
            };
            match deadline {
                Some(t) => {
                    tokio::select! {_=self.changed.notified()=>{},_=tokio::time::sleep_until(t)=>{}}
                }
                None => self.changed.notified().await,
            }
        }
    }
}
pub(crate) fn unavailable() -> RpcDispatchOutcome {
    RpcDispatchOutcome::bad_request("questions require an authenticated, signed v4 operator")
}
pub(crate) async fn next(client: &mut Option<Client>) -> Option<Value> {
    let Some(client) = client else {
        return std::future::pending().await;
    };
    loop {
        tokio::select! {
          result=client.waits.next(),if !client.waits.is_empty()=>return result,
          msg=client.events.recv()=>{
              let notice=msg.ok()?;
              if !notice.session_only||client.session_access{return Some(notice.frame.clone())}
          }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::timeout;
    fn frame(method: &str, params: Value) -> RpcRequestFrame {
        RpcRequestFrame {
            id: "q-rpc".into(),
            method: method.into(),
            params,
        }
    }
    fn prompt() -> Value {
        json!({"id":"approval-of-color","message":"Sample only","questions":[
            {"questionId":"shade","header":"Shade","question":"Pick one","options":[
                {"label":" Red ","value":"#f00"},{"label":"Blue","value":"#00f"}]},
            {"questionId":"line","header":"Exact","question":"Add a note","options":[],"presentation":"form"},
            {"questionId":"tags","header":"Tags","question":"Tags?","options":[],"multiSelect":true,
                "isOther":true,"allowEmpty":true,"answerFormat":"lines"}
        ]})
    }
    fn ref_id() -> Value {
        json!({"id":"approval-of-color"})
    }
    fn resolve() -> Value {
        json!({"id":"approval-of-color","resolvedBy":"sample user","resolutionId":"receipt-17",
        "answers":{"answers":{"shade":[" Red "],"line":["  a line  "]}}})
    }
    async fn invoke(
        h: &Hub,
        r: &RpcDispatcher,
        c: &mut Option<Client>,
        method: &str,
        p: Value,
    ) -> Value {
        match h.dispatch(r, c.as_mut(), &frame(method, p)).await {
            Some(RpcDispatchOutcome::Handled(value)) => value,
            None => Value::Null,
            other => panic!("unexpected {method} reply {other:?}"),
        }
    }
    async fn fail(h: &Hub, r: &RpcDispatcher, c: &mut Option<Client>, m: &str, p: Value) -> Value {
        match h.dispatch(r, c.as_mut(), &frame(m, p)).await {
            Some(RpcDispatchOutcome::Error { details, .. }) => details.unwrap_or_default(),
            result => panic!("unexpected {m}: {result:?}"),
        }
    }
    async fn receive(c: &mut Option<Client>) -> Value {
        timeout(Duration::from_secs(2), next(c))
            .await
            .unwrap()
            .unwrap()
    }
    #[test]
    fn compare_answer_canonicalization_with_upstream() {
        let cases = [
            (json!({"shade":["Red"],"line":["  keep me  "]}), true),
            (json!({"shade":["\u{feff}#00f "],"line":["a"]}), true),
            (json!({"shade":["#00f"],"line":[" "]}), true),
            (json!({"shade":["blue"],"line":["ok"]}), false),
            (
                json!({"shade":["  Blue  "],"line":["ok"],"tags":[" one ","two"]}),
                true,
            ),
            (json!({"shade":["Red"],"line":[""],"tags":[]}), false),
            (json!({"shade":[],"line":["yes"]}), false),
            (json!({"shade":["Red","Blue"],"line":["yes"]}), false),
            (json!({"shade":["Blue"],"line":["ok"],"tags":[" "]}), false),
            (json!({"shade":["Blue"],"line":["ok"],"extra":[]}), false),
            (
                json!({"shade":["Blue"],"line":["ok"],"tags":["a","a"]}),
                true,
            ),
            (json!({"shade":["#f00"],"line":["y"],"tags":[]}), true),
            (json!({"shade":["no"],"line":["ok"]}), false),
            (json!({"line":["missing shade"]}), false),
        ];
        let record = prompt();
        let mut trace = Vec::new();
        for (data, ok) in cases {
            let input = json!({"answers":data});
            let outcome = answers(&record, &input);
            assert_eq!(outcome.is_ok(), ok, "{input}");
            trace.push(json!([record["questions"], input, outcome.ok()]));
        }
        println!("answer-oracle:{}", json!(trace));
    }

    #[tokio::test]
    async fn overlapping_wait_and_resolve_match_v4_contract() {
        let hub = Hub::default();
        let rpc = RpcDispatcher::new();
        let mut a = Some(hub.connect("owner", true).await);
        let mut b = Some(hub.connect("different", true).await);
        let created = invoke(&hub, &rpc, &mut a, "question.request", prompt()).await;
        let event = receive(&mut a).await;
        assert_eq!(event["event"], "question.requested");
        assert_eq!(
            event["payload"]["expiresAtMs"].as_u64().unwrap()
                - event["payload"]["createdAtMs"].as_u64().unwrap(),
            DEFAULT_TIMEOUT
        );
        let listed = invoke(&hub, &rpc, &mut a, "question.list", json!({})).await;
        assert_eq!(listed["questions"][0], event["payload"]);
        assert_eq!(
            fail(&hub, &rpc, &mut a, "question.request", prompt()).await["reason"],
            "QUESTION_ID_IN_USE"
        );
        for op in ["question.get", "question.resolve", "question.waitAnswer"] {
            assert_eq!(
                fail(&hub, &rpc, &mut b, op, ref_id()).await["reason"],
                "QUESTION_NOT_FOUND"
            );
        }
        assert_eq!(
            invoke(&hub, &rpc, &mut b, "question.list", json!({})).await["questions"],
            json!([])
        );
        assert!(b.as_mut().unwrap().events.try_recv().is_err());
        let mut wait = ref_id();
        wait["includeResolutionId"] = json!(true);
        assert!(invoke(&hub, &rpc, &mut a, "question.waitAnswer", wait)
            .await
            .is_null());
        let answer = invoke(&hub, &rpc, &mut a, "question.resolve", resolve()).await;
        assert_eq!(
            answer,
            json!({"status":"answered","answers":{"answers":{"shade":["#f00"],"line":["  a line  "],"tags":[]}}})
        );
        let (x, y) = (receive(&mut a).await, receive(&mut a).await);
        let (notice, replied) = if x["type"] == "event" { (x, y) } else { (y, x) };
        assert_eq!(notice["event"], "question.resolved");
        assert_eq!(notice["payload"]["answers"], answer["answers"]);
        assert!(notice["payload"].get("resolutionId").is_none());
        assert_eq!(replied["id"], "q-rpc");
        assert_eq!(replied["payload"]["resolutionId"], "receipt-17");
        assert_eq!(
            invoke(&hub, &rpc, &mut a, "question.waitAnswer", ref_id()).await,
            answer
        );
        let detail = invoke(&hub, &rpc, &mut a, "question.get", ref_id()).await;
        assert_eq!(detail["question"]["resolvedBy"], "sample user");
        assert!(detail["question"].get("resolutionId").is_none());
        assert_eq!(
            fail(&hub, &rpc, &mut a, "question.resolve", resolve()).await["reason"],
            "QUESTION_ALREADY_TERMINAL"
        );
        assert_eq!(
            invoke(&hub, &rpc, &mut a, "question.list", json!({})).await["questions"],
            json!([])
        );
        assert!(b.as_mut().unwrap().events.try_recv().is_err());
        println!(
            "questions-fixture:{}",
            json!([
                created,
                event["payload"],
                listed,
                answer,
                notice["payload"],
                replied["payload"],
                detail
            ])
        );
    }
    #[tokio::test]
    async fn secret_resource_run_spoof_and_malformed_answer_denied_before_mutation() {
        let h = Hub::default();
        let rpc = RpcDispatcher::new();
        let mut a = Some(h.connect("operator", true).await);
        for delta in [
            json!({"questionId":"line"}),
            json!({"questionId":"1a"}),
            json!({"multiSelect":null}),
            json!({"options":[{"label":"Red"}]}),
            json!({"options":[{"label":"Blue"},{"label":" BLUE "}]}),
            json!({"options":[{"label":"One","value":"x"},{"label":"Two","value":"x"}]}),
            json!({"answerFormat":"lines"}),
            json!({"url":"https://u:p@example.invalid/"}),
            json!({"isSecret":true}),
            json!({"secretStore":{}}),
            json!({"resource":{"selection":"explicit"}}),
        ] {
            let mut p = prompt();
            p["questions"][0]
                .as_object_mut()
                .unwrap()
                .extend(delta.as_object().unwrap().clone());
            fail(&h, &rpc, &mut a, "question.request", p).await;
        }
        for delta in [
            json!({"runId":"unverified"}),
            json!({"agentId":"other"}),
            json!({"timeoutMs":0}),
            json!({"timeoutMs":MAX_TIMEOUT+1}),
        ] {
            let mut p = prompt();
            p.as_object_mut()
                .unwrap()
                .extend(delta.as_object().unwrap().clone());
            fail(&h, &rpc, &mut a, "question.request", p).await;
        }
        assert!(a.as_mut().unwrap().events.try_recv().is_err());
        fail(&h, &rpc, &mut None, "question.request", prompt()).await;
        invoke(&h, &rpc, &mut a, "question.request", prompt()).await;
        for bad in [
            json!({}),
            json!({"shade":["Red","Blue"],"line":["ok"]}),
            json!({"shade":["black"],"line":["ok"]}),
            json!({"shade":["Red"],"line":["ok"],"unknown":[]}),
            json!({"shade":["Red"],"line":[""]}),
        ] {
            let mut p = resolve();
            p["answers"]["answers"] = bad;
            assert_eq!(
                fail(&h, &rpc, &mut a, "question.resolve", p).await["reason"],
                "QUESTION_INVALID_ANSWER"
            );
        }
        let mut mixed = resolve();
        mixed["cancel"] = json!(true);
        fail(&h, &rpc, &mut a, "question.resolve", mixed).await;
        assert_eq!(
            invoke(&h, &rpc, &mut a, "question.resolve", resolve()).await["status"],
            "answered"
        );
    }
    #[tokio::test]
    async fn wait_timeout_is_not_request_expiry_and_grace_is_bounded() {
        let h = Hub::default();
        let rpc = RpcDispatcher::new();
        let mut a = Some(h.connect("owner", true).await);
        let mut p = prompt();
        p["timeoutMs"] = json!(4000);
        invoke(&h, &rpc, &mut a, "question.request", p).await;
        let _ = receive(&mut a).await;
        let mut short = ref_id();
        short["timeoutMs"] = json!(1);
        invoke(&h, &rpc, &mut a, "question.waitAnswer", short).await;
        let pending = receive(&mut a).await;
        assert_eq!(pending["payload"]["status"], "pending");
        invoke(&h, &rpc, &mut a, "question.waitAnswer", ref_id()).await;
        let at = Instant::now();
        {
            let mut boxes = h.owners.lock().await;
            let inbox = boxes.get_mut("owner").unwrap();
            inbox.sweep(&Sessions::new(), at + Duration::from_secs(5));
            assert_eq!(inbox.items["approval-of-color"].data["status"], "expired");
            inbox.sweep(&Sessions::new(), at + Duration::from_secs(5) + GRACE);
            assert!(inbox.items.is_empty());
        }
        for _ in 0..2 {
            assert_eq!(receive(&mut a).await["payload"]["status"], "expired")
        }
        assert_eq!(
            fail(&h, &rpc, &mut a, "question.get", ref_id()).await["reason"],
            "QUESTION_NOT_FOUND"
        );
        let mut fresh = prompt();
        fresh["timeoutMs"] = json!(5);
        invoke(&h, &rpc, &mut a, "question.request", fresh).await;
        let _ = receive(&mut a).await;
        let expiry = tokio::select! {_ =h.maintain(&rpc)=>panic!("maintenance stopped"), msg=receive(&mut a)=>msg};
        assert_eq!(expiry["payload"]["status"], "expired");
        invoke(
            &h,
            &rpc,
            &mut a,
            "question.request",
            json!({"id":"stop","questions":prompt()["questions"]}),
        )
        .await;
        let cancelled = invoke(
            &h,
            &rpc,
            &mut a,
            "question.resolve",
            json!({"id":"stop","cancel":true}),
        )
        .await;
        assert_eq!(cancelled, json!({"status":"cancelled"}));
        println!(
            "question-time-fixture:{}",
            json!([pending["payload"], expiry["payload"], cancelled])
        );
    }
    #[tokio::test]
    async fn question_is_pinned_to_live_generation_and_only_session_readers() {
        let h = Hub::default();
        let rpc = RpcDispatcher::new();
        let mut a = Some(h.connect("owner", true).await);
        let mut narrow = Some(h.connect("owner", false).await);
        let mut p = prompt();
        p["sessionKey"] = json!("main");
        let key = "agent:main:main";
        rpc.sessions
            .entries
            .lock()
            .await
            .insert(key.into(), SessionEntry::new(key));
        fail(&h, &rpc, &mut narrow, "question.request", p.clone()).await;
        invoke(&h, &rpc, &mut a, "question.request", p).await;
        assert_eq!(receive(&mut a).await["payload"]["sessionKey"], key);
        assert_eq!(
            invoke(&h, &rpc, &mut narrow, "question.list", json!({})).await["questions"],
            json!([])
        );
        fail(&h, &rpc, &mut narrow, "question.resolve", resolve()).await;
        invoke(&h, &rpc, &mut a, "question.waitAnswer", ref_id()).await;
        rpc.sessions
            .entries
            .lock()
            .await
            .get_mut(key)
            .unwrap()
            .session_id
            .push_str("-reset");
        assert_eq!(
            fail(&h, &rpc, &mut a, "question.resolve", resolve()).await["reason"],
            "QUESTION_NOT_FOUND"
        );
        for _ in 0..2 {
            assert_eq!(receive(&mut a).await["payload"]["status"], "cancelled")
        }
        assert!(timeout(Duration::from_millis(5), next(&mut narrow))
            .await
            .is_err());
    }
    #[tokio::test]
    async fn limits_apply_to_live_watches_and_are_released_on_disconnect() {
        let h = Hub::default();
        let rpc = RpcDispatcher::new();
        let mut a = Some(h.connect("owner", false).await);
        invoke(&h, &rpc, &mut a, "question.request", prompt()).await;
        for _ in 0..MAX_WAITS {
            let _ = invoke(&h, &rpc, &mut a, "question.waitAnswer", ref_id()).await;
        }
        fail(&h, &rpc, &mut a, "question.waitAnswer", ref_id()).await;
        drop(a);
        let mut a = Some(h.connect("owner", false).await);
        assert_eq!(
            h.owners.lock().await["owner"].items["approval-of-color"]
                .result
                .receiver_count(),
            0
        );
        for i in 1..MAX_PER_DEVICE {
            let mut p = prompt();
            p["id"] = json!(format!("id-{i}"));
            invoke(&h, &rpc, &mut a, "question.request", p).await;
        }
        let mut p = prompt();
        p["id"] = json!("overflow");
        fail(&h, &rpc, &mut a, "question.request", p).await;
        let mut b = Some(h.connect("b", false).await);
        invoke(&h, &rpc, &mut b, "question.request", prompt()).await;
    }
}
