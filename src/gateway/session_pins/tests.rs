use super::*;

#[test]
fn personal_rail_edits_preserve_unknown_shortcuts_and_order() {
    let mut cases = Vec::new();
    for input in [
        Value::Null,
        json!([]),
        json!(["session:a", "session:b", "session:a", "session-rail:b"]),
        json!(["session: a ", "session:", "session:  ", "route:settings"]),
        json!([
            "session:\u{feff}b\u{3000}",
            "session:\u{85}a",
            "session:c",
            "Session:a"
        ]),
        json!([false,null,7,{"shortcut":"session:a"}, ["session:a"], "session-rail:a"]),
    ] {
        for keys in [
            vec![],
            vec!["a"],
            vec!["b", "c"],
            vec!["a", "a", "b"],
            vec!["c", "d", "a"],
        ] {
            let keys = keys.into_iter().map(str::to_owned).collect::<Vec<_>>();
            for pinned in [true, false] {
                let result = edit(input.as_array().map(Vec::as_slice), &keys, pinned);
                let list = order(&result);
                let view = View::personal(&result);
                let ranked = ["a", "b", "c", "d"].map(|key| {
                    let row = SessionEntry::new(key);
                    let mut item = json!({"pinned": true,"pinnedAt": 77});
                    let rank = view.rank(&row, 0);
                    view.present(rank, &mut item);
                    json!([rank, item])
                });
                cases.push(json!([input, keys, pinned, result, list, ranked]));
            }
        }
    }
    assert_eq!(cases.len(), 60);
    assert_eq!(
        cases[0][3],
        json!(["route:cron", "route:plugins", "route:usage"])
    );
    assert_eq!(cases[23][3], json!(["session:b", "session-rail:b"]));
    assert_eq!(cases[42][4], json!(["b", "\u{85}a", "c", "a"]));
    println!("pins-oracle:{}", json!(cases));
}

use crate::gateway::chat_reads::tests::read;
use crate::gateway::local_profiles::Store;
use crate::gateway::session_feedback::Principal;

const MAIN: &str = "agent:main:main";
const ONE: &str = "agent:main:session:one";
const TWO: &str = "agent:main:session:two";

fn user(id: &str) -> Principal {
    Principal {
        verified_key_id: id.to_owned(),
        admin: true,
        writer: false,
    }
}

fn frame(method: &str, params: Value) -> RpcRequestFrame {
    RpcRequestFrame {
        id: "pins".into(),
        method: method.into(),
        params,
    }
}
fn success(out: RpcDispatchOutcome) -> Value {
    match out {
        RpcDispatchOutcome::Handled(v) => v,
        other => panic!("expected success: {other:?}"),
    }
}
async fn page(r: &RpcDispatcher, view: &View, params: Value) -> Value {
    success(
        r.list_with_pins(&frame("sessions.list", params), view)
            .await,
    )
}

#[tokio::test]
async fn negotiated_pins_order_filter_and_preserve_legacy_sidebar_on_reopen() {
    let path = std::env::temp_dir().join(format!("sidebar-test-{}.json", next_session_id()));
    let store = Store::open(&path).unwrap();
    let rpc = Arc::new(RpcDispatcher::new());
    let (a, b) = (user("a"), user("b"));
    let owner = store.online(&a, "own").await.unwrap();
    let second = store.online(&a, "second").await.unwrap();
    let another = store.online(&b, "other").await.unwrap();
    let mut own = owner.watch_notices().unwrap();
    let mut other_tab = second.watch_notices().unwrap();
    let foreign = another.watch_notices().unwrap();
    for key in [MAIN, ONE, TWO] {
        read(&rpc, "sessions.create", json!({"key":key})).await;
    }
    read(&rpc, "sessions.patch", json!({"key":MAIN,"pinned":true})).await;
    let baseline = page(&rpc, &View::Legacy, json!({"rowMode":"sidebar"})).await;
    assert_eq!(baseline["sessions"][0]["key"], MAIN);
    assert!(baseline["sessions"][0]["pinnedAt"].is_number());
    let input = frame(
        "sessions.patch",
        json!({"key":TWO,"pinned":true,"expectedCategory":null,
        "expectedSidebarRoot":true,"expectedArchived":false}),
    );
    let first = success(store.patch_pins(rpc.clone(), &input, &a, || Some(())).await);
    assert_eq!(first["entry"]["pinned"], true);
    assert_eq!(first["key"], TWO);
    assert!(first["entry"].get("pinnedAt").is_none());
    let change = own.try_recv().unwrap();
    assert_eq!(change["payload"]["keys"], json!(["ui.railShortcuts"]));
    assert_eq!(other_tab.try_recv().unwrap(), change);
    assert!(foreign.is_empty());
    assert_eq!(
        success(store.patch_pins(rpc.clone(), &input, &a, || Some(())).await),
        first
    );
    assert!(own.is_empty());
    let batch = frame(
        "sessions.patchMany",
        json!({
            "targets":[{"key":ONE,"agentId":"main"},{"key":MAIN,"expectedSessionId":"old"},{"key":"agent:main:session:gone"}],
            "patch":{"pinned":true}
        }),
    );
    let updated = success(store.patch_pins(rpc.clone(), &batch, &a, || Some(())).await);
    assert_eq!(
        updated["outcomes"][0],
        json!({"key":ONE,"agentId":"main","ok":true})
    );
    for n in [1, 2] {
        assert_eq!(updated["outcomes"][n]["ok"], false);
    }
    assert!(own.try_recv().is_ok());
    assert!(foreign.is_empty());
    let reopened = Store::open(&path).unwrap();
    let personal = reopened.pin_view(&a).await;
    let filtered = page(&rpc, &personal, json!({"rowMode":"sidebar","pinned":true})).await;
    let keys = |data: &Value| {
        data["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["key"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(keys(&filtered), vec![json!(TWO), json!(ONE)]);
    assert!(filtered["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v["pinned"] == true && v.get("pinnedAt").is_none()));
    let profile_page = page(&rpc, &personal, json!({"rowMode":"sidebar"})).await;
    assert_ne!(profile_page["rowsRevision"], baseline["rowsRevision"]);
    assert_eq!(
        page(
            &rpc,
            &personal,
            json!({"rowMode":"sidebar","ifRowsRevision":profile_page["rowsRevision"]})
        )
        .await["rowsUnchanged"],
        true
    );
    assert_eq!(
        page(&rpc, &View::Legacy, json!({"rowMode":"sidebar"})).await["rowsRevision"],
        baseline["rowsRevision"]
    );
    let other = page(&rpc, &reopened.pin_view(&b).await, json!({"pinned":true})).await;
    assert_eq!(other["totalCount"], 0);
    assert_eq!(
        keys(&page(&rpc, &personal, json!({"pinned":false})).await),
        vec![json!(MAIN)]
    );
    assert_eq!(
        keys(&page(&rpc, &View::Legacy, json!({"pinned":true})).await),
        vec![json!(MAIN)]
    );
    let mut streams = session_streams::Streams::default();
    let feed = success(
        rpc.subscribe_with_pins(
            &frame(
                "sessions.subscribe",
                json!({"rowMode":"sidebar","pinned":true}),
            ),
            Some(&mut streams),
            &personal,
        )
        .await,
    );
    assert_eq!(keys(&feed["list"]), keys(&filtered));
    let mut described = read(&rpc, "sessions.describe", json!({"key":MAIN})).await;
    personal
        .project_result(&rpc, "sessions.describe", &mut described)
        .await;
    assert_eq!(described["session"]["pinned"], false);
    assert!(described["session"].get("pinnedAt").is_none());
    let view = View::for_client(
        Some(&reopened),
        Some(&a),
        true,
        &json!({"rowMode":"compact"}),
    )
    .await;
    let hidden = page(&rpc, &view, json!({"rowMode":"compact"})).await;
    assert!(hidden["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v.get("pinned").is_none() && v.get("pinnedAt").is_none()));
    assert!(matches!(
        rpc.list_with_pins(&frame("sessions.list", json!({"pinned":true})), &view)
            .await,
        RpcDispatchOutcome::Error { .. }
    ));
    let explicit = View::for_client(
        Some(&reopened),
        Some(&a),
        true,
        &json!({"rowMode":"compact","pinned":true}),
    )
    .await;
    assert_eq!(
        keys(&page(&rpc, &explicit, json!({"pinned":true})).await),
        keys(&filtered)
    );
    assert!(!View::for_client(None, Some(&a), false, &json!({}))
        .await
        .may_filter());
    assert!(!View::for_client(Some(&reopened), None, false, &json!({}))
        .await
        .may_filter());
    let remove = frame("sessions.patch", json!({"key":TWO,"pinned":false}));
    let removed = success(
        reopened
            .patch_pins(rpc.clone(), &remove, &a, || Some(()))
            .await,
    );
    assert_eq!(
        keys(&page(&rpc, &reopened.pin_view(&a).await, json!({"pinned":true})).await),
        vec![json!(ONE)]
    );
    assert_eq!(removed["entry"]["pinned"], false);
    println!(
        "pin-requests:{}",
        json!([input.params,batch.params,remove.params,{"rowMode":"sidebar","pinned":true}])
    );
    println!(
        "pin-results:{}",
        json!([updated, filtered["sessions"][0], filtered["sessions"][1]])
    );
    std::fs::remove_file(&path).unwrap();
}

#[tokio::test]
async fn no_shared_fallback_no_partial_profile_writes_and_no_lost_update() {
    let path = std::env::temp_dir().join(format!("sidebar-edit-{}.json", next_session_id()));
    let store = Store::open(&path).unwrap();
    let r = Arc::new(RpcDispatcher::new());
    let person = user("p");
    let viewer = Principal {
        admin: false,
        ..user("p")
    };
    let peer = store.online(&person, "p").await.unwrap();
    let mut notices = peer.watch_notices().unwrap();
    for key in [MAIN, ONE, TWO] {
        read(&r, "sessions.create", json!({"key":key})).await;
    }
    read(
        &r,
        "sessions.patch",
        json!({"key":MAIN,"snoozedUntil":now_ms()+600_000}),
    )
    .await;
    let one = frame("sessions.patch", json!({"key":ONE,"pinned":true}));
    let two = frame("sessions.patch", json!({"key":TWO,"pinned":true}));
    assert!(matches!(
        store
            .patch_pins(r.clone(), &one, &person, || None::<()>)
            .await,
        RpcDispatchOutcome::Error { .. }
    ));
    assert!(matches!(
        store
            .patch_pins(r.clone(), &one, &viewer, || Some(()))
            .await,
        RpcDispatchOutcome::Error { .. }
    ));
    for (method, params) in [
        ("sessions.patch", json!({"key":MAIN,"pinned":true})),
        (
            "sessions.patch",
            json!({"key":TWO,"pinned":true,"category":"shared"}),
        ),
        (
            "sessions.patch",
            json!({"key":TWO,"pinned":true,"expectedCategory":"stale"}),
        ),
        (
            "sessions.patch",
            json!({"key":TWO,"pinned":true,"expectedArchived":true}),
        ),
        (
            "sessions.patch",
            json!({"key":TWO,"pinned":true,"expectedSidebarRoot":false}),
        ),
        (
            "sessions.patch",
            json!({"key":TWO,"pinned":true,"expectedMarkedUnreadAt":null}),
        ),
        (
            "sessions.patch",
            json!({"key":TWO,"pinned":true,"agentId":"other"}),
        ),
        (
            "sessions.patch",
            json!({"key":TWO,"pinned":true,"profileId":"other"}),
        ),
        (
            "sessions.patchMany",
            json!({"targets":[{"key":"main"},{"key":MAIN}],"patch":{"pinned":true}}),
        ),
        (
            "sessions.patchMany",
            json!({"targets":[{"key":TWO}],"patch":{"pinned":false,"unread":true}}),
        ),
    ] {
        assert!(edits(&normalize(method), &params));
        let req = frame(method, params);
        assert!(matches!(
            store
                .patch_pins(r.clone(), &req, &person, || Some(()))
                .await,
            RpcDispatchOutcome::Error { .. }
        ));
    }
    assert!(!path.exists());
    assert!(notices.is_empty());
    let (a, b) = tokio::join!(
        store.patch_pins(r.clone(), &one, &person, || Some(())),
        store.patch_pins(r.clone(), &two, &person, || Some(()))
    );
    success(a);
    success(b);
    assert!(notices.try_recv().is_ok() && notices.try_recv().is_ok() && notices.is_empty());
    let current = page(&r, &store.pin_view(&person).await, json!({"pinned":true})).await;
    assert_eq!(current["totalCount"], 2);
    let changed = std::fs::read(&path).unwrap();
    let other = Store::open(&path).unwrap();
    let unpin = frame("sessions.patch", json!({"key":ONE,"pinned":false}));
    success(
        other
            .patch_pins(r.clone(), &unpin, &person, || Some(()))
            .await,
    );
    assert_ne!(std::fs::read(&path).unwrap(), changed);
    assert!(matches!(
        store
            .patch_pins(r.clone(), &unpin, &person, || Some(()))
            .await,
        RpcDispatchOutcome::Error { .. }
    ));
    assert!(notices.is_empty());
    assert_eq!(
        page(&r, &store.pin_view(&person).await, json!({"pinned":true})).await["sessions"],
        current["sessions"]
    );
    std::fs::remove_file(&path).unwrap();
}

#[tokio::test]
async fn rail_entries_are_not_effective_pins_while_archived_or_asleep() {
    let rpc = RpcDispatcher::new();
    let view = View::personal(&[json!(format!("session:{ONE}"))]);
    let data = json!({"key":ONE,"idempotencyKey":"pin-replay"});
    let original = read(&rpc, "sessions.create", data.clone()).await;
    let mut shared = read(&rpc, "sessions.patch", json!({"key":ONE,"pinned":true})).await;
    assert!(shared["entry"]["pinnedAt"].is_number());
    view.project_result(&rpc, "sessions.patch", &mut shared)
        .await;
    assert_eq!(shared["entry"]["pinned"], true);
    assert!(shared["entry"].get("pinnedAt").is_none());
    for (hide, show, query) in [
        (
            json!({"key":ONE,"archived":true,"expectedSessionId":original["sessionId"]}),
            json!({"key":ONE,"archived":false,"expectedSessionId":original["sessionId"]}),
            json!({"archived":"all"}),
        ),
        (
            json!({"key":ONE,"snoozedUntil":now_ms()+600_000}),
            json!({"key":ONE,"snoozedUntil":null}),
            json!({"snoozedOnly":true}),
        ),
    ] {
        let mut inactive = read(&rpc, "sessions.patch", hide).await;
        view.project_result(&rpc, "sessions.patch", &mut inactive)
            .await;
        assert_eq!(inactive["entry"]["pinned"], false);
        let page_data = page(&rpc, &view, query.clone()).await;
        assert_eq!(page_data["sessions"][0]["pinned"], false);
        assert!(page_data["sessions"][0].get("pinnedAt").is_none());
        let mut filter = query;
        filter["pinned"] = json!(true);
        assert_eq!(page(&rpc, &view, filter).await["totalCount"], 0);
        let mut replay = read(&rpc, "sessions.create", data.clone()).await;
        assert_eq!(replay["sessionId"], original["sessionId"]);
        assert!(replay["entry"]["pinnedAt"].is_number());
        view.project_result(&rpc, "sessions.create", &mut replay)
            .await;
        assert_eq!(replay["entry"]["pinned"], false);
        assert!(replay["entry"].get("pinnedAt").is_none());
        read(&rpc, "sessions.patch", show).await;
        let mut described = read(&rpc, "sessions.describe", json!({"key":ONE})).await;
        view.project_result(&rpc, "sessions.describe", &mut described)
            .await;
        assert_eq!(described["session"]["pinned"], true);
        assert_eq!(
            page(&rpc, &view, json!({"pinned":true})).await["totalCount"],
            1
        );
    }
    let mut stale = read(&rpc, "sessions.create", data).await;
    stale["entry"]["sessionId"] = json!("stale");
    view.project_result(&rpc, "sessions.create", &mut stale)
        .await;
    assert!(stale["entry"].get("pinned").is_none());
    assert!(stale["entry"].get("pinnedAt").is_none());
}

#[test]
fn rail_preference_alone_cannot_rank_child_sessions() {
    let sub = "agent:main:subagent:local";
    let view = View::personal(&[
        json!(format!("session:{sub}")),
        json!(format!("session:{TWO}")),
    ]);
    let mut child = SessionEntry::new(TWO);
    assert_eq!(view.rank(&child, 0), 1);
    child.spawned_by = Some(MAIN.to_owned());
    assert_eq!(view.rank(&child, 0), 0);
    assert_eq!(view.rank(&SessionEntry::new(sub), 0), 0);
}

#[test]
fn effective_rank_boundaries_match_local_session_state() {
    let sub = "agent:main:subagent:local";
    let keys = [MAIN, ONE, TWO, sub];
    let entries = keys.map(|key| json!(format!("session:{key}")));
    let view = View::personal(&entries);
    let mut cases = Vec::new();
    for (key, state) in [
        (MAIN, json!({})),
        (ONE, json!({"archivedAt":75})),
        (TWO, json!({"snoozedUntil":100})),
        (sub, json!({})),
        ("agent:main:session:off-rail", json!({})),
        (ONE, json!({"spawnedBy":MAIN})),
        (ONE, json!({"spawnedBy":"  "})),
    ] {
        let mut row = SessionEntry::new(key);
        row.spawned_by = state["spawnedBy"].as_str().map(str::to_owned);
        let mut sidebar = state.clone();
        sidebar.as_object_mut().unwrap().remove("spawnedBy");
        row.sidebar = serde_json::from_value(sidebar).unwrap();
        for now in [99, 100, 101] {
            cases.push(json!([key, state, now, view.rank(&row, now)]));
        }
    }
    assert_eq!(cases.len(), 21);
    assert_eq!(cases[6][3], 0);
    assert_eq!(cases[7][3], 2);
    println!("pin-ranks:{}", json!([keys, cases]));
}
