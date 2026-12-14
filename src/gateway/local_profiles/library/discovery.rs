//! Read-only discovery of a signed device's own authoring library.
//! No network, filesystem lookup, installation, execution or "safe" verdict.
//! In particular a review reference can never fall back to a same-named
//! registry skill, a different revision, or another profile's library.
use super::*;

const CATEGORY: &str = "personal";
const REGISTRY: &str = "local-library";
const CARD: &str = "references/skill-card.md";

pub(crate) fn handles(method: &str) -> bool {
    matches!(
        method,
        "skills.categories"
            | "skills.search"
            | "skills.detail"
            | "skills.files.get"
            | "skills.skillcard"
    )
}

fn reference(id: &str, item: &Record) -> String {
    format!("personal:{id}@{}", item.revision)
}

fn selector<'a>(library: &'a Library, key: &str) -> Checked<(&'a str, &'a Record)> {
    if key.len() > 128 {
        return Err(invalid());
    }
    library
        .0
        .iter()
        .find(|(id, r)| key == r.slug || key == reference(id, r))
        .map(|(id, r)| (id.as_str(), r))
        .ok_or_else(missing)
}

fn field<'a>(p: &'a Value, name: &str) -> Checked<&'a str> {
    p.get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        .ok_or_else(invalid)
}

fn optional<'a>(p: &'a Value, name: &str) -> Checked<Option<&'a str>> {
    p.get(name).map(|_| field(p, name)).transpose()
}

fn version(item: &Record) -> Checked<&Version> {
    item.versions.get(&item.revision).ok_or_else(unavailable)
}

fn description_of(item: &Record) -> Checked<&str> {
    description(&version(item)?.text, &item.slug).ok_or_else(unavailable)
}

fn card(item: &Record) -> Checked<Option<&str>> {
    Ok(version(item)?.files.get(CARD).map(String::as_str))
}

fn search(library: &Library, owner: &str, p: &Value) -> Checked<Value> {
    only(p, &["query", "category", "cursor", "limit"])?;
    let query = optional(p, "query")?.unwrap_or_default();
    let category = optional(p, "category")?;
    let cursor = optional(p, "cursor")?;
    let limit = match p.get("limit") {
        None => 20,
        Some(n) => n
            .as_u64()
            .filter(|n| (1..=100).contains(n))
            .ok_or_else(invalid)? as usize,
    };
    if query.len() > 1024
        || category.is_some_and(|s| {
            s.len() > 64
                || !s.as_bytes()[0].is_ascii_lowercase()
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
        || cursor.is_some_and(|c| c.len() > 4096 || !query.trim().is_empty())
    {
        return Err(invalid());
    }
    let q = query.trim().to_lowercase();
    let mut rows = Vec::new();
    if category.is_none_or(|c| c == CATEGORY) {
        for (id, item) in &library.0 {
            let desc = description_of(item)?;
            let score = if q.is_empty() {
                0
            } else if item.slug == q {
                4
            } else if item.slug.starts_with(&q) {
                3
            } else if item.slug.contains(&q) {
                2
            } else if desc.to_lowercase().contains(&q) {
                1
            } else {
                continue;
            };
            rows.push((score, id, item, desc));
        }
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.slug.cmp(&b.2.slug)));
    let revisions = rows
        .iter()
        .map(|(_, id, item, _)| (id, &item.revision, item.updated))
        .collect::<Vec<_>>();
    let token = digest(
        json!(["browse-v1", owner, category, revisions])
            .to_string()
            .as_bytes(),
    );
    let offset = match cursor {
        None => 0,
        Some(c) => {
            let (key, n) = c.split_once(':').ok_or_else(invalid)?;
            if key != token {
                return Err(invalid());
            }
            n.parse::<usize>()
                .ok()
                .filter(|i| *i > 0 && *i < rows.len() && i.to_string() == n)
                .ok_or_else(invalid)?
        }
    };
    let results = rows
        .iter()
        .skip(offset)
        .take(limit)
        .map(|(score, id, item, desc)| {
            json!({"score":score,"slug":item.slug,"categories":[CATEGORY],"registry":REGISTRY,
            "installRef":reference(id,item),"displayName":item.slug,"summary":desc,
            "official":false,"version":item.revision,"updatedAt":item.updated})
        })
        .collect::<Vec<_>>();
    let next = offset + results.len();
    let mut out = json!({"results":results});
    if q.is_empty() && next < rows.len() {
        out["nextCursor"] = json!(format!("{token}:{next}"));
    }
    Ok(out)
}

fn detail(library: &Library, p: &Value) -> Checked<Value> {
    only(p, &["slug", "version"])?;
    let (id, item) = selector(library, field(p, "slug")?)?;
    if optional(p, "version")?.is_some_and(|v| v != item.revision) {
        return Err(missing());
    }
    let reviewed = match card(item)? {
        Some(text) => json!({"status":"available","content":text}),
        None => json!({"status":"unavailable","reason":"No authored skill card."}),
    };
    Ok(json!({
        "registry":REGISTRY,"installRef":reference(id,item),
        "skill":{"slug":item.slug,"displayName":item.slug,"summary":description_of(item)?,
            "topics":[CATEGORY],"createdAt":item.created,"updatedAt":item.updated,"isOfficial":false},
        "latestVersion":{"version":item.revision,"createdAt":version(item)?.at},
        "card":reviewed,
        "security":{"status":"unavailable","reason":"No registry scan for a private authoring file."},
        "requirements":{"status":"unavailable","reason":"This local library is read-only for discovery."},
        "warnings":["Private library preview only. This reference cannot install or activate a skill."]
    }))
}

fn run(library: &Library, owner: &str, method: &str, p: &Value) -> Checked<Value> {
    if matches!(method, "skills.skillcard" | "skills.files.get")
        && optional(p, "agentId")?.is_some_and(|a| a != DEFAULT_AGENT_ID)
    {
        return Err(invalid());
    }
    match method {
        "skills.categories" => {
            only(p, &[])?;
            Ok(
                json!({"categories":[{"slug":CATEGORY,"label":"Personal library",
                "description":"Your private, local authoring files on this signed device."}]}),
            )
        }
        "skills.search" => search(library, owner, p),
        "skills.detail" => detail(library, p),
        "skills.files.get" => {
            only(p, &["agentId", "path"])?;
            let path = field(p, "path")?;
            let key = path
                .strip_suffix("/SKILL.md")
                .filter(|s| s.starts_with("personal:"))
                .ok_or_else(invalid)?;
            let (_, item) = selector(library, key)?;
            Ok(json!({"name":item.slug,"path":path,"content":version(item)?.text}))
        }
        "skills.skillcard" => {
            only(p, &["agentId", "skillKey"])?;
            let key = field(p, "skillKey")?;
            let (id, item) = selector(library, key)?;
            let text = card(item)?.ok_or_else(missing)?;
            Ok(
                json!({"schema":"openclaw.skills.skill-card.v1","skillKey":key,
                "path":format!("{}/{CARD}",reference(id,item)),"sizeBytes":text.len(),"content":text}),
            )
        }
        _ => Err(invalid()),
    }
}

pub(in crate::gateway::local_profiles) async fn read(
    store: &Store,
    principal: &Principal,
    method: &str,
    params: &Value,
) -> RpcDispatchOutcome {
    // A first browse should not allocate a new persistent profile.
    let state = store.state.lock().await;
    let id = state.identity(principal);
    let empty = Library::default();
    let library = state.profiles.get(&id).map_or(&empty, |p| &p.library);
    match run(library, &id, method, params) {
        Ok(result) => RpcDispatchOutcome::Handled(result),
        Err(err) => err,
    }
}
