//! Local sidebar group catalog. The catalog and its member categories
//! live in the same private snapshot as session rows. Workspace presets
//! are inert metadata, never file access or a worktree creation request.
use super::*;
use std::collections::BTreeMap;

const LIMIT: usize = 512;
type ResultOf<T> = Result<T, RpcDispatchOutcome>;

#[derive(Debug, Clone, Default, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub(super) struct Catalog {
    names: Vec<String>,
    order: Vec<String>,
    presets: BTreeMap<String, Preset>,
}

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Preset {
    cwd: Option<String>,
    worktree: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Name {
    name: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    name: String,
    to: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Put {
    names: Vec<String>,
    section_order: Option<Vec<String>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    name: String,
    cwd: Value,
    worktree: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Edit {
    key: String,
    agent_id: Option<String>,
    category: Value,
}

enum Op {
    List,
    Defaults,
    Register(String),
    Rename(String, String),
    Remove(String),
    Reorder(Vec<String>, Option<Vec<String>>),
    Set(String, Preset),
}

fn invalid(reason: &str) -> RpcDispatchOutcome {
    RpcDispatchOutcome::bad_request(reason.to_owned())
}

pub(super) fn name(text: &str) -> ResultOf<String> {
    let cleaned = text.trim();
    if cleaned.is_empty() || text.chars().any(char::is_control) || text.encode_utf16().count() > 512
    {
        return Err(invalid("invalid session group name"));
    }
    Ok(cleaned.to_owned())
}

fn order(values: Vec<String>, names: &[String]) -> Vec<String> {
    let mut result = vec![];
    for value in values {
        let key = value.trim();
        let resolved = if matches!(key, "groups" | "ungrouped" | "work") {
            key.to_owned()
        } else if let Some(category) = key
            .strip_prefix("category:")
            .map(str::trim)
            .filter(|id| names.iter().any(|n| n == id))
        {
            format!("category:{category}")
        } else if let Some(catalog) = key
            .strip_prefix("catalog:")
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            format!("catalog:{catalog}")
        } else {
            continue;
        };
        if !result.contains(&resolved) {
            result.push(resolved);
        }
    }
    result
}

fn decode(req: &RpcRequestFrame, admin: bool) -> ResultOf<Op> {
    let empty = req.params == json!({});
    match normalize(&req.method).as_str() {
        "sessions.groups.list" if empty => Ok(Op::List),
        "sessions.groups.defaults" if empty && admin => Ok(Op::Defaults),
        "sessions.groups.create" => Ok(Op::Register(name(&session_ops::parse::<Name>(req)?.name)?)),
        "sessions.groups.delete" => Ok(Op::Remove(name(&session_ops::parse::<Name>(req)?.name)?)),
        "sessions.groups.rename" => {
            let p: Rename = session_ops::parse(req)?;
            Ok(Op::Rename(name(&p.name)?, name(&p.to)?))
        }
        "sessions.groups.put" => {
            let p: Put = session_ops::parse(req)?;
            if p.names.len() > LIMIT
                || p.section_order.as_ref().is_some_and(|items| {
                    items.len() > LIMIT || items.iter().any(|s| name(s).is_err())
                })
            {
                return Err(invalid("invalid group or section order"));
            }
            let mut names = vec![];
            for value in p.names {
                let v = name(&value)?;
                if !names.contains(&v) {
                    names.push(v);
                }
            }
            Ok(Op::Reorder(names, p.section_order))
        }
        "sessions.groups.update" if admin => {
            let p: Update =
                decode_params(&req.params).map_err(|_| invalid("invalid group settings"))?;
            let cwd = match p.cwd {
                Value::Null => None,
                Value::String(x)
                    if x.len() <= 4096
                        && !x.chars().any(char::is_control)
                        && Path::new(&x).is_absolute() =>
                {
                    Some(x)
                }
                _ => return Err(invalid("expected an absolute working directory or null")),
            };
            Ok(Op::Set(
                name(&p.name)?,
                Preset {
                    cwd,
                    worktree: p.worktree,
                },
            ))
        }
        _ => Err(invalid(
            "invalid session group request or insufficient scope",
        )),
    }
}

impl Catalog {
    pub(super) fn is_empty(&self) -> bool {
        self.names.is_empty() && self.order.is_empty() && self.presets.is_empty()
    }

    pub(super) fn register(&mut self, label: String) -> ResultOf<()> {
        if !self.names.contains(&label) {
            if self.names.len() >= LIMIT {
                return Err(invalid("group limit reached"));
            }
            self.names.push(label);
        }
        Ok(())
    }

    pub(super) fn validate(&self, rows: &[SessionEntry]) -> Result<(), SessionRegistryError> {
        let valid = self.names.len() <= LIMIT
            && self.order.len() <= LIMIT
            && self.names.iter().collect::<HashSet<_>>().len() == self.names.len()
            && self
                .names
                .iter()
                .chain(self.order.iter())
                .all(|s| name(s).is_ok_and(|v| v == *s))
            && self.presets.keys().all(|n| self.names.contains(n))
            && self.presets.values().all(|p| {
                p.cwd.as_ref().is_none_or(|x| {
                    x.len() <= 4096
                        && !x.chars().any(char::is_control)
                        && Path::new(x).is_absolute()
                })
            })
            && rows
                .iter()
                .filter_map(|e| e.category.as_ref())
                .all(|n| self.names.contains(n));
        if !valid {
            return Err(SessionRegistryError::Invalid(
                "invalid session group snapshot".into(),
            ));
        }
        Ok(())
    }

    fn view(&self) -> Value {
        let groups = self
            .names
            .iter()
            .enumerate()
            .map(|(i, n)| json!({"position":i,"name":n}))
            .collect::<Vec<_>>();
        json!({"groups":groups,"sectionOrder":self.order})
    }

    fn defaults(&self) -> Value {
        let records = self
            .names
            .iter()
            .filter_map(|n| {
                self.presets.get(n).map(|p| {
                    let mut value = json!({"name":n,"worktree":p.worktree});
                    if let Some(cwd) = &p.cwd {
                        value["cwd"] = json!(cwd);
                    }
                    value
                })
            })
            .collect::<Vec<_>>();
        json!({"defaults":records})
    }

    fn apply(
        &mut self,
        operation: Op,
        rows: &mut HashMap<String, SessionEntry>,
        admin: bool,
    ) -> ResultOf<Value> {
        let mut updated = None;
        match operation {
            Op::Register(n) => self.register(n)?,
            Op::Set(n, p) => {
                if !self.names.contains(&n) {
                    return Err(invalid("unknown group"));
                }
                if p.cwd.is_none() && !p.worktree {
                    self.presets.remove(&n);
                } else {
                    self.presets.insert(n, p);
                }
                let mut answer = self.defaults();
                answer["ok"] = json!(true);
                return Ok(answer);
            }
            Op::Reorder(names, sections) => {
                if rows
                    .values()
                    .filter_map(|e| e.category.as_ref())
                    .any(|n| !names.contains(n))
                {
                    return Err(invalid("cannot drop a nonempty group"));
                }
                if !admin && self.presets.keys().any(|n| !names.contains(n)) {
                    return Err(invalid("admin required to remove a group with defaults"));
                }
                self.presets.retain(|n, _| names.contains(n));
                self.names = names;
                self.order = order(
                    sections.unwrap_or_else(|| std::mem::take(&mut self.order)),
                    &self.names,
                );
            }
            Op::Remove(_) | Op::Rename(_, _) => {
                let (from, to) = match operation {
                    Op::Remove(n) => (n, None),
                    Op::Rename(n, new) => (n, Some(new)),
                    _ => unreachable!(),
                };
                let index = self
                    .names
                    .iter()
                    .position(|n| n == &from)
                    .ok_or_else(|| invalid("unknown group"))?;
                if !admin && self.presets.contains_key(&from) {
                    return Err(invalid("admin required to change a group with defaults"));
                }
                if let Some(dest) = &to {
                    if *dest != from && self.names.contains(dest) {
                        return Err(invalid("target group already exists"));
                    }
                    self.names[index] = dest.clone();
                    if let Some(preset) = self.presets.remove(&from) {
                        self.presets.insert(dest.clone(), preset);
                    }
                    for section in &mut self.order {
                        if section.strip_prefix("category:") == Some(from.as_str()) {
                            *section = format!("category:{dest}");
                            if section.encode_utf16().count() > 512 {
                                return Err(invalid("renamed sidebar ID too long"));
                            }
                        }
                    }
                } else {
                    self.names.remove(index);
                    self.presets.remove(&from);
                    self.order
                        .retain(|id| id.strip_prefix("category:") != Some(from.as_str()));
                }
                let mut changed = 0;
                for row in rows
                    .values_mut()
                    .filter(|e| e.category.as_ref() == Some(&from))
                {
                    if row.category != to {
                        row.category.clone_from(&to);
                        changed += 1;
                    }
                }
                updated = Some(changed);
            }
            Op::List | Op::Defaults => unreachable!(),
        }
        let mut answer = self.view();
        answer["ok"] = json!(true);
        if let Some(n) = updated {
            answer["updatedSessions"] = json!(n);
        }
        Ok(answer)
    }
}

impl RpcDispatcher {
    pub(crate) async fn handle_session_groups(
        &self,
        req: &RpcRequestFrame,
        admin: bool,
    ) -> RpcDispatchOutcome {
        match self.session_groups(req, admin).await {
            Ok(answer) => RpcDispatchOutcome::Handled(answer),
            Err(error) => error,
        }
    }

    async fn session_groups(&self, req: &RpcRequestFrame, admin: bool) -> ResultOf<Value> {
        let op = decode(req, admin)?;
        self.sync_session_runtime_from_config()
            .await
            .map_err(|_| RpcDispatchOutcome::internal_error("session store unavailable"))?;
        let mut state = self.sessions.runtime.lock().await;
        match op {
            Op::List => return Ok(state.groups.view()),
            Op::Defaults => return Ok(state.groups.defaults()),
            _ => {}
        }
        let mut rows = self.sessions.entries.lock().await;
        let mut next = rows.clone();
        let mut groups = state.groups.clone();
        let answer = groups.apply(op, &mut next, admin)?;
        save(&state.store_path, &next, &groups)?;
        state.groups = groups;
        *rows = next;
        Ok(answer)
    }

    pub(super) async fn edit_session_category(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        let Ok(p) = decode_params::<Edit>(&req.params) else {
            return invalid("category must be edited separately");
        };
        let Ok(key) = local_chat::check_agent(&p.key, p.agent_id.as_deref()) else {
            return invalid("local session required");
        };
        let label = match p.category {
            Value::Null => None,
            Value::String(s) => match name(&s) {
                Ok(n) => Some(n),
                Err(err) => return err,
            },
            _ => return invalid("invalid category"),
        };
        let mut state = self.sessions.runtime.lock().await;
        let mut rows = self.sessions.entries.lock().await;
        let Some(mut row) = rows.get(&key).cloned() else {
            return invalid("unknown session");
        };
        let mut groups = state.groups.clone();
        if let Some(n) = &label {
            if let Err(err) = groups.register(n.clone()) {
                return err;
            }
        }
        row.category = label;
        let result = json!({"ok":true,"key":key,"path":SESSION_STORE_PATH,"entry":session_ops::project(&row,false,false)});
        let mut next = rows.clone();
        next.insert(key, row);
        if let Err(err) = save(&state.store_path, &next, &groups) {
            return err;
        }
        state.groups = groups;
        *rows = next;
        RpcDispatchOutcome::Handled(result)
    }
}

fn save(path: &str, rows: &HashMap<String, SessionEntry>, groups: &Catalog) -> ResultOf<()> {
    if !session_store_path_is_memory(path) {
        persist_session_store_disk_state(path, &rows.values().cloned().collect::<Vec<_>>(), groups)
            .map_err(|_| RpcDispatchOutcome::internal_error("could not save group catalog"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::chat_reads::tests::{read, request, send};
    use super::super::tests::patch_config;
    use super::*;

    const LIST: &str = "sessions.groups.list";
    const DEFAULTS: &str = "sessions.groups.defaults";
    const CREATE: &str = "sessions.groups.create";
    const PUT: &str = "sessions.groups.put";
    const RENAME: &str = "sessions.groups.rename";
    const UPDATE: &str = "sessions.groups.update";
    const DELETE: &str = "sessions.groups.delete";

    async fn invalid_call(rpc: &RpcDispatcher, name: &str, args: Value) {
        assert!(
            matches!(
                request(rpc, name, args).await,
                RpcDispatchOutcome::Error { code: 400, .. }
            ),
            "{name}"
        );
    }

    #[tokio::test]
    async fn reorder_rename_delete_and_safe_row_filter_follow_one_catalog() {
        let rpc = RpcDispatcher::new();
        let registered = read(&rpc, CREATE, json!({"name":" Alt "})).await;
        assert_eq!(registered, read(&rpc, CREATE, json!({"name":"Alt"})).await);
        let session = read(
            &rpc,
            "sessions.create",
            json!({"category":"Work","displayName":"Alpha"}),
        )
        .await;
        let key = session["key"].as_str().unwrap();
        assert_eq!(session["entry"]["category"], "Work");
        let placed = read(
            &rpc,
            PUT,
            json!({"names":["Work","Alt","Alt"],"sectionOrder":[
                "groups","category:Work","unknown","catalog: x","category:missing","groups","work"
            ]}),
        )
        .await;
        assert_eq!(
            placed["sectionOrder"],
            json!(["groups", "category:Work", "catalog:x", "work"])
        );
        invalid_call(&rpc, PUT, json!({"names":["Alt"]})).await;
        invalid_call(&rpc, RENAME, json!({"name":"Work","to":"Alt"})).await;
        let renamed = read(&rpc, RENAME, json!({"name":"Work","to":"Main"})).await;
        assert_eq!(renamed["updatedSessions"], 1);
        assert_eq!(renamed["sectionOrder"][1], "category:Main");
        let list = read(&rpc, LIST, json!({})).await;
        assert_eq!(
            list["groups"],
            json!([{"name":"Main","position":0},{"name":"Alt","position":1}])
        );
        let page = read(
            &rpc,
            "sessions.list",
            json!({"group":"Main","rowMode":"sidebar"}),
        )
        .await;
        assert_eq!(page["sessions"][0]["key"], key);
        let removed = read(&rpc, DELETE, json!({"name":"Main"})).await;
        assert_eq!(removed["updatedSessions"], 1);
        let row = read(&rpc, "sessions.describe", json!({"key":key})).await;
        assert!(row["session"]["category"].is_null());
        assert_eq!(row["session"]["displayName"], "Alpha");
        let edited = read(&rpc, "sessions.patch", json!({"key":key,"category":"Alt"})).await;
        assert_eq!(edited["entry"]["category"], "Alt");
        invalid_call(
            &rpc,
            "sessions.patch",
            json!({"key":key,"category":"X","label":"ignored"}),
        )
        .await;
        read(&rpc, "sessions.patch", json!({"key":key,"category":null})).await;
        assert_eq!(
            read(&rpc, "sessions.list", json!({"group":""})).await["totalCount"],
            1
        );
        println!(
            "group-fixture:{}",
            json!([
                registered,
                session,
                placed,
                renamed,
                list,
                page["sessions"][0],
                removed
            ])
        );
    }

    #[tokio::test]
    async fn admin_settings_are_not_paths_for_chat_or_write_scope() {
        let rpc = RpcDispatcher::new();
        read(&rpc, CREATE, json!({"name":"One"})).await;
        let cwd = std::env::temp_dir().join("openclaw-not-a-real-working-directory");
        let settings = json!({"name":"One","cwd":cwd,"worktree":true});
        let update = read(&rpc, UPDATE, settings.clone()).await;
        let defaults = read(&rpc, DEFAULTS, json!({})).await;
        assert_eq!(update["defaults"][0], settings);
        assert_eq!(defaults["defaults"], update["defaults"]);
        assert!(!read(&rpc, LIST, json!({}))
            .await
            .to_string()
            .contains("working-directory"));
        for (method, params) in [
            (DEFAULTS, json!({})),
            (UPDATE, settings),
            (RENAME, json!({"name":"One","to":"Two"})),
            (DELETE, json!({"name":"One"})),
            (PUT, json!({"names":[]})),
        ] {
            let req = RpcRequestFrame {
                id: "regular".into(),
                method: method.into(),
                params,
            };
            assert!(matches!(
                rpc.handle_session_groups(&req, false).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
        invalid_call(
            &rpc,
            UPDATE,
            json!({"name":"One","cwd":"relative","worktree":false}),
        )
        .await;
        invalid_call(&rpc, UPDATE, json!({"name":"One","worktree":false})).await;
        let clean = read(
            &rpc,
            UPDATE,
            json!({"name":"One","cwd":null,"worktree":false}),
        )
        .await;
        let empty = read(&rpc, DEFAULTS, json!({})).await;
        assert_eq!(clean["defaults"], json!([]));
        // Never emit the temporary path as part of the schema fixtures.
        println!("group-settings-fixture:{}", json!([clean, empty]));
    }

    #[tokio::test]
    async fn disk_reopen_survives_history_appends_and_invalid_reload() {
        let dir = std::env::temp_dir().join(format!("groups-{}", next_session_id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("store.json");
        let config = json!({"session":{"storePath":path}});
        let first = RpcDispatcher::new();
        patch_config(&first, config.clone()).await;
        read(
            &first,
            "sessions.create",
            json!({"key":"main","category":"Ideas"}),
        )
        .await;
        read(&first, CREATE, json!({"name":"Empty"})).await;
        send(&first, "agent:main:main", "id", "hello", "chat").await;
        let expected = read(&first, LIST, json!({})).await;
        let second = RpcDispatcher::new();
        patch_config(&second, config).await;
        assert_eq!(read(&second, LIST, json!({})).await, expected);
        assert_eq!(
            read(&second, "sessions.list", json!({"group":"Ideas"})).await["count"],
            1
        );
        let bad = dir.join("bad.json");
        let source = r#"{"version":123,"entries":[]}"#;
        std::fs::write(&bad, source).unwrap();
        let result = second
            .sessions
            .apply_runtime_config(SessionRuntimeConfig {
                store_path: Some(bad.to_string_lossy().into_owned()),
            })
            .await;
        assert!(result.is_err());
        assert_eq!(std::fs::read_to_string(&bad).unwrap(), source);
        assert_eq!(read(&second, LIST, json!({})).await, expected);
        for file in [path, bad] {
            std::fs::remove_file(file).unwrap();
        }
        std::fs::remove_dir(dir).unwrap();
    }

    #[tokio::test]
    async fn invalid_requests_and_duplicate_creation_do_not_mutate_catalog() {
        let rpc = RpcDispatcher::new();
        for (method, args) in [
            (CREATE, json!({"name":" "})),
            (CREATE, json!({"name":"a\nb"})),
            (DELETE, json!({"name":"unknown"})),
            (RENAME, json!({"name":"unknown","to":"new"})),
            (LIST, json!({"extra":true})),
            (PUT, json!({"names":["valid"," "]})),
            (PUT, json!({"names":["abc"],"sectionOrder":[null]})),
        ] {
            invalid_call(&rpc, method, args).await;
        }
        let (one, two) = tokio::join!(
            read(&rpc, CREATE, json!({"name":"one"})),
            read(&rpc, CREATE, json!({"name":"one"}))
        );
        assert_eq!(one, two);
        assert_eq!(
            read(&rpc, LIST, json!({})).await["groups"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
}
