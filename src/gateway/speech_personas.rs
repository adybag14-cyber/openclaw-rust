//! Project configured labels only. No provider initialization, option values,
//! files, preference reads or synthesis are part of this contract.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Map, Value};

const MAX_PERSONAS: usize = 128;
const MAX_PROVIDERS: usize = 32;

fn name(input: &str) -> Option<String> {
    let id = input.trim().to_ascii_lowercase();
    (!id.is_empty()
        && id.len() <= 63
        && id.as_bytes()[0].is_ascii_alphabetic()
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !matches!(id.as_str(), "constructor" | "prototype"))
    .then_some(id)
}

fn provider(input: &str) -> Option<String> {
    let id = name(input)?;
    Some(if id == "edge" { "microsoft".into() } else { id })
}

fn metadata(id: &str, entry: &Value) -> Option<Value> {
    let row = entry.as_object()?;
    if row.keys().any(|key| {
        !matches!(
            key.as_str(),
            "label" | "description" | "provider" | "providers" | "fallbackPolicy"
        )
    }) {
        return None;
    }

    let mut public = Map::new();
    public.insert("id".into(), json!(id));
    for (key, limit) in [("label", 160), ("description", 640)] {
        if let Some(value) = row.get(key) {
            let text = value.as_str()?;
            if text.len() > limit || text.chars().any(char::is_control) {
                return None;
            }
            public.insert(key.into(), json!(text));
        }
    }
    if let Some(value) = row.get("provider") {
        public.insert("provider".into(), json!(provider(value.as_str()?)?));
    }
    if let Some(value) = row.get("fallbackPolicy") {
        match value.as_str()? {
            "preserve-persona" | "provider-defaults" | "fail" => {
                public.insert("fallbackPolicy".into(), value.clone());
            }
            _ => return None,
        }
    }
    let mut seen = BTreeSet::new();
    let mut providers = Vec::new();
    if let Some(value) = row.get("providers") {
        let options = value.as_object()?;
        if options.len() > MAX_PROVIDERS {
            return None;
        }
        for (key, settings) in options {
            let normalized = provider(key)?;
            if !settings.is_object() || !seen.insert(normalized.clone()) {
                return None;
            }
            providers.push(normalized);
        }
    }
    public.insert("providers".into(), json!(providers));
    Some(Value::Object(public))
}

// This is the no-preference-file subset of upstream resolveTtsPersonaList.
// No request can supply or change the configuration being projected.
fn project(raw: &Value) -> Option<Value> {
    let cfg = raw.as_object()?;
    if cfg.contains_key("prefsPath") {
        return None;
    }
    let mut available = BTreeMap::new();
    if let Some(personas) = cfg.get("personas") {
        let entries = personas.as_object()?;
        if entries.len() > MAX_PERSONAS {
            return None;
        }
        for (key, entry) in entries {
            let id = name(key)?;
            let item = metadata(&id, entry)?;
            if available.insert(id, item).is_some() {
                return None;
            }
        }
    }
    let active = match cfg.get("persona") {
        Some(value) => Some(name(value.as_str()?)?).filter(|id| available.contains_key(id)),
        None => None,
    };
    Some(json!({"active":active,"personas":available.into_values().collect::<Vec<_>>()}))
}

pub(super) fn configured(config: &Value) -> Option<Value> {
    match config.as_object()?.get("tts") {
        Some(value) => project(value),
        None => Some(json!({"active":null,"personas":[]})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_read_only_and_provider_options_are_never_returned() {
        let samples = [
            json!({}),
            json!({"persona":"NotConfigured","personas":{"One":{}}}),
            json!({"persona":" GUEST ","personas":{
                "guest":{"label":"Guest","description":"Sample voice","provider":" EDGE ",
                    "providers":{"edge":{"speaker":"PRIVATE_FIXTURE"},"tone":{"data":"PRIVATE_FIXTURE"}},
                    "fallbackPolicy":"preserve-persona"},
                "Artist":{"label":"Artist","fallbackPolicy":"fail"}}}),
            json!({"persona":"Guest-2","personas":{
                "Guest-2":{"provider":"tone","fallbackPolicy":"provider-defaults"},
                "Guest-1":{"providers":{}}}}),
        ];
        let mut cases = Vec::new();
        for raw in samples {
            let config = json!({"tts":raw});
            let actual = configured(&config).expect("valid metadata");
            assert!(!actual.to_string().contains("PRIVATE_FIXTURE"));
            assert_eq!(actual, project(&raw).unwrap());
            assert_eq!(config["tts"], raw);
            cases.push((raw, actual));
        }
        assert_eq!(configured(&json!({})).unwrap(), cases[0].1);
        assert!(cases[1].1["active"].is_null());
        assert_eq!(cases[2].1["active"], "guest");
        assert_eq!(cases[2].1["personas"][0]["id"], "artist");
        assert_eq!(cases[2].1["personas"][1]["provider"], "microsoft");
        assert_eq!(
            cases[2].1["personas"][1]["providers"],
            json!(["microsoft", "tone"])
        );
        assert_eq!(cases[3].1["active"], "guest-2");
        println!(
            "tts-persona-example:{}",
            serde_json::to_string(&cases).unwrap()
        );
    }

    #[test]
    fn ambiguous_or_unsupported_snapshots_do_not_return_partial_entries() {
        for raw in [
            json!(null),
            json!({"prefsPath":"unread"}),
            json!({"personas":null}),
            json!({"personas":{"One":{}," one ":{}}}),
            json!({"personas":{"bad id":{}}}),
            json!({"personas":{"constructor":{}}}),
            json!({"personas":{"a":{"providers":{"edge":{},"Microsoft":{}}}}}),
            json!({"personas":{"a":{"providers":{"name":"PRIVATE_FIXTURE"}}}}),
            json!({"personas":{"a":{"unknown":"PRIVATE_FIXTURE"}}}),
            json!({"personas":{"a":{"fallbackPolicy":"choose"}}}),
            json!({"personas":{"a":{"label":"hidden\ncontrol"}}}),
            json!({"personas":{"a":{"description":"x".repeat(641)}}}),
            json!({"personas":{"a":{"provider":0}}}),
        ] {
            assert_eq!(project(&raw), None);
        }
        let mut map = Map::new();
        for j in 0..MAX_PERSONAS {
            map.insert(format!("item-{j}"), json!({}));
        }
        assert_eq!(
            project(&json!({"personas":map})).unwrap()["personas"]
                .as_array()
                .unwrap()
                .len(),
            MAX_PERSONAS
        );
        map.insert("excess".into(), json!({}));
        assert_eq!(project(&json!({"personas":map})), None);
    }
}
