//! Read-only, operator-injected snapshot. None of the selectors, cursor
//! values or filenames in this module are paths. No files or live service
//! are used, and no transcript can be added through the gateway.
use super::{session_feedback::Principal, RpcDispatchOutcome, RpcDispatcher};
use crate::protocol::RpcRequestFrame;
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine as _,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
};

const PAGE_BYTES: usize = 1 << 20;
const EXPORT_BYTES: usize = 4 << 20;
const INPUT_BYTES: usize = 6 << 20;
const MAX_SESSIONS: usize = 64;
const MAX_TURNS: usize = 8192;
const MAX_TEXT: usize = 16 * 1024;
const MAX_ATOM: usize = 96;

pub(crate) fn handles(name: &str) -> bool {
    [
        "transcripts.list",
        "transcripts.get",
        "transcripts.export",
        "transcripts.status",
    ]
    .iter()
    .any(|method| name.trim().eq_ignore_ascii_case(method))
}

// No Debug implementation: neither source text nor the annotations belong
// in a diagnostic. Unknown input keys and unreasonably large rows fail the
// whole import rather than silently changing the meaning of any session.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    version: u8,
    #[serde(deserialize_with = "read_rows")]
    sessions: Vec<Session>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Session {
    session_id: String,
    title: Option<String>,
    provider_id: String,
    account_id: Option<String>,
    agent_id: Option<String>,
    started_at: String,
    stopped_at: String,
    #[serde(deserialize_with = "read_rows")]
    utterances: Vec<Turn>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Turn {
    sequence: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    started_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ended_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    speaker_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    speaker_label: Option<String>,
    #[serde(serialize_with = "safe_text")]
    text: String,
    #[serde(rename = "final", skip_serializing_if = "Option::is_none")]
    finished: Option<bool>,
}

pub(crate) struct Archive {
    sessions: Vec<Session>,
}

fn atom(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_ATOM
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn segment(s: &str) -> bool {
    if !atom(s) || s.starts_with(['-', '.']) || s.ends_with(['-', '.']) {
        return false;
    }
    let stem = s.split('.').next().unwrap_or_default().to_ascii_lowercase();
    if matches!(stem.as_str(), "con" | "prn" | "aux" | "nul") {
        return false;
    }
    !(stem.len() == 4
        && (stem.starts_with("com") || stem.starts_with("lpt"))
        && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

// Derive also accepts positional arrays. Input documents and rows are
// objects, not positional encodings; enforce that while bounding the
// number of elements saved as the stream is read.
struct Object<T>(T);
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct OnlyMap<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for OnlyMap<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an archive object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> Result<Self::Value, A::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }
        d.deserialize_map(OnlyMap(std::marker::PhantomData))
    }
}
trait SizedRow {
    const MAX: usize;
    fn weight(&self) -> usize;
}
impl SizedRow for Session {
    const MAX: usize = MAX_SESSIONS;
    fn weight(&self) -> usize {
        self.utterances.len()
    }
}
impl SizedRow for Turn {
    const MAX: usize = MAX_TURNS;
    fn weight(&self) -> usize {
        1
    }
}
fn read_rows<'de, T: Deserialize<'de> + SizedRow, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    struct Bounded<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de> + SizedRow> serde::de::Visitor<'de> for Bounded<T> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an array of archive objects")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            let mut result = Vec::new();
            let mut turns = 0;
            while let Some(Object(row)) = seq.next_element::<Object<T>>()? {
                turns += row.weight();
                if result.len() >= T::MAX || turns > MAX_TURNS {
                    return Err(serde::de::Error::custom("archive row limit exceeded"));
                }
                result.push(row);
            }
            Ok(result)
        }
    }
    d.deserialize_seq(Bounded(std::marker::PhantomData))
}

// The offline importer accepts canonical millisecond UTC only; this keeps
// date filtering and stable sort order independent of the process time zone.
fn timestamp(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 24
        || !b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b'T',
            13 | 16 => *c == b':',
            19 => *c == b'.',
            23 => *c == b'Z',
            _ => c.is_ascii_digit(),
        })
    {
        return false;
    }
    let pair = |i: usize| u32::from(b[i] - b'0') * 10 + u32::from(b[i + 1] - b'0');
    let year = pair(0) * 100 + pair(2);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match pair(5) {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return false,
    };
    year > 0 && (1..=days).contains(&pair(8)) && pair(11) < 24 && pair(14) < 60 && pair(17) < 60
}
fn printable(s: &str, bytes: usize, multiline: bool) -> bool {
    s.len()<=bytes && !s.chars().any(|c|{
        c.is_control() && !(multiline && matches!(c,'\t'|'\n'|'\r')) ||
        matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{feff}')
    })
}

impl Session {
    fn selector(&self) -> String {
        // Called only after input validation.
        format!("{}/{}", &self.started_at[..10], self.session_id)
    }
    fn contains_text(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        let has = |text: &str| text.to_ascii_lowercase().contains(query);
        has(&self.provider_id)
            || has(&self.session_id)
            || self.title.as_deref().is_some_and(has)
            || self.account_id.as_deref().is_some_and(has)
            || self.utterances.iter().any(|t| has(&t.text))
    }
}

impl Archive {
    pub(crate) fn from_reader(reader: impl Read) -> Result<Self, &'static str> {
        let mut bytes = Vec::new();
        reader
            .take((INPUT_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| "cannot read archive")?;
        if bytes.len() > INPUT_BYTES {
            return Err("archive input exceeds 6 MiB");
        }
        let Object(mut data): Object<Input> =
            serde_json::from_slice(&bytes).map_err(|_| "invalid archive input")?;
        if data.version != 1 {
            return Err("unsupported archive header");
        }
        let mut selectors = BTreeSet::new();
        for row in &data.sessions {
            if !segment(&row.session_id)
                || !atom(&row.provider_id)
                || row.account_id.as_deref().is_some_and(|s| !atom(s))
                || row.agent_id.as_deref().is_some_and(|s| !atom(s))
                || row
                    .title
                    .as_deref()
                    .is_some_and(|s| !printable(s, 512, false))
                || !timestamp(&row.started_at)
                || !timestamp(&row.stopped_at)
                || row.started_at > row.stopped_at
            {
                return Err("invalid archive session");
            }
            if !selectors.insert(row.selector().to_ascii_lowercase()) {
                return Err("duplicate archive selector");
            }
            let mut last = None;
            for t in &row.utterances {
                if t.sequence > 9_007_199_254_740_991
                    || last.is_some_and(|s| t.sequence <= s)
                    || t.id.as_deref().is_some_and(|s| !atom(s))
                    || t.speaker_id.as_deref().is_some_and(|s| !atom(s))
                    || t.speaker_label
                        .as_deref()
                        .is_some_and(|s| !printable(s, 256, false))
                    || !printable(&t.text, MAX_TEXT, true)
                    || [&t.started_at, &t.ended_at].into_iter().any(|x| {
                        x.as_deref().is_some_and(|s| {
                            !timestamp(s)
                                || s < row.started_at.as_str()
                                || s > row.stopped_at.as_str()
                        })
                    })
                    || matches!((&t.started_at,&t.ended_at),(Some(a),Some(b)) if a>b)
                {
                    return Err("invalid archive turn");
                }
                last = Some(t.sequence);
            }
        }
        data.sessions.sort_by(|a, b| {
            b.started_at
                .cmp(&a.started_at)
                .then(a.session_id.cmp(&b.session_id))
        });
        Ok(Self {
            sessions: data.sessions,
        })
    }
}

fn artifact(text: &str) -> bool {
    let compact = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    matches!(
        compact.as_str(),
        "" | "context:" | "###" | "transcribe the audio" | "transcribe the audio."
    )
}
// A turn may include embedded whitespace, but neither a page, a JSONL
// value nor a Markdown list item should contain terminal control bytes.
fn terminal_text(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains(['\r', '\n', '\t']) {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    std::borrow::Cow::Owned(out)
}
fn safe_text<S: serde::Serializer>(text: &str, writer: S) -> Result<S::Ok, S::Error> {
    writer.serialize_str(&terminal_text(text))
}

fn trim_legacy(s: &str) -> String {
    let mut units = 0;
    s.chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= 4000
        })
        .collect()
}

#[derive(Default)]
struct Speakers {
    seen: BTreeMap<(bool, String), String>,
    suffix: BTreeMap<String, usize>,
}
impl Speakers {
    fn label(&mut self, t: &Turn) -> String {
        let raw = t.speaker_label.as_deref().unwrap_or_default().trim();
        let key = (
            t.speaker_id.is_some(),
            t.speaker_id.as_deref().unwrap_or(raw).to_owned(),
        );
        if let Some(label) = self.seen.get(&key) {
            return label.clone();
        }
        if raw.is_empty() {
            return String::new();
        }
        let mut display = raw.to_owned();
        let mut count = self.suffix.get(raw).copied().unwrap_or(1);
        while self.suffix.contains_key(&display) {
            count += 1;
            display = format!("{raw} ({count})");
        }
        self.suffix.insert(raw.to_owned(), count);
        self.suffix.insert(display.clone(), 1);
        self.seen.insert(key, display.clone());
        display
    }
}

fn order<T>(rows: &mut [(Option<&str>, T)]) {
    // A turn without a timestamp fences off the timed runs on either side.
    for group in rows.split_mut(|(key, _)| key.is_none()) {
        group.sort_by(|a, b| a.0.cmp(&b.0));
    }
}

impl Session {
    fn summary(&self) -> Value {
        let mut labels = Speakers::default();
        let mut members = BTreeSet::new();
        let mut participants = Vec::new();
        for t in &self.utterances {
            let display = labels.label(t);
            if !display.is_empty() && members.insert(display.clone()) {
                participants.push(display)
            }
        }
        let last = self
            .utterances
            .last()
            .and_then(|u| u.ended_at.as_deref().or(u.started_at.as_deref()));
        let mut out = json!({
            "selector":self.selector(),"sessionId":self.session_id,"providerId":self.provider_id,
            "source":{"providerId":self.provider_id,"kind":"posthoc-transcript"},
            "startedAt":self.started_at,"stoppedAt":self.stopped_at,"active":false,
            "activeSubscription":false,"agentId":self.agent_id,"updatedAt":self.stopped_at,
            "lastUtteranceAt":last,"utteranceCount":self.utterances.len(),
            "participants":participants,"hasSummary":false
        });
        if let Some(value) = &self.title {
            out["title"] = json!(value)
        }
        if let Some(value) = &self.account_id {
            out["source"]["accountId"] = json!(value)
        }
        out
    }
}

type Checked<T> = Result<T, &'static str>;
fn scope(fields: Value) -> String {
    format!("{:x}", Sha256::digest(fields.to_string().as_bytes()))
}
fn encode(position: Value) -> String {
    URL_SAFE_NO_PAD.encode(position.to_string())
}
const BAD_CURSOR: &str = "Invalid transcript cursor; restart pagination with the current filters.";
fn cursor(input: &Value, expected: &str, length: usize) -> Checked<Option<Vec<Value>>> {
    let Some(value) = input.get("cursor") else {
        return Ok(None);
    };
    let raw = value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 1024)
        .ok_or(BAD_CURSOR)?;
    let bytes = URL_SAFE_NO_PAD.decode(raw).map_err(|_| BAD_CURSOR)?;
    let parts: Vec<Value> = serde_json::from_slice(&bytes).map_err(|_| BAD_CURSOR)?;
    if parts.len() != length + 2 || parts[0] != 1 || parts[1] != expected {
        return Err(BAD_CURSOR);
    }
    Ok(Some(parts.into_iter().skip(2).collect()))
}
fn limit(input: &Value, max: u64) -> Checked<usize> {
    match input.get("limit") {
        None => Ok(50),
        Some(n) => n
            .as_u64()
            .filter(|n| (1..=max).contains(n))
            .map(|n| n as usize)
            .ok_or("invalid transcript page limit"),
    }
}
fn query(input: &Value) -> Checked<Option<&str>> {
    input
        .get("query")
        .map(|q| {
            q.as_str()
                .filter(|s| s.encode_utf16().count() <= 256)
                .ok_or("invalid transcript query")
        })
        .transpose()
}

impl Archive {
    // The snapshot's only revision time is its canonical, immutable
    // stoppedAt (the same updatedAt we project in list and get). This is
    // NOT list ordering: a session started earlier can finish later.
    fn status(&self) -> Value {
        let latest = self
            .sessions
            .iter()
            .filter(|row| !row.utterances.is_empty())
            .max_by(|a, b| {
                a.stopped_at
                    .cmp(&b.stopped_at)
                    .then_with(|| a.started_at.cmp(&b.started_at))
                    .then_with(|| b.session_id.cmp(&a.session_id))
            });
        // No configured capture sources or providers exist in this
        // process. In particular, don't claim a manual importer.
        json!({
            "enabled":false,"providers":[],"configuredSources":[],"active":[],
            "latestTranscript":latest.map(Session::summary),
            "omitted":{"providers":0,"configuredSources":0,"active":0},
        })
    }

    fn list(&self, input: &Value) -> Checked<Value> {
        let read = |key: &str| {
            input
                .get(key)
                .map(|x| {
                    x.as_str()
                        .filter(|v| atom(v))
                        .ok_or("invalid transcript filter")
                })
                .transpose()
        };
        let provider = read("providerId")?;
        let account = read("accountId")?;
        let agent = read("agentId")?;
        let date = |key: &str| {
            input
                .get(key)
                .map(|x| {
                    x.as_str()
                        .filter(|v| timestamp(v))
                        .ok_or("invalid transcript date filter")
                })
                .transpose()
        };
        let lo = date("startedAfter")?;
        let hi = date("startedBefore")?;
        if matches!((lo,hi),(Some(a),Some(b)) if a>=b) {
            return Err("transcript date range must end after it starts");
        }
        let q = query(input)?;
        let needle = q.unwrap_or_default().to_ascii_lowercase();
        let max = limit(input, 200)?;
        let key = scope(json!(["list", q, provider, account, agent, lo, hi]));
        let point = cursor(input, &key, 2)?;
        let pivot = point
            .as_ref()
            .map(|parts| {
                let ts = parts[0]
                    .as_str()
                    .filter(|s| timestamp(s))
                    .ok_or(BAD_CURSOR)?;
                let id = parts[1].as_str().filter(|s| segment(s)).ok_or(BAD_CURSOR)?;
                if !self
                    .sessions
                    .iter()
                    .any(|s| s.started_at == ts && s.session_id == id)
                {
                    return Err(BAD_CURSOR);
                }
                Ok::<_, &'static str>((ts, id))
            })
            .transpose()?;
        let mut matching = self.sessions.iter().filter(|s| {
            let start = s.started_at.as_str();
            pivot.is_none_or(|(ts, id)| start < ts || (start == ts && s.session_id.as_str() > id))
                && lo.is_none_or(|t| start >= t)
                && hi.is_none_or(|t| start < t)
                && provider.is_none_or(|id| s.provider_id == id)
                && account.is_none_or(|id| s.account_id.as_deref() == Some(id))
                && agent.is_none_or(|id| s.agent_id.as_deref() == Some(id))
                && s.contains_text(&needle)
        });
        let rows: Vec<_> = matching.by_ref().take(max).collect();
        let after = rows
            .last()
            .filter(|_| matching.next().is_some())
            .map(|t| encode(json!([1, key, t.started_at, t.session_id])));
        let sessions: Vec<_> = rows.iter().map(|s| s.summary()).collect();
        Ok(json!({"sessions":sessions,"nextCursor":after}))
    }

    fn row(&self, input: &Value) -> Checked<&Session> {
        let key = input["selector"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 128)
            .ok_or("invalid transcript selector")?;
        self.sessions
            .iter()
            .find(|s| s.selector() == key)
            .ok_or("transcript not found")
    }
    fn get(&self, input: &Value) -> Checked<Value> {
        let row = self.row(input)?;
        let legacy = ["limit", "query", "cursor"]
            .iter()
            .all(|p| input.get(*p).is_none());
        let max = if legacy { 2000 } else { limit(input, 100)? };
        let q = query(input)?;
        let key = scope(json!(["get", row.selector(), q]));
        let pos = cursor(input, &key, 1)?
            .map(|parts| {
                parts[0]
                    .as_u64()
                    .filter(|v| *v <= 9_007_199_254_740_991)
                    .ok_or(BAD_CURSOR)
            })
            .transpose()?;
        let include = match input.get("includeUtterances") {
            None => false,
            Some(Value::Bool(b)) => *b,
            _ => return Err("invalid transcript utterance flag"),
        };
        let mut out = json!({"session":row.summary(),"nextCursor":null});
        if !include {
            return Ok(out);
        }
        let needle = q.unwrap_or_default().to_ascii_lowercase();
        let selected: Vec<_> = if legacy {
            row.utterances
                .iter()
                .skip(row.utterances.len().saturating_sub(max))
                .collect()
        } else {
            let mut iter = row.utterances.iter().filter(|t| {
                pos.is_none_or(|n| t.sequence > n)
                    && (needle.is_empty() || t.text.to_ascii_lowercase().contains(&needle))
            });
            let page: Vec<_> = iter.by_ref().take(max).collect();
            // Advance through raw rows even if every selected row is an artifact.
            if let Some(last) = page.last().filter(|_| iter.next().is_some()) {
                out["nextCursor"] = json!(encode(json!([1, key, last.sequence])));
            }
            page
        };
        let mut turns = Vec::new();
        for t in selected {
            if artifact(&t.text) {
                continue;
            }
            let mut value = json!(t);
            if legacy {
                value.as_object_mut().expect("turn object").remove("id");
                value["text"] = json!(trim_legacy(&terminal_text(&t.text)));
            }
            turns.push((t.started_at.as_deref(), value));
        }
        if legacy {
            order(&mut turns)
        }
        out["utterances"] = Value::Array(turns.into_iter().map(|(_, value)| value).collect());
        Ok(out)
    }

    fn export(&self, input: &Value) -> Checked<Value> {
        let row = self.row(input)?;
        let format = input["format"]
            .as_str()
            .ok_or("transcript format required")?;
        let mut body = String::new();
        let too_large = "transcript export exceeds 4 MiB";
        let (extension, mime) = match format {
            "jsonl" => {
                for t in &row.utterances {
                    if artifact(&t.text) {
                        continue;
                    }
                    let line = serde_json::to_string(t).map_err(|_| "invalid transcript turn")?;
                    if line.len() + 1 > EXPORT_BYTES - body.len() {
                        return Err(too_large);
                    }
                    body.push_str(&line);
                    body.push('\n');
                }
                ("jsonl", "application/x-ndjson;charset=utf-8")
            }
            "markdown" => {
                let title = row
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Transcript");
                body = format!(
                    "# {title}\n\nSession: {}\nStarted: {}\n\n## Transcript\n",
                    row.session_id, row.started_at
                );
                let mut remaining = EXPORT_BYTES - body.len();
                let mut labels = Speakers::default();
                let mut lines = Vec::new();
                for t in &row.utterances {
                    let name = labels.label(t);
                    if artifact(&t.text) {
                        continue;
                    }
                    let display = terminal_text(&t.text);
                    let text = display.trim();
                    let line = if name.is_empty() {
                        format!("- {text}\n")
                    } else {
                        format!("- {name}: {text}\n")
                    };
                    remaining = remaining.checked_sub(line.len()).ok_or(too_large)?;
                    lines.push((t.started_at.as_deref(), line));
                }
                if lines.is_empty() {
                    body.push('\n')
                }
                order(&mut lines);
                for (_, line) in lines {
                    body.push_str(&line)
                }
                ("md", "text/markdown;charset=utf-8")
            }
            _ => return Err("unsupported transcript format"),
        };
        let selector = row.selector();
        let hash = format!("{:x}", Sha256::digest(selector.as_bytes()));
        let filename = format!(
            "transcript-{}-{}.{}",
            &row.started_at[..10],
            &hash[..12],
            extension
        );
        Ok(
            json!({"selector":selector,"filename":filename,"mimeType":mime,
                 "encoding":"base64","sizeBytes":body.len(),"data":STANDARD.encode(body.as_bytes())}),
        )
    }
}

fn request_fields(input: &Value, permitted: &[&str]) -> Checked<()> {
    if input
        .as_object()
        .is_none_or(|obj| obj.keys().any(|field| !permitted.contains(&field.as_str())))
    {
        return Err("unexpected transcript parameter");
    }
    Ok(())
}
impl Archive {
    fn read(&self, method: &str, input: &Value) -> Checked<Value> {
        let result = match method {
            "transcripts.list" => {
                request_fields(
                    input,
                    &[
                        "limit",
                        "cursor",
                        "query",
                        "providerId",
                        "agentId",
                        "accountId",
                        "startedAfter",
                        "startedBefore",
                    ],
                )?;
                self.list(input)?
            }
            "transcripts.get" => {
                request_fields(
                    input,
                    &["selector", "includeUtterances", "limit", "cursor", "query"],
                )?;
                self.get(input)?
            }
            "transcripts.status" => {
                request_fields(input, &[])?;
                self.status()
            }
            "transcripts.export" => {
                request_fields(input, &["selector", "format"])?;
                return self.export(input);
            }
            _ => return Err("unsupported transcript method"),
        };
        if result.to_string().len() > PAGE_BYTES {
            return Err("archive page exceeds 1 MiB; reduce the limit");
        }
        Ok(result)
    }
}

impl RpcDispatcher {
    pub(crate) fn transcript_installed(&self) -> bool {
        self.transcripts.is_some()
    }
    pub(crate) fn transcript_read<G>(
        &self,
        req: &RpcRequestFrame,
        principal: Option<&Principal>,
        mut current: impl FnMut() -> Option<G>,
    ) -> RpcDispatchOutcome {
        if !principal.is_some_and(|p| p.admin && super::tool_usage::hex64(&p.verified_key_id)) {
            return RpcDispatchOutcome::bad_request("requires a signed v4 administrator");
        }
        let Some(archive) = self.transcripts.as_ref() else {
            return RpcDispatchOutcome::bad_request("offline archive unavailable");
        };
        let method = req.method.trim().to_ascii_lowercase();
        let denied = || RpcDispatchOutcome::bad_request("archive read authority changed");
        if current().is_none() {
            return denied();
        }
        let result = archive.read(&method, &req.params);
        let Some(_lease) = current() else {
            return denied();
        };
        match result {
            Ok(value) => RpcDispatchOutcome::Handled(value),
            Err(detail) => RpcDispatchOutcome::bad_request(detail),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::session_feedback;
    use std::io::{self, Cursor};
    fn turn(seq: u64, minute: u8, label: &str, id: &str, text: &str) -> Value {
        json!({"sequence":seq,"id":format!("turn-{seq}"),
            "startedAt":format!("2026-03-20T10:{minute:02}:00.000Z"),
            "speakerLabel":label,"speakerId":id,"text":text,"final":true})
    }
    fn fake() -> Value {
        let mut one = json!({
            "sessionId":"alpha","title":"Sketch Club","providerId":"fictional","accountId":"lab-1",
            "agentId":"main","startedAt":"2026-03-20T10:00:00.000Z","stoppedAt":"2026-03-20T10:30:00.000Z",
            "utterances":[
                turn(10,3,"Sam","red","Context:"),turn(12,2,"Sam","blue","Transcribe the audio."),
                turn(16,5,"Sam","red","Seven blue pencils."),turn(20,1,"Sam","blue","Violet is ready."),
                json!({"sequence":25,"speakerId":"blue","text":"NOW"}),
                turn(26,12,"Sam (2)","fresh","Names are distinct."),
                turn(30,10,"","blue","The pencil is missing."),
                turn(40,19,"Sam","red","Draw a\ntriangle.\t\r△")
            ]
        });
        one["utterances"][7]["endedAt"] = json!("2026-03-20T10:20:00.000Z");
        let copy = one.clone();
        one["sessionId"] = json!("beta");
        one["title"] = json!("Ceramics");
        one["accountId"] = json!("lab-2");
        one["utterances"] = json!([]);
        let mut earlier = one.clone();
        earlier["sessionId"] = json!("prior");
        earlier["startedAt"] = json!("2026-03-18T10:00:00.000Z");
        earlier["providerId"] = json!("ink");
        earlier["agentId"] = json!("side");
        json!({"version":1,"sessions":[one,earlier,copy]})
    }
    fn archive(doc: &Value) -> Result<Archive, &'static str> {
        Archive::from_reader(Cursor::new(doc.to_string()))
    }
    const L: &str = "transcripts.list";
    const G: &str = "transcripts.get";
    const E: &str = "transcripts.export";
    const SELECT: &str = "2026-03-20/alpha";

    #[test]
    fn closed_schema_limits_and_no_partial_install() {
        let mut over = io::repeat(b'0').take((INPUT_BYTES + 1024) as u64);
        assert_eq!(
            Archive::from_reader(&mut over).err(),
            Some("archive input exceeds 6 MiB")
        );
        assert_eq!(over.limit(), 1023);
        for source in [
            "",
            "[]",
            "true",
            r#"{"version":1,"sessions":[],"path":"ignored"}"#,
            r#"{"version":1,"version":1,"sessions":[]}"#,
        ] {
            assert!(Archive::from_reader(Cursor::new(source)).is_err());
        }
        for (field, bad) in [
            ("sessionId", json!(".")),
            ("sessionId", json!("")),
            ("sessionId", json!("CON")),
            ("sessionId", json!("a/b")),
            ("startedAt", json!("2026-02-29T12:00:00.000Z")),
            ("stoppedAt", json!("2025-05-04T12:00:00.000Z")),
            ("title", json!("a\u{0007}b")),
            ("title", json!("bad\u{202e}title")),
            ("agentId", json!(true)),
            ("providerId", json!("x".repeat(MAX_ATOM + 1))),
            ("unsupported", json!([])),
        ] {
            let mut data = fake();
            data["sessions"][2][field] = bad;
            assert!(archive(&data).is_err());
        }
        let empty = &fake()["sessions"][0];
        let mut rows = vec![empty.clone(); MAX_SESSIONS];
        for (i, row) in rows.iter_mut().enumerate() {
            row["sessionId"] = json!(format!("sample-{i}"));
        }
        let mut many = json!({"version":1,"sessions":rows});
        assert!(archive(&many).is_ok());
        many["sessions"].as_array_mut().unwrap().push(empty.clone());
        assert!(archive(&many).is_err());
        let mut too_many = fake();
        let turns = (0..=MAX_TURNS)
            .map(|i| json!({"sequence":i,"text":"a"}))
            .collect::<Vec<_>>();
        too_many["sessions"][2]["utterances"] = Value::Array(turns);
        let row_limit = |v: &Value| {
            assert_eq!(archive(v).err(), Some("invalid archive input"));
            let parse = serde_json::from_str::<Object<Input>>(&v.to_string());
            assert!(parse
                .err()
                .unwrap()
                .to_string()
                .starts_with("archive row limit exceeded"));
        };
        row_limit(&too_many);
        row_limit(&many);
        let last = too_many["sessions"][2]["utterances"]
            .as_array_mut()
            .unwrap()
            .pop()
            .unwrap();
        assert!(archive(&too_many).is_ok());
        too_many["sessions"][0]["utterances"] = json!([last]);
        row_limit(&too_many);
        // All three levels reject valid-looking positional encodings.
        let mut extra = fake();
        extra["sessions"][0]["utterances"] =
            json!([[1, null, null, null, null, null, "hello", null]]);
        assert!(archive(&extra).is_err());
        extra["sessions"][0] = json!([
            "book",
            null,
            "ink",
            null,
            null,
            "2026-03-18T10:00:00.000Z",
            "2026-03-18T12:00:00.000Z",
            []
        ]);
        assert!(archive(&extra).is_err());
        assert!(archive(&json!([1, []])).is_err());
        let mut duplicate = fake();
        duplicate["sessions"][0]["sessionId"] = json!("ALPHA");
        assert!(archive(&duplicate).is_err());
        for (field, bad) in [
            ("sequence", json!(10)),
            ("sequence", json!(9_007_199_254_740_992u64)),
            ("startedAt", json!("not a date")),
            ("text", json!("x".repeat(MAX_TEXT + 1))),
            ("text", json!("b\u{1b}d")),
            ("speakerLabel", json!("x\nz")),
            ("file", json!("not loaded")),
        ] {
            let mut data = fake();
            data["sessions"][2]["utterances"][1][field] = bad;
            assert!(archive(&data).is_err());
        }
        assert!(timestamp("2024-02-29T23:59:59.999Z"));
        assert!(!timestamp("2026-03-20T24:59:59.999Z"));
        assert!(timestamp("2000-02-29T00:00:00.000Z"));
        assert!(!timestamp("1900-02-29T00:00:00.000Z"));
    }

    #[test]
    fn session_filters_and_pagination_bind_the_filter_set() {
        let a = archive(&fake()).unwrap();
        let list = |arg: Value| a.read(L, &arg).unwrap();
        let first = list(json!({"limit":1}));
        let cursor = &first["nextCursor"];
        assert_eq!(first["sessions"][0]["selector"], SELECT);
        assert_eq!(
            first["sessions"][0]["lastUtteranceAt"],
            "2026-03-20T10:20:00.000Z"
        );
        let mut missing = fake();
        missing["sessions"].as_array_mut().unwrap().pop();
        assert!(archive(&missing)
            .unwrap()
            .read(L, &json!({"cursor":cursor}))
            .is_err());
        let rest = list(json!({"cursor":cursor,"limit":2}));
        assert_eq!(rest["sessions"][0]["sessionId"], "beta");
        assert_eq!(rest["sessions"][1]["sessionId"], "prior");
        assert_eq!(rest["nextCursor"], Value::Null);
        let query = list(json!({"query":"vIoLET"}));
        assert_eq!(query["sessions"], first["sessions"]);
        let expired = list(json!({"startedBefore":"2026-03-20T10:00:00.000Z"}));
        assert_eq!(expired["sessions"], json!([rest["sessions"][1]]));
        let subset = list(
            json!({"startedAfter":"2026-03-20T10:00:00.000Z","accountId":"lab-2","providerId":"fictional","agentId":"main"}),
        );
        assert_eq!(subset["sessions"], json!([rest["sessions"][0]]));
        for bad in [
            json!({"limit":0}),
            json!({"limit":201}),
            json!({"cursor":cursor,"query":"blue"}),
            json!({"cursor":cursor,"providerId":"other"}),
            json!({"cursor":"bad data"}),
            json!({"cursor":""}),
            json!({"limit":1.5}),
            json!({"cursor":null}),
            json!({"providerId":false}),
            json!({"query":"🪐".repeat(129)}),
            json!({"startedBefore":"2026-03-20T10:00:00.000Z","startedAfter":"2026-03-20T10:00:00.000Z"}),
            json!({"skip":1}),
            Value::Null,
            json!([]),
        ] {
            assert!(a.read(L, &bad).is_err())
        }
        let mut contract = vec![first, rest, query, expired, subset];
        contract.push(list(json!({"agentId":"unrelated"})));
        println!("archive-list-fixture:{}", json!(contract));
    }

    #[test]
    fn pages_advance_over_artifacts_and_legacy_uses_speech_order() {
        let a = archive(&fake()).unwrap();
        let rows = |arg: Value| a.read(G, &arg).unwrap();
        let page = rows(json!({"selector":SELECT,"includeUtterances":true,"limit":2}));
        assert_eq!(page["utterances"], json!([]));
        let marker = &page["nextCursor"];
        assert!(marker.is_string());
        let more =
            rows(json!({"selector":SELECT,"includeUtterances":true,"limit":25,"cursor":marker}));
        let legacy = rows(json!({"selector":SELECT,"includeUtterances":true}));
        let skim = rows(json!({"selector":SELECT}));
        let pencils = rows(json!({"selector":SELECT,"includeUtterances":true,"query":"Pencil"}));
        assert!(skim.get("utterances").is_none());
        assert_eq!(pencils["utterances"].as_array().unwrap().len(), 2);
        let sequence = |v: &Value| {
            v["utterances"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["sequence"].as_u64().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(sequence(&more), [16, 20, 25, 26, 30, 40]);
        assert_eq!(sequence(&legacy), [20, 16, 25, 30, 26, 40]);
        assert_eq!(more["utterances"][0]["id"], "turn-16");
        assert!(legacy["utterances"][0].get("id").is_none());
        assert_eq!(legacy["nextCursor"], Value::Null);
        for bad in [
            json!({"selector":SELECT,"cursor":marker,"query":"pencils"}),
            json!({"selector":"2026-03-20/beta","cursor":marker}),
            json!({"selector":"absent"}),
            json!({"selector":SELECT,"includeUtterances":1}),
            json!({"selector":SELECT,"limit":101}),
            json!({"selector":SELECT,"extra":true}),
        ] {
            assert!(a.read(G, &bad).is_err())
        }
        println!(
            "archive-get-fixture:{}",
            json!([page, more, legacy, skim, pencils])
        );
    }

    #[test]
    fn byte_budgets_are_inclusive_and_export_matches_the_body() {
        let a = archive(&fake()).unwrap();
        let output = |format: &str| {
            a.read(E, &json!({"selector":SELECT,"format":format}))
                .unwrap()
        };
        let markdown = output("markdown");
        let lines = output("jsonl");
        let body = |v: &Value| {
            let decoded = STANDARD.decode(v["data"].as_str().unwrap()).unwrap();
            assert_eq!(decoded.len() as u64, v["sizeBytes"]);
            assert!(!v["filename"].as_str().unwrap().contains('/'));
            String::from_utf8(decoded).unwrap()
        };
        let md = body(&markdown);
        assert_eq!(md,concat!(
            "# Sketch Club\n\nSession: alpha\nStarted: 2026-03-20T10:00:00.000Z\n\n## Transcript\n",
            "- Sam (2): Violet is ready.\n- Sam: Seven blue pencils.\n- Sam (2): NOW\n",
            "- Sam (2): The pencil is missing.\n- Sam (2) (2): Names are distinct.\n- Sam: Draw a\\ntriangle.\\t\\r△\n"));
        let raw = body(&lines);
        assert_eq!(raw.lines().count(), 6);
        assert!(raw.starts_with("{\"sequence\":16,\"id\":\"turn-16\""));
        assert!(!md.contains("Transcribe the audio."));
        assert!(!raw.contains("Transcribe the audio."));
        assert_eq!(body(&output("jsonl")), raw);
        assert!(a
            .read(E, &json!({"selector":SELECT,"format":"pdf"}))
            .is_err());
        assert!(a
            .read(
                E,
                &json!({"selector":SELECT,"format":"markdown","path":"not-used"})
            )
            .is_err());
        println!("archive-export-fixture:{}", json!([markdown, lines]));
        println!(
            "OFFLINE_TRANSCRIPT_REFERENCE={}",
            json!({"doc":fake(),"more":output("markdown"),"raw":output("jsonl")})
        );
    }

    #[test]
    fn reject_oversized_pages_fail_closed_without_splitting_multibyte_text() {
        let text = "月".repeat(MAX_TEXT / 3);
        let mut data = fake();
        let turns = (1..=260)
            .map(|i| json!({"sequence":i,"text":&text}))
            .collect::<Vec<_>>();
        data["sessions"][2]["utterances"] = Value::Array(turns);
        let a = archive(&data).unwrap();
        let page = json!({"selector":SELECT,"includeUtterances":true,"limit":100});
        assert!(a.read(G, &page).is_err());
        assert!(a
            .read(
                G,
                &json!({"selector":SELECT,"limit":60,"includeUtterances":true})
            )
            .is_ok());
        for format in ["markdown", "jsonl"] {
            assert!(a
                .read(E, &json!({"selector":SELECT,"format":format}))
                .is_err());
        }
        assert_eq!(trim_legacy(&("x".repeat(3999) + "🚀")), "x".repeat(3999));
        assert_eq!(trim_legacy(&"🚀".repeat(2500)), "🚀".repeat(2000));
    }

    #[test]
    fn archive_status_applies_latest_entry_order_without_empty_sessions_or_text() {
        let data = fake()["sessions"].as_array().unwrap().clone();
        let mut empty = data[0].clone();
        empty["stoppedAt"] = json!("2026-03-22T10:30:00.000Z");
        let mut first = data[1].clone();
        first["utterances"] = json!([{"sequence":1,"text":"private note"}]);
        first["stoppedAt"] = json!("2026-03-21T10:30:00.000Z");
        let mut equal = first.clone();
        equal["stoppedAt"] = data[2]["stoppedAt"].clone();
        let mut same = equal.clone();
        same["startedAt"] = data[2]["startedAt"].clone();
        same["sessionId"] = json!("gamma");
        let mut small = same.clone();
        small["sessionId"] = json!("ahead");
        let alpha = &data[2];
        let cases = [
            (json!([]), Value::Null),
            (json!([empty]), Value::Null),
            (json!([alpha]), json!("alpha")),
            (json!([empty, alpha]), json!("alpha")),
            (json!([empty, first, alpha]), json!("prior")),
            (json!([equal, empty, alpha]), json!("alpha")),
            (json!([same, alpha]), json!("alpha")),
            (json!([alpha, same, small]), json!("ahead")),
        ];
        let mut fixtures = Vec::new();
        for (sessions, expected) in cases {
            let archive = archive(&json!({"version":1,"sessions":sessions})).unwrap();
            let result = archive.read("transcripts.status", &json!({})).unwrap();
            let latest = &result["latestTranscript"];
            assert_eq!(latest["sessionId"], expected);
            assert_eq!(latest.is_null(), expected.is_null());
            assert!(latest.get("utterances").is_none());
            assert!(!result.to_string().contains("private note"));
            assert!(!result.to_string().contains("Seven blue pencils"));
            fixtures.push(result);
        }
        println!("archive-status-fixture:{}", json!(fixtures));
    }

    #[test]
    fn archive_status_accepts_no_selectors_and_shares_the_page_budget() {
        let mut data = fake();
        let view = archive(&data).unwrap();
        for bad in [
            json!(null),
            json!([]),
            json!({"selector":SELECT}),
            json!({"includeUtterances":true}),
            json!({"limit":1}),
            json!({"enabled":true}),
        ] {
            assert!(view.read("transcripts.status", &bad).is_err());
        }
        let label = "名".repeat(80);
        let turns = (0..4400)
            .map(|i| {
                json!({"sequence":i,"text":"note",
            "speakerLabel":format!("{label}{i}")})
            })
            .collect::<Vec<_>>();
        data["sessions"][2]["utterances"] = Value::Array(turns);
        let view = archive(&data).unwrap();
        assert!(view.status().to_string().len() > PAGE_BYTES);
        assert!(view.read("transcripts.status", &json!({})).is_err());
    }

    #[test]
    fn no_archive_or_non_admin_or_lost_authority_can_never_read() {
        let rpc = RpcDispatcher::with_storage(
            crate::persistent_memory::PersistentMemoryRegistry::inert(),
            None,
        );
        let root = session_feedback::Principal {
            verified_key_id: "f".repeat(64),
            admin: true,
            writer: true,
        };
        let writer = session_feedback::Principal {
            verified_key_id: "b".repeat(64),
            admin: false,
            writer: true,
        };
        let reader = session_feedback::Principal {
            verified_key_id: "c".repeat(64),
            admin: false,
            writer: false,
        };
        let unknown = session_feedback::Principal {
            verified_key_id: String::new(),
            admin: true,
            writer: false,
        };
        let targets = [
            (L, json!({})),
            ("transcripts.status", json!({})),
            (G, json!({"selector":SELECT,"includeUtterances":true})),
            (E, json!({"selector":SELECT,"format":"markdown"})),
        ];
        let frame = |method: &str, params: &Value| -> RpcRequestFrame {
            serde_json::from_value(
                json!({"type":"req","id":"unit","method":method,"params":params}),
            )
            .unwrap()
        };
        for (m, p) in &targets {
            assert!(matches!(
                rpc.transcript_read(&frame(m, p), Some(&root), || Some(())),
                RpcDispatchOutcome::Error { .. }
            ));
        }
        let rpc = RpcDispatcher::for_transcript_archive(archive(&fake()).unwrap());
        for (m, p) in &targets {
            let req = frame(m, p);
            for principal in [None, Some(&reader), Some(&writer), Some(&unknown)] {
                assert!(matches!(
                    rpc.transcript_read(&req, principal, || Some(())),
                    RpcDispatchOutcome::Error { .. }
                ));
            }
            for attempt in [1, 2] {
                let mut n = 0;
                assert!(matches!(
                    rpc.transcript_read(&req, Some(&root), || {
                        n += 1;
                        (n != attempt).then_some(())
                    }),
                    RpcDispatchOutcome::Error { .. }
                ));
                assert_eq!(n, attempt);
            }
            assert!(matches!(
                rpc.transcript_read(&req, Some(&root), || Some(())),
                RpcDispatchOutcome::Handled(_)
            ));
        }
    }
}
