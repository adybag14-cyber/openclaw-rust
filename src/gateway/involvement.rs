//! Signed profile preference for the Involving Me view. The list stays
//! complete: the caller chooses whether to apply its personal filter.
//! This is not membership, access control, an agent action or a pin.
use super::*;
use sha2::{Digest, Sha256};

const MAX_HIDDEN: usize = 64;
const MISSING: &str = "Session is unavailable or changed. Refresh the session list.";
const DENIED: &str = "Personal session visibility requires a signed-in profile.";

pub(crate) fn handles(method: &str) -> bool {
    method
        .trim()
        .eq_ignore_ascii_case("sessions.setInvolvement")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Set {
    key: String,
    agent_id: Option<String>,
    expected_session_id: String,
    hidden: bool,
}

pub(crate) struct Viewer([u8; 32]);

impl Viewer {
    // Only an attached signed local profile can obtain a Viewer; callers
    // cannot select the recipient or supply an identity on the wire.
    pub(crate) fn new(peer: &presence::Peer) -> Self {
        Self(
            Sha256::digest(format!("local.involvement.profile:v1:{}", peer.profile()).as_bytes())
                .into(),
        )
    }

    pub(super) fn key(&self, session_id: &str) -> String {
        let mut h = Sha256::new();
        h.update(b"local.involvement.row:v1:");
        h.update(self.0);
        h.update(session_id.as_bytes());
        format!("{:x}", h.finalize())
    }
}

pub(super) fn present(row: &SessionEntry, viewer: Option<&Viewer>, output: &mut Value) {
    // Do not label an unscoped, archived, external or imported row as
    // participating. No private data appears in legacy or general exports.
    if let Some(v) = viewer.filter(|_| session_ops::available_local(row, &row.key)) {
        output["hiddenFromInvolvingMe"] = json!(row.involvement.contains(&v.key(&row.session_id)));
    }
}

impl RpcDispatcher {
    pub(crate) async fn set_involvement<G>(
        &self,
        req: &RpcRequestFrame,
        viewer: Option<&Viewer>,
        live: impl FnOnce() -> Option<G>,
    ) -> RpcDispatchOutcome {
        let denied = || RpcDispatchOutcome::bad_request(DENIED);
        let missing = || RpcDispatchOutcome::bad_request(MISSING);
        let invalid =
            || RpcDispatchOutcome::bad_request("invalid sessions.setInvolvement parameters");
        let Some(viewer) = viewer.filter(|_| handles(&req.method)) else {
            return denied();
        };
        let Ok(input) = session_ops::parse::<Set>(req) else {
            return invalid();
        };
        if input.expected_session_id.trim().is_empty()
            || input.expected_session_id.len() > 512
            || input.expected_session_id.chars().any(char::is_control)
            || input.agent_id.as_ref().is_some_and(|s| s.trim().is_empty())
        {
            return invalid();
        }
        let Ok(key) = local_chat::check_agent(&input.key, input.agent_id.as_deref()) else {
            return missing();
        };
        if self.sync_session_runtime_from_config().await.is_err() {
            return RpcDispatchOutcome::internal_error("session store unavailable");
        }
        let runtime = self.sessions.runtime.lock().await;
        let mut entries = self.sessions.entries.lock().await;
        let Some(_current) = live() else {
            return denied();
        };
        let Some(row) = entries.get(&key).filter(|e| {
            e.session_id == input.expected_session_id && session_ops::available_local(e, &key)
        }) else {
            return missing();
        };
        let actor = viewer.key(&row.session_id);
        if row.involvement.contains(&actor) != input.hidden {
            if input.hidden && row.involvement.len() >= MAX_HIDDEN {
                return RpcDispatchOutcome::bad_request("local involvement capacity reached");
            }
            // Never refresh session age, change pin order, or create a row
            // for a preference. Only publish after durable installation.
            let mut changed = row.clone();
            if input.hidden {
                changed.involvement.insert(actor.clone());
            } else {
                changed.involvement.remove(&actor);
            }
            if local_chat::install(&runtime, &mut entries, changed).is_err() {
                return RpcDispatchOutcome::internal_error(
                    "cannot persist personal session preference",
                );
            }
            self.sessions
                .events
                .involvement_changed(key.clone(), input.expected_session_id, actor);
        }
        RpcDispatchOutcome::Handled(
            json!({"ok":true,"key":key,"hiddenFromInvolvingMe":input.hidden}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::{chat_reads::tests::read, tests::patch_config};
    const LOCAL: &str = "agent:main:main";
    const METHOD: &str = "sessions.setInvolvement";

    fn frame(method: &str, params: Value) -> RpcRequestFrame {
        RpcRequestFrame {
            id: "personal".into(),
            method: method.into(),
            params,
        }
    }
    fn input(hidden: bool, id: &str) -> Value {
        json!({"key":"main","agentId":"main","hidden":hidden,"expectedSessionId":id})
    }
    fn profile(id: &str) -> Viewer {
        let registry = presence::Registry::default();
        Viewer::new(&registry.join(id.into(), "socket").unwrap())
    }
    async fn set(
        rpc: &RpcDispatcher,
        v: Option<&Viewer>,
        params: Value,
        current: bool,
    ) -> Option<Value> {
        match rpc
            .set_involvement(&frame(METHOD, params), v, || current.then_some(()))
            .await
        {
            RpcDispatchOutcome::Handled(value) => Some(value),
            _ => None,
        }
    }
    async fn list(rpc: &RpcDispatcher, v: Option<&Viewer>) -> Value {
        let q = frame("sessions.list", json!({"rowMode":"sidebar"}));
        let RpcDispatchOutcome::Handled(result) = rpc
            .list_for_viewer(&q, &session_pins::View::Legacy, v)
            .await
        else {
            panic!()
        };
        result
    }
    async fn id(rpc: &RpcDispatcher) -> String {
        rpc.sessions.entries.lock().await[LOCAL].session_id.clone()
    }
    #[tokio::test]
    async fn list_visibility_is_personal_incarnation_bound_and_idempotent() {
        let rpc = RpcDispatcher::new();
        read(&rpc, "sessions.create", json!({"key":"main"})).await;
        let profiles = [profile("viewer-a"), profile("viewer-b")];
        let sid = id(&rpc).await;
        let before = list(&rpc, None).await;
        assert!(before["rowsRevision"].is_string());
        let mut records = vec![];
        let a = Some(0usize);
        let b = Some(1usize);
        for (actor, hidden, fresh, live) in [
            (None, true, true, true),
            (a, true, false, true),
            (a, true, true, false),
            (a, true, true, true),
            (a, true, true, true),
            (b, false, true, true),
            (b, true, true, true),
            (a, false, true, false),
            (a, false, true, true),
            (b, false, false, true),
            (b, false, true, true),
        ] {
            let viewer = actor.map(|n| &profiles[n]);
            let params = input(hidden, if fresh { &sid } else { "stale" });
            let result = set(&rpc, viewer, params, live).await;
            assert_eq!(result.is_some(), actor.is_some() && fresh && live);
            let mut flags = vec![];
            for p in &profiles {
                let result = list(&rpc, Some(p)).await;
                assert_eq!(result["sessions"].as_array().unwrap().len(), 1);
                let row = &result["sessions"][0];
                assert_eq!(row["key"], LOCAL);
                flags.push(row["hiddenFromInvolvingMe"].as_bool().unwrap());
                let q = frame("sessions.describe", json!({"key":"main"}));
                let RpcDispatchOutcome::Handled(detail) =
                    rpc.describe_for_viewer(&q, None, Some(p)).await
                else {
                    panic!()
                };
                assert_eq!(
                    detail["session"]["hiddenFromInvolvingMe"],
                    row["hiddenFromInvolvingMe"]
                );
                assert!(!row.to_string().contains(&p.key(&sid)));
            }
            let general = list(&rpc, None).await;
            assert_eq!(general["sessions"], before["sessions"]);
            assert_eq!(general["rowsRevision"], before["rowsRevision"]);
            assert!(general["sessions"][0]
                .get("hiddenFromInvolvingMe")
                .is_none());
            records.push(json!({"actor":actor,"hidden":hidden,"fresh":fresh,"live":live,"result":result,"flags":flags}));
        }
        assert!(rpc.sessions.entries.lock().await[LOCAL]
            .involvement
            .is_empty());
        println!("LOCAL_INVOLVEMENT={}", json!(records));
    }

    #[tokio::test]
    async fn invalid_foreign_or_inactive_mutations_are_rejected_before_any_write() {
        let rpc = RpcDispatcher::new();
        let v = profile("caller");
        assert!(set(&rpc, Some(&v), input(true, "old"), true)
            .await
            .is_none());
        assert!(!rpc.sessions.entries.lock().await.contains_key(LOCAL));
        read(&rpc, "sessions.create", json!({"key":"main"})).await;
        let sid = id(&rpc).await;
        for patch in [
            json!({"profileId":"friend"}),
            json!({"key":"agent:main:cron:backup"}),
            json!({"agentId":"bob"}),
            json!({"agentId":null}),
            json!({"agentId":""}),
            json!({"hidden":"true"}),
            json!({"hidden":1}),
            json!({"hidden":null}),
            json!({"expectedSessionId":" "}),
            json!({"expectedSessionId":null}),
            json!({"incognito":true}),
        ] {
            let mut data = input(true, &sid);
            data.as_object_mut()
                .unwrap()
                .extend(patch.as_object().unwrap().clone());
            assert!(set(&rpc, Some(&v), data, true).await.is_none());
        }
        for key in ["hidden", "expectedSessionId", "key"] {
            let mut data = input(true, &sid);
            data.as_object_mut().unwrap().remove(key);
            assert!(set(&rpc, Some(&v), data, true).await.is_none());
        }
        let mut rows = rpc.sessions.entries.lock().await;
        assert!(rows[LOCAL].involvement.is_empty());
        rows.get_mut(LOCAL).unwrap().spawned_by = Some("parent".to_owned());
        drop(rows);
        assert!(set(&rpc, Some(&v), input(true, &sid), true).await.is_none());
        assert!(list(&rpc, Some(&v)).await["sessions"][0]
            .get("hiddenFromInvolvingMe")
            .is_none());
        assert!(rpc.sessions.entries.lock().await[LOCAL]
            .involvement
            .is_empty());
    }
    #[tokio::test]
    async fn only_affected_subscribers_are_told_to_refresh_once() {
        let rpc = RpcDispatcher::new();
        chat_reads::tests::send(&rpc, LOCAL, "message", "lunar orbit", "chat.send").await;
        let mut own = session_streams::Streams::default();
        let mut other = session_streams::Streams::for_device(Some(session_feedback::Principal {
            verified_key_id: "c".repeat(64),
            writer: true,
            admin: true,
        }));
        own.viewer = Some(profile("one"));
        other.viewer = Some(profile("two"));
        let session_id = id(&rpc).await;
        let changed = list(&rpc, own.viewer.as_ref()).await;
        let original = list(&rpc, other.viewer.as_ref()).await;
        let params = input(true, &session_id);
        let watch = frame("sessions.subscribe", json!({"rowMode":"sidebar"}));
        for stream in [&mut own, &mut other] {
            let RpcDispatchOutcome::Handled(result) =
                rpc.handle_subscription(&watch, Some(stream)).await
            else {
                panic!()
            };
            assert_eq!(
                result["list"]["sessions"][0]["hiddenFromInvolvingMe"],
                false
            );
        }
        for _ in 0..2 {
            assert!(set(&rpc, own.viewer.as_ref(), params.clone(), true)
                .await
                .is_some());
        }
        // A deterministic fence proves both idempotence and isolation, without sleeps.
        rpc.sessions.events.changed("fence", Some(LOCAL));
        let events = own.next().await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"], "sessions.changed");
        assert_eq!(events[0]["payload"]["reason"], "involvement");
        assert_eq!(events[0]["payload"]["sessionKey"], LOCAL);
        assert_eq!(events[0]["payload"].as_object().unwrap().len(), 3);
        let mut rows = Vec::new();
        for (stream, prior, hidden) in [(&mut own, changed, true), (&mut other, original, false)] {
            assert_eq!(
                stream.next().await.unwrap()[0]["payload"]["reason"],
                "fence"
            );
            let v = stream.viewer.as_ref();
            let page = list(&rpc, v).await;
            assert_eq!(page["rowsRevision"] != prior["rowsRevision"], hidden);
            rows.push(page["sessions"][0].clone());
            let query = frame("sessions.search", json!({"query":"orbit","scope":{}}));
            let RpcDispatchOutcome::Handled(result) = rpc
                .search_for_viewer(&query, &session_pins::View::Legacy, false, v)
                .await
            else {
                panic!()
            };
            assert_eq!(result["sessions"][0]["hiddenFromInvolvingMe"], hidden);
            assert_eq!(result["results"].as_array().unwrap().len(), 1);
            assert!(result["results"][0].get("hiddenFromInvolvingMe").is_none());
            let RpcDispatchOutcome::Handled(result) =
                rpc.handle_subscription(&watch, Some(stream)).await
            else {
                panic!()
            };
            assert_eq!(
                result["list"]["sessions"][0]["hiddenFromInvolvingMe"],
                hidden
            );
        }
        assert_eq!(rows[0]["hiddenFromInvolvingMe"], true);
        assert_eq!(rows[1]["hiddenFromInvolvingMe"], false);
        println!("personal-rows-contract:{}", json!(rows));
    }

    #[tokio::test]
    async fn bounded_capacity_never_evicts_another_hidden_choice() {
        let rpc = RpcDispatcher::new();
        read(&rpc, "sessions.create", json!({"key":"main"})).await;
        let session_id = id(&rpc).await;
        let caller = profile("first");
        let mut input = input(true, &session_id);
        input.as_object_mut().unwrap().remove("agentId");
        for n in 0..MAX_HIDDEN {
            assert!(
                set(&rpc, Some(&profile(&n.to_string())), input.clone(), true)
                    .await
                    .is_some()
            );
        }
        assert!(set(&rpc, Some(&caller), input.clone(), true)
            .await
            .is_none());
        let original = profile("0");
        assert!(set(&rpc, Some(&original), input.clone(), true)
            .await
            .is_some());
        input["hidden"] = json!(false);
        assert!(set(&rpc, Some(&original), input.clone(), true)
            .await
            .is_some());
        input["hidden"] = json!(true);
        assert!(set(&rpc, Some(&caller), input, true).await.is_some());
        assert_eq!(
            rpc.sessions.entries.lock().await[LOCAL].involvement.len(),
            MAX_HIDDEN
        );
    }

    #[tokio::test]
    async fn local_preferences_survive_disk_reopen_but_not_a_session_reset() {
        let dir = std::env::temp_dir().join(format!("local-involvement-{}", next_session_id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("sessions.json");
        let cfg = json!({"session":{"storePath":path}});
        let rpc = RpcDispatcher::new();
        patch_config(&rpc, cfg.clone()).await;
        read(&rpc, "sessions.create", json!({"key":"main"})).await;
        let viewer = profile("opaque-owner");
        let before = id(&rpc).await;
        assert!(set(&rpc, Some(&viewer), input(true, &before), true)
            .await
            .is_some());
        drop(rpc);
        let disk = std::fs::read_to_string(&path).unwrap();
        assert!(disk.contains(&viewer.key(&before)));
        assert!(!disk.contains("opaque-owner"));
        let reopened = RpcDispatcher::new();
        patch_config(&reopened, cfg).await;
        let same = profile("opaque-owner");
        let page = list(&reopened, Some(&same)).await;
        assert_eq!(page["sessions"][0]["hiddenFromInvolvingMe"], true);
        assert_eq!(
            list(&reopened, Some(&profile("other"))).await["sessions"][0]["hiddenFromInvolvingMe"],
            false
        );
        reopened.sessions.reset(LOCAL, "reset".into()).await;
        assert_ne!(id(&reopened).await, before);
        assert!(set(&reopened, Some(&same), input(false, &before), true)
            .await
            .is_none());
        assert_eq!(
            list(&reopened, Some(&same)).await["sessions"][0]["hiddenFromInvolvingMe"],
            false
        );
        assert!(!std::fs::read_to_string(&path)
            .unwrap()
            .contains(&viewer.key(&before)));
        drop(reopened);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
