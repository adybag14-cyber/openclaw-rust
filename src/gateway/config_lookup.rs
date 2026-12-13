//! Static schema of the Rust gateway document, not the bootstrap TOML file.
//! The lookup never introspects a live profile, provider or credential.
use super::*;
use std::sync::LazyLock;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    path: String,
}

static SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    let store = json!({"type":"string","minLength":1,"maxLength":2048});
    let model = json!({"type":"object","properties":{
        "id":{"type":"string"},"name":{"type":"string"},"provider":{"type":"string"},
        "contextWindow":{"type":"integer","minimum":1},"reasoning":{"type":"boolean"},
        "fallbackProviders":{"type":"array","items":{"type":"string"}}
    }});
    let provider = json!({"type":"object","properties":{
        "baseUrl":{"type":"string"},"apiKey":{"type":"string","writeOnly":true},
        "models":{"type":"array","items":model}
    }});
    let target = json!({"type":"object","properties":{
        "mode":{"type":"string","enum":["current"]},
        "agentId":{"type":"string"},"sessionKey":{"type":"string"}
    }});
    let stores = json!({"type":"object","properties":{"storePath":store}});
    json!({
        "type":"object",
        "properties":{
            "config":stores,
            "voicewake":{"type":"object","properties":{"routing":{"type":"object","properties":{
                "defaultTarget":target,"updatedAtMs":{"type":"number"},
                "routes":{"type":"array","maxItems":512,"items":{"type":"object","properties":{
                    "trigger":{"type":"string"},"target":target
                }}}
            }}}},
            "session":{"type":"object","properties":{"mainKey":{"type":"string"},"storePath":store}},
            "cron":{"type":"object","properties":{
                "enabled":{"type":"boolean"},"storePath":store,
                "webhook":{"type":"string"},"webhookToken":{"type":"string","writeOnly":true}
            }},
            "memory":{"type":"object","properties":{
                "enabled":{"type":"boolean"},"zvecStorePath":store,"graphStorePath":store,
                "maxEntries":{"type":"integer","minimum":64,"maximum":500000},
                "recallTopK":{"type":"integer","minimum":1,"maximum":64},
                "recallMinScore":{"type":"number","minimum":-1,"maximum":1}
            }},
            "idempotency":{"type":"object","properties":{
                "storePath":store, "ttlMs":{"type":"integer","minimum":0},
                "maxEntries":{"type":"integer","minimum":0}
            }},
            "talk":{"type":"object","properties":{
                "outputFormat":{"type":"string"},"interruptOnSpeech":{"type":"boolean"}
            }},
            "ui":{"type":"object","properties":{"seamColor":{"type":"string"}}},
            "runtime":{"type":"object","properties":{
                "profile":{"type":"string","enum":["core","edge"]},
                "selfHealing":{"type":"object","properties":{
                    "enabled":{"type":"boolean"},"maxAttempts":{"type":"integer"}
                }}
            }},
            "models":{"type":"object","properties":{
                "catalog":{"type":"array","items":model},
                "providers":{"type":"object","additionalProperties":provider}
            }},
            "agents":{"type":"object","properties":{
                "list":{"type":"array","items":{"type":"object","properties":{
                    "id":{"type":"string"},"name":{"type":"string"},"workspace":{"type":"string"},
                    "default":{"type":"boolean"}
                }}}
            }}
        }
    })
});

static HINTS: LazyLock<Value> = LazyLock::new(|| {
    json!({
        "memory.recallTopK":{"label":"Recall count","help":"Maximum matching memories per turn."},
        "memory.recallMinScore":{"label":"Minimum similarity"},
        "cron.webhookToken":{"sensitive":true,"label":"Webhook token"},
        "models.providers.*.apiKey":{"sensitive":true,"label":"Provider key"},
        "session.storePath":{"label":"Session store"},
        "cron.storePath":{"label":"Scheduler store"}
    })
});

pub(super) fn full() -> Value {
    json!({"schema":&*SCHEMA, "uiHints":&*HINTS, "version":"rust-parity-1","generatedAt":now_ms().to_string()})
}

fn canonical(path: &str) -> Option<Vec<String>> {
    if path == "." {
        return Some(vec![]);
    }
    if path.is_empty()
        || path.len() > 1024
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_./[]-*".contains(&b))
    {
        return None;
    }
    let mut parts = Vec::new();
    for segment in path.split('.').filter(|s| !s.is_empty()) {
        let mut fields = segment.split('[');
        let head = fields.next()?;
        if !head.is_empty() {
            if head.contains(']') || matches!(head, "__proto__" | "prototype" | "constructor") {
                return None;
            }
            parts.push(head.to_owned());
        }
        for field in fields {
            let key = field.strip_suffix(']')?;
            if key != "*" && !key.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            parts.push(if key.is_empty() {
                "*".to_owned()
            } else {
                key.to_owned()
            });
        }
    }
    (1..=32).contains(&parts.len()).then_some(parts)
}

fn append(base: &str, suffix: &str) -> String {
    if base.is_empty() {
        suffix.to_owned()
    } else {
        format!("{base}.{suffix}")
    }
}

fn wildcard(node: &Value) -> Option<&Value> {
    node.get("items")
        .or_else(|| node.get("additionalProperties"))
        .filter(|v| v.is_object())
}
fn add_hint(row: &mut Value, key: &str) {
    if let Some(hint) = HINTS.get(key) {
        row["hint"] = hint.clone();
        row["hintPath"] = json!(key);
    }
}

fn lookup(raw: &str) -> Option<Value> {
    let parts = canonical(raw)?;
    let mut node = &*SCHEMA;
    let mut hint_path = String::new();
    for part in &parts {
        if let Some(child) = node["properties"].get(part) {
            hint_path = append(&hint_path, part);
            node = child;
        } else {
            if node["type"] == "array" && part != "*" && !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            node = wildcard(node)?;
            hint_path = append(&hint_path, "*");
        }
    }
    let path = parts.join(".");
    let mut children = Vec::new();
    let mut add = |key: &str, child: &Value| {
        let required = node["required"]
            .as_array()
            .is_some_and(|r| r.iter().any(|v| v == key));
        let mut entry = json!({
            "key":key,"path":append(&path,key),"required":required,"type":child["type"],
            "hasChildren":child["properties"].is_object() || wildcard(child).is_some()
        });
        add_hint(&mut entry, &append(&hint_path, key));
        children.push(entry);
    };
    if let Some(properties) = node["properties"].as_object() {
        for (key, child) in properties {
            add(key, child);
        }
    }
    if let Some(child) = wildcard(node) {
        add("*", child);
    }
    let mut schema = node.clone();
    for key in ["properties", "items", "additionalProperties"] {
        schema.as_object_mut()?.remove(key);
    }
    let mut value =
        json!({"path":if path.is_empty(){"."}else{&path},"schema":schema,"children":children});
    add_hint(&mut value, &hint_path);
    Some(value)
}

impl RpcDispatcher {
    pub(super) async fn handle_config_schema_lookup(
        &self,
        req: &RpcRequestFrame,
    ) -> RpcDispatchOutcome {
        match decode_params::<Query>(&req.params)
            .ok()
            .and_then(|query| lookup(&query.path))
        {
            Some(data) => RpcDispatchOutcome::Handled(data),
            None => RpcDispatchOutcome::bad_request("config schema path not found"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exposes_projection_not_config_values() {
        let root = lookup(".").unwrap();
        assert!(root["children"].as_array().unwrap().len() >= 8);
        assert_eq!(root["schema"], json!({"type":"object"}));
        assert_eq!(
            lookup("models.providers.local.models[4].id").unwrap()["path"],
            "models.providers.local.models.4.id"
        );
        assert_eq!(
            lookup("agents.list[].id").unwrap()["schema"]["type"],
            "string"
        );
        assert_eq!(
            lookup("memory..recallTopK").unwrap()["schema"]["maximum"],
            64
        );
        let secret = lookup("models.providers.local.apiKey").unwrap();
        assert_eq!(secret["hint"]["sensitive"], true);
        assert_eq!(secret["hintPath"], "models.providers.*.apiKey");
        assert!(secret["schema"].get("default").is_none());
        for invalid in [
            "",
            "....",
            "memory.other",
            "agents.list[-1]",
            "agents.list.name",
            "models.providers.__proto__",
            "memory.default key",
        ] {
            assert!(lookup(invalid).is_none(), "{invalid}");
        }
        println!("config-fixture:{}", json!([full(), root, secret]));
    }
}
