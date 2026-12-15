//! Authenticated device-local tab layout. No widget, grant, document,
//! plugin, action, or renderer is installed or advertised by this module.
use super::*;
use local_chat::{check_agent, install};
use session_feedback::Principal;

const MAX_TABS: usize = 16;
const MAX_OPS: usize = 32;
const LAST_JS_INTEGER: u64 = (1 << 53) - 1;
const BAD: &str = "invalid local board parameters";
const UNAVAILABLE: &str = "local board unavailable";

pub(crate) fn handles(name: &str) -> bool {
    let name = name.trim();
    name.eq_ignore_ascii_case("board.get") || name.eq_ignore_ascii_case("board.update")
}

fn valid_id(id: &str) -> bool {
    (1..=40).contains(&id.len()) && id.bytes().all(|b| matches!(b,b'a'..=b'z'|b'0'..=b'9'|b'-'))
}

fn valid_title(title: &str) -> bool {
    title.len() <= 320
        && !title.trim().is_empty()
        && title.chars().count() <= 80
        && !title
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

#[derive(Deserialize, serde::Serialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
enum Dock {
    #[default]
    Right,
    Left,
    Bottom,
    Hidden,
}
#[derive(Deserialize, serde::Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Tab {
    tab_id: String,
    title: String,
    chat_dock: Dock,
}
#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Operation {
    TabCreate {
        tab_id: String,
        title: String,
        #[serde(default)]
        chat_dock: Dock,
    },
    TabUpdate {
        tab_id: String,
        title: Option<String>,
        chat_dock: Option<Dock>,
        position: Option<u64>,
    },
    TabDelete {
        tab_id: String,
    },
    TabsReorder {
        tab_ids: Vec<String>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Request {
    session_key: String,
    agent_id: Option<String>,
    ops: Option<Vec<Operation>>,
}
fn closed_record(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|items| items.values().all(|v| !v.is_null()))
}
fn request(method: &str, value: &Value) -> Option<(String, Vec<Operation>)> {
    if !closed_record(value) || !bounded_text_mutation(value) {
        return None;
    }
    match (method, value.get("ops")) {
        ("board.get", None) => {}
        ("board.update", Some(Value::Array(ops)))
            if ops.len() <= MAX_OPS
                && ops.iter().all(|op| {
                    closed_record(op)
                        && op
                            .get("tabIds")
                            .is_none_or(|ids| ids.as_array().is_some_and(|a| a.len() <= MAX_TABS))
                }) => {}
        _ => return None,
    }
    let parsed = Request::deserialize(value).ok()?;
    let key = check_agent(&parsed.session_key, parsed.agent_id.as_deref()).ok()?;
    Some((key, parsed.ops.unwrap_or_default()))
}

// The owner token hashes both the verified device and current session ID.
// Never serialize it into an RPC, and never expose a board across a reset.
#[derive(Deserialize, serde::Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct State {
    owner: String,
    revision: u64,
    tabs: Vec<Tab>,
}

fn index(tabs: &[Tab], id: &str) -> Result<usize, &'static str> {
    tabs.iter()
        .position(|t| t.tab_id == id)
        .ok_or("unknown board tab")
}
fn apply(tabs: &mut Vec<Tab>, op: Operation) -> Result<(), &'static str> {
    match op {
        Operation::TabCreate {
            tab_id,
            title,
            chat_dock,
        } => {
            if !valid_id(&tab_id) || !valid_title(&title) || tabs.len() >= MAX_TABS {
                return Err(BAD);
            }
            if tabs.iter().any(|t| t.tab_id == tab_id) {
                return Err("board tab already exists");
            }
            tabs.push(Tab {
                tab_id,
                title,
                chat_dock,
            });
        }
        Operation::TabUpdate {
            tab_id,
            title,
            chat_dock,
            position,
        } => {
            if title.is_none() && chat_dock.is_none() && position.is_none() {
                return Err(BAD);
            }
            let i = index(tabs, &tab_id)?;
            if let Some(title) = title {
                if !valid_title(&title) {
                    return Err(BAD);
                }
                tabs[i].title = title;
            }
            if let Some(value) = chat_dock {
                tabs[i].chat_dock = value;
            }
            if let Some(position) = position {
                if position > LAST_JS_INTEGER {
                    return Err(BAD);
                }
                let tab = tabs.remove(i);
                tabs.insert(position.min(tabs.len() as u64) as usize, tab);
            }
        }
        Operation::TabDelete { tab_id } => {
            let i = index(tabs, &tab_id)?;
            tabs.remove(i);
        }
        Operation::TabsReorder { tab_ids } => {
            if tab_ids.len() != tabs.len() {
                return Err(BAD);
            }
            // Each match must be found in the unmatched suffix.
            for (i, id) in tab_ids.iter().enumerate() {
                let j = index(&tabs[i..], id)?;
                tabs.swap(i, i + j);
            }
        }
    }
    Ok(())
}

impl State {
    fn for_actor(current: Option<&Self>, actor: String) -> Result<Self, &'static str> {
        if let Some(old) = current {
            if old.owner != actor
                || old.revision == 0
                || old.revision > LAST_JS_INTEGER
                || old.tabs.len() > MAX_TABS
                || old.tabs.iter().enumerate().any(|(i, tab)| {
                    !valid_id(&tab.tab_id)
                        || !valid_title(&tab.title)
                        || old.tabs[..i].iter().any(|t| t.tab_id == tab.tab_id)
                })
            {
                return Err(UNAVAILABLE);
            }
            return Ok(old.clone());
        }
        Ok(Self {
            owner: actor,
            revision: 0,
            tabs: Vec::new(),
        })
    }
    fn snapshot(&self, key: &str) -> Value {
        let tabs = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                json!({
                    "tabId":t.tab_id,"title":t.title,"position":i,"chatDock":t.chat_dock,
                })
            })
            .collect::<Vec<_>>();
        json!({"sessionKey":key,"revision":self.revision,"tabs":tabs,"widgets":[]})
    }
    fn updated(mut self, ops: Vec<Operation>) -> Result<Self, &'static str> {
        if !ops.is_empty() {
            if self.revision == LAST_JS_INTEGER {
                return Err(UNAVAILABLE);
            }
            for operation in ops {
                apply(&mut self.tabs, operation)?;
            }
            self.revision += 1;
        }
        Ok(self)
    }
}

impl RpcDispatcher {
    pub(crate) async fn board<G>(
        &self,
        req: &RpcRequestFrame,
        caller: Option<(&presence::Peer, &Principal)>,
        authority: impl FnOnce() -> Option<G>,
    ) -> RpcDispatchOutcome {
        let denied = || RpcDispatchOutcome::bad_request(UNAVAILABLE);
        let Some((peer, principal)) = caller else {
            return denied();
        };
        let method = normalize(&req.method);
        if !tool_usage::hex64(&principal.verified_key_id)
            || (method == "board.update" && !principal.writer && !principal.admin)
        {
            return denied();
        }
        let Some((key, ops)) = request(&method, &req.params) else {
            return RpcDispatchOutcome::bad_request(BAD);
        };
        if self.sync_session_runtime_from_config().await.is_err() {
            return RpcDispatchOutcome::internal_error("session store unavailable");
        }
        let runtime = self.sessions.runtime.lock().await;
        let mut rows = self.sessions.entries.lock().await;
        let Some(_current) = authority() else {
            return denied();
        };
        let Some(row) = rows
            .get(&key)
            .filter(|row| session_ops::available_local(row, &key))
        else {
            return denied();
        };
        let Ok(board) = State::for_actor(row.board.as_ref(), principal.actor(&row.session_id))
        else {
            return denied();
        };
        if ops.is_empty() {
            return RpcDispatchOutcome::Handled(board.snapshot(&key));
        }
        // The stored value is unchanged until every operation is valid and
        // the complete, bounded layout can be saved as a single row.
        let next = match board.updated(ops) {
            Ok(next) => next,
            Err(err) => return RpcDispatchOutcome::bad_request(err),
        };
        let reply = next.snapshot(&key);
        let mut changed = row.clone();
        changed.board = Some(next);
        if install(&runtime, &mut rows, changed).is_err() {
            return RpcDispatchOutcome::internal_error("cannot persist board layout");
        }
        peer.board_notice(json!({"sessionKey":key,"revision":reply["revision"]}));
        RpcDispatchOutcome::Handled(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::{chat_reads::tests::read, tests::patch_config};

    const KEY: &str = "agent:main:main";
    const GET: &str = "board.get";
    const SET: &str = "board.update";
    fn actor(digit: char) -> Principal {
        Principal {
            verified_key_id: digit.to_string().repeat(64),
            writer: true,
            admin: false,
        }
    }
    fn frame(method: &str, params: Value) -> RpcRequestFrame {
        RpcRequestFrame {
            id: "board".into(),
            method: method.into(),
            params,
        }
    }
    fn create(id: &str) -> Value {
        json!({"kind":"tab_create","tabId":id,"title":format!("Desk {id}")})
    }
    fn ops(list: Value) -> Value {
        json!({"sessionKey":"main","ops":list})
    }
    fn run(input: &Value, start: Option<&State>) -> Result<State, &'static str> {
        let (_, ops) = request(SET, input).ok_or(BAD)?;
        State::for_actor(start, "p".into())?.updated(ops)
    }
    #[test]
    fn local_tabs_follow_ordered_ops_and_reject_invalid_batches() {
        let mut rounds = Vec::new();
        let mut layout: Option<State> = None;
        for list in [
            json!([]),
            json!([create("first"),create("other"),{"kind":"tab_create","tabId":"third","title":"Café 👋","chatDock":"bottom"}]),
            json!([{"kind":"tab_update","tabId":"third","chatDock":"hidden","title":"π","position":0}]),
            json!([{"kind":"tab_update","tabId":"third","position":999}]),
            json!([{"kind":"tabs_reorder","tabIds":["other","third","first"]}]),
            json!([{"kind":"tab_delete","tabId":"first"},{"kind":"tab_update","tabId":"other","chatDock":"left"}]),
            json!([{"kind":"tab_update","tabId":"third"}]),
            json!([create("extra"), create("other")]),
            json!([{"kind":"tab_delete","tabId":"missing"}]),
            json!([{"kind":"tabs_reorder","tabIds":["other","other"]}]),
            json!([{"kind":"tabs_reorder","tabIds":["third"]}]),
            json!([{"kind":"tabs_reorder","tabIds":["third","unknown"]}]),
            json!([{"kind":"tab_delete","tabId":"other"},{"kind":"tab_delete","tabId":"third"}]),
            json!([{"kind":"tabs_reorder","tabIds":[]}]),
            json!([create("third"),{"kind":"tab_update","tabId":"third","position":0}]),
        ] {
            let result = run(&ops(list.clone()), layout.as_ref());
            let success = result.is_ok();
            if let Ok(value) = result {
                if value.revision > 0 {
                    layout = Some(value)
                }
            }
            let snapshot = State::for_actor(layout.as_ref(), "p".into())
                .unwrap()
                .snapshot(KEY);
            rounds.push(json!({"ops":list,"success":success,"snapshot":snapshot}));
        }
        assert_eq!(rounds[2]["snapshot"]["tabs"][0]["title"], "π");
        assert_eq!(rounds[3]["snapshot"]["tabs"][2]["tabId"], "third");
        assert_eq!(rounds[4]["snapshot"]["tabs"][1]["position"], 1);
        assert_eq!(rounds[5]["snapshot"]["tabs"][0]["chatDock"], "left");
        for row in &rounds[6..12] {
            assert_eq!(row["success"], false);
            assert_eq!(row["snapshot"], rounds[5]["snapshot"]);
        }
        assert_eq!(rounds[12]["snapshot"]["tabs"], json!([]));
        assert_eq!(rounds[14]["snapshot"]["revision"], 8);
        let accepted: Vec<_> = rounds
            .iter()
            .filter(|item| item["success"] == true)
            .map(|item| &item["snapshot"])
            .collect();
        assert_eq!(accepted.len(), 9);
        println!("board-tabs-contract:{}", json!(accepted));
        println!("LOCAL_BOARD_TABS={}", json!(rounds));
    }
    #[test]
    fn layout_is_closed_bounded_and_accepts_no_widget_or_authority_input() {
        for case in [
            json!(null),
            json!({}),
            json!([KEY, []]),
            json!({"sessionKey":KEY,"agentId":null,"ops":[]}),
            json!({"sessionKey":KEY,"agentId":"another","ops":[]}),
            json!({"sessionKey":"agent:main:cron:a","ops":[]}),
            json!({"sessionKey":KEY,"ops":[],"owner":"x"}),
            ops(json!([{"kind":"tab_create","tabId":"Upper","title":"Desk"}])),
            ops(json!([{"kind":"tab_create","tabId":"a","title":"\n"}])),
            ops(json!([{"kind":"tab_create","tabId":"a","title":"🥨".repeat(81)}])),
            ops(json!([{"kind":"tab_create","tabId":"a","title":"ok","chatDock":null}])),
            ops(json!([create("a"),{"kind":"tab_update","tabId":"a","position":-2}])),
            ops(json!([create("a"),{"kind":"tab_update","tabId":"a","position":null}])),
            ops(json!([create("a"),{"kind":"tab_update","tabId":"a","position":0,"unknown":true}])),
            ops(json!([{"kind":"widget_move","name":"x","tabId":"a","position":1}])),
            ops(json!([["tab_create", "a", "title"]])),
            ops(json!(vec![create("a"); MAX_OPS + 1])),
            ops(json!([create(&"x".repeat(41))])),
        ] {
            assert!(run(&case, None).is_err());
        }
        assert!(request(GET, &ops(json!([]))).is_none());
        let tabs = (0..MAX_TABS)
            .map(|i| create(&i.to_string()))
            .collect::<Vec<_>>();
        let mut state = run(&ops(json!(tabs)), None).unwrap();
        assert_eq!(state.tabs.len(), MAX_TABS);
        assert!(run(&ops(json!([create("overflow")])), Some(&state)).is_err());
        assert!(run(
            &ops(json!([{"kind":"tab_update","tabId":"1","title":"🥨".repeat(80)}])),
            Some(&state)
        )
        .is_ok());
        state.revision = LAST_JS_INTEGER;
        assert!(run(
            &ops(json!([{"kind":"tab_delete","tabId":"1"}])),
            Some(&state)
        )
        .is_err());
        state.tabs[1].tab_id = state.tabs[0].tab_id.clone();
        assert!(run(&ops(json!([])), Some(&state)).is_err());
    }

    async fn call(
        rpc: &RpcDispatcher,
        peer: &presence::Peer,
        p: &Principal,
        method: &str,
        params: Value,
    ) -> Result<Value, ()> {
        match rpc
            .board(&frame(method, params), Some((peer, p)), || Some(()))
            .await
        {
            RpcDispatchOutcome::Handled(value) => Ok(value),
            _ => Err(()),
        }
    }
    #[tokio::test]
    async fn a_valid_layout_survives_reopen_and_follows_the_bound_session_actor() {
        let dir = std::env::temp_dir().join(format!("local-tabs-{}", next_session_id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("sessions.json");
        let cfg = json!({"session":{"storePath":path}});
        let a = RpcDispatcher::new();
        patch_config(&a, cfg.clone()).await;
        read(&a, "sessions.create", json!({"key":"main"})).await;
        let registry = presence::Registry::default();
        let owner = registry.join("a".into(), "one").unwrap();
        let peer = registry.join("a".into(), "two").unwrap();
        let another = registry.join("b".into(), "three").unwrap();
        let mut updates = peer.watch_notices().unwrap();
        let mut other = another.watch_notices().unwrap();
        let editor = actor('a');
        let reader = Principal {
            writer: false,
            ..actor('a')
        };
        let admin = Principal {
            admin: true,
            ..actor('b')
        };
        let target = json!({"sessionKey":KEY,"agentId":"main"});
        let at_zero = call(&a, &owner, &reader, GET, target.clone())
            .await
            .unwrap();
        assert_eq!(
            at_zero,
            json!({"sessionKey":KEY,"revision":0,"tabs":[],"widgets":[]})
        );
        let input = ops(json!([create("topics"), create("reading")]));
        assert!(call(&a, &owner, &reader, SET, input.clone()).await.is_err());
        assert!(matches!(
            a.board(&frame(SET, input.clone()), None, || Some(())).await,
            RpcDispatchOutcome::Error { .. }
        ));
        assert!(matches!(
            a.board(
                &frame(SET, input.clone()),
                Some((&owner, &editor)),
                || None::<()>
            )
            .await,
            RpcDispatchOutcome::Error { .. }
        ));
        assert!(updates.try_recv().is_err());
        let first = call(&a, &owner, &editor, SET, input).await.unwrap();
        assert_eq!(first["revision"], 1);
        let event = updates.try_recv().unwrap();
        assert_eq!(event["event"], "board.changed");
        assert_eq!(event["payload"], json!({"sessionKey":KEY,"revision":1}));
        assert_eq!(
            call(&a, &peer, &reader, GET, target.clone()).await.unwrap(),
            first
        );
        assert_eq!(
            call(&a, &owner, &editor, SET, ops(json!([])))
                .await
                .unwrap(),
            first
        );
        assert!(call(&a, &another, &admin, GET, target.clone())
            .await
            .is_err());
        assert!(
            call(&a, &another, &admin, SET, ops(json!([create("extra")])))
                .await
                .is_err()
        );
        assert!(call(
            &a,
            &owner,
            &editor,
            SET,
            ops(json!([create("draft"), create("topics")]))
        )
        .await
        .is_err());
        assert!(updates.try_recv().is_err() && other.try_recv().is_err());
        assert_eq!(
            call(&a, &owner, &editor, GET, target.clone())
                .await
                .unwrap(),
            first
        );
        let disk = std::fs::read_to_string(&path).unwrap();
        assert!(!disk.contains(&editor.verified_key_id));
        assert!(!first.to_string().contains("local:"));
        drop(a);
        let reopened = RpcDispatcher::new();
        patch_config(&reopened, cfg).await;
        assert_eq!(
            call(&reopened, &owner, &editor, GET, target.clone())
                .await
                .unwrap(),
            first
        );
        // A display title is not a chat message or context.
        let rows = reopened.sessions.entries.lock().await;
        let view = json!(rows[KEY].to_view(true, true)).to_string();
        assert!(!view.contains("Desk topics"));
        let actor_hash = &rows[KEY].board.as_ref().unwrap().owner;
        assert!(!first.to_string().contains(actor_hash.as_str()));
        assert!(!view.contains(actor_hash.as_str()));
        drop(rows);
        reopened.sessions.reset(KEY, "reset".into()).await;
        assert_eq!(
            call(&reopened, &another, &admin, GET, target)
                .await
                .unwrap(),
            at_zero
        );
        drop(reopened);
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
    #[tokio::test]
    async fn unaddressable_rows_do_not_get_an_empty_board_or_take_ownership() {
        let rpc = RpcDispatcher::new();
        let peers = presence::Registry::default();
        let owner = peers.join("desk".into(), "one").unwrap();
        let editor = actor('c');
        let input = ops(json!([create("x")]));
        assert!(call(&rpc, &owner, &editor, SET, input.clone())
            .await
            .is_err());
        assert!(!rpc.sessions.entries.lock().await.contains_key(KEY));
        read(&rpc, "sessions.create", json!({"key":"main"})).await;
        let generation = std::mem::take(
            &mut rpc
                .sessions
                .entries
                .lock()
                .await
                .get_mut(KEY)
                .unwrap()
                .session_id,
        );
        assert!(
            call(&rpc, &owner, &editor, GET, json!({"sessionKey":"main"}))
                .await
                .is_err()
        );
        assert!(call(&rpc, &owner, &editor, SET, input.clone())
            .await
            .is_err());
        rpc.sessions
            .entries
            .lock()
            .await
            .get_mut(KEY)
            .unwrap()
            .session_id = generation;
        rpc.sessions
            .entries
            .lock()
            .await
            .get_mut(KEY)
            .unwrap()
            .spawned_by = Some("other".into());
        assert!(
            call(&rpc, &owner, &editor, GET, json!({"sessionKey":"main"}))
                .await
                .is_err()
        );
        assert!(call(&rpc, &owner, &editor, SET, input).await.is_err());
        assert!(rpc.sessions.entries.lock().await[KEY].board.is_none());
    }
}
