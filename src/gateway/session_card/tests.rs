use super::*;
use crate::gateway::chat_reads::tests::read;
use crate::gateway::tests::patch_config;

const KEY: &str = "agent:main:main";
const GET: &str = "progressCard.get";
const PUT: &str = "progressCard.put";

fn actor(key: &str) -> Principal {
    Principal {
        verified_key_id: key.to_owned(),
        writer: true,
        admin: false,
    }
}
fn request(method: &str, params: Value) -> RpcRequestFrame {
    RpcRequestFrame {
        id: "card".into(),
        method: method.into(),
        params,
    }
}

async fn invoke(
    rpc: &RpcDispatcher,
    peer: &presence::Peer,
    user: &Principal,
    method: &str,
    params: Value,
) -> Value {
    let req = request(method, params);
    let out = rpc
        .progress_card(&req, Some((peer, user)), || Some(()))
        .await;
    let RpcDispatchOutcome::Handled(value) = out else {
        panic!("expected successful card operation")
    };
    value
}

#[test]
fn text_mutation_cap_counts_utf8_and_json_escapes_without_copying_the_payload() {
    // Two surrounding quote bytes, UTF-8 bytes for each non-ASCII
    // character, and six bytes per escaped U+0001 in compact JSON.
    const LIMIT: usize = 256 * 1024;
    assert!(bounded_text_mutation(&json!("x".repeat(LIMIT - 2))));
    assert!(!bounded_text_mutation(&json!("x".repeat(LIMIT - 1))));
    assert!(bounded_text_mutation(&json!(
        "\u{1f4cc}".repeat((LIMIT - 2) / 4)
    )));
    assert!(!bounded_text_mutation(
        &json!("\u{1f4cc}".repeat(LIMIT / 4))
    ));
    assert!(!bounded_text_mutation(
        &json!({"a":["\u{1}".repeat(LIMIT/6)]})
    ));
}

#[test]
fn replace_on_write_normalizes_utf8_bytes_and_active_steps() {
    let step = |text: &str, status: &str| Step {
        step: text.to_owned(),
        status: status.to_owned(),
    };
    let one = step(" Verify the text ", "pending");
    let active = step("In\u{202e} progress", "in_progress");
    let mut samples = Vec::new();
    let mut add = |markdown: Option<String>, plan: Vec<Step>| {
        let mut input = json!({"plan":&plan});
        if let Some(text) = &markdown {
            input["markdown"] = json!(text);
        }
        let actual = match Content::normalize(markdown, plan) {
            Ok(v) => json!({"value":v}),
            Err(error) => json!({"error":error}),
        };
        samples.push(json!([input, actual]));
    };
    for text in [
        "",
        "  ",
        "\u{feff}\u{2060}",
        "\u{0085}",
        "  Keep spacing\n",
        "Visible\u{e0000}\u{e007f}\u{206a}",
        "a\u{200e}\u{202c}\u{200b}b",
    ] {
        add(Some(text.to_owned()), Vec::new());
    }
    add(Some("é".repeat(4096)), Vec::new());
    add(Some("é".repeat(4097)), Vec::new());
    add(Some(" ".repeat(8193)), Vec::new());
    add(None, Vec::new());
    add(None, vec![one.clone(); 50]);
    add(None, vec![one.clone(); 51]);
    add(None, vec![step(" ", "pending")]);
    add(None, vec![step("\u{200b}\u{feff}", "in_progress")]);
    add(None, vec![step("text", "started")]);
    add(None, vec![active.clone(), active.clone()]);
    add(None, vec![step(&"📌".repeat(128), "completed")]);
    add(None, vec![step(&"📌".repeat(129), "completed")]);
    add(
        Some("Overview".into()),
        vec![step("Done", "completed"), active, one],
    );
    assert_eq!(samples.len(), 20);
    assert_eq!(samples[6][1]["value"]["markdown"], "ab");
    assert_eq!(samples[19][1]["value"]["steps"][1]["step"], "In progress");
    assert!(samples[8][1]["error"].is_string());
    assert!(samples[16][1]["error"].is_string());
    println!("card-inputs:{}", json!(samples));
}

#[test]
fn reset_distinguishes_unused_live_and_already_cleared_rows() {
    let mut snapshots = Vec::new();
    for present in [false, true] {
        for revision in [0, 1, 2, 3, 50, 9_999_999, MAX_REVISION - 1] {
            if present && revision == 0 {
                continue;
            }
            let mut card = State {
                revision,
                value: present.then(|| Stored {
                    actor: "device".to_string(),
                    updated_at: 123,
                    content: Content {
                        markdown: Some("checked".to_string()),
                        steps: Vec::new(),
                    },
                }),
            };
            card.reset();
            let stored = serde_json::to_value(&card).unwrap();
            assert!(!stored.to_string().contains("checked"));
            let reopened: State = serde_json::from_value(stored).unwrap();
            assert_eq!(reopened.is_empty(), revision == 0);
            assert_eq!(
                reopened.revision,
                if revision == 0 { 0 } else { revision + 1 }
            );
            assert!(reopened.value.is_none());
            snapshots.push(json!([revision, present, reopened.revision]));
        }
    }
    println!("card-reset-rows:{}", json!(snapshots));
}

#[test]
fn delayed_clear_after_two_resets_cannot_erase_replacement() {
    let new = || Content::normalize(Some("next".into()), Vec::new()).unwrap();
    let mut card = State::default();
    card.reset();
    assert!(card.replace("a".into(), new(), None).unwrap());
    assert_eq!(card.revision, 1);
    assert!(card
        .replace("a".into(), Content::default(), Some(1))
        .unwrap());
    assert!(!card
        .replace("a".into(), Content::default(), Some(2))
        .unwrap());
    card.reset();
    card.reset();
    assert!(card.replace("b".into(), new(), None).unwrap());
    let old = card.project(KEY, "b");
    assert_eq!(old["revision"], 5);
    assert_eq!(card.project(KEY, "a"), Value::Null);
    assert!(card
        .replace("a".into(), Content::default(), Some(5))
        .is_err());
    for stale in 1..5 {
        assert!(!card
            .replace("b".into(), Content::default(), Some(stale))
            .unwrap());
        assert_eq!(card.project(KEY, "b"), old);
    }
    assert!(card
        .replace("b".into(), Content::default(), Some(5))
        .unwrap());
    assert_eq!(card.project(KEY, "b"), Value::Null);
}

#[tokio::test]
async fn private_revisions_round_trip_reopen_and_reject_stale_clears() {
    let root = std::env::temp_dir().join(format!("signed-card-{}", next_session_id()));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("sessions.json");
    let cfg = json!({"session":{"storePath":path}});
    let rpc = RpcDispatcher::new();
    patch_config(&rpc, cfg.clone()).await;
    read(&rpc, "sessions.create", json!({"key":"main"})).await;
    let registry = presence::Registry::default();
    let owner = registry.join("device-a".into(), "a").unwrap();
    let sidebar = registry.join("device-a".into(), "second-window").unwrap();
    let another = registry.join("device-b".into(), "b").unwrap();
    let mut notices = sidebar.watch_notices().unwrap();
    let mut foreign = another.watch_notices().unwrap();
    let writer = actor("owner-key-not-in-the-store");
    let admin = Principal {
        admin: true,
        ..actor("other")
    };
    let get = json!({"sessionKey":"main"});
    let input = json!({"sessionKey":"main","markdown":"Private\u{200b} update","plan":[{"step":"Review","status":"in_progress"}]});
    let first = invoke(&rpc, &owner, &writer, PUT, input.clone()).await;
    let first_event = notices.try_recv().unwrap();
    assert_eq!(first_event["event"], "progressCard.changed");
    assert_eq!(
        first_event["payload"],
        json!({"sessionKey":KEY,"revision":1})
    );
    assert_eq!(first["card"]["markdown"], "Private update");
    assert_eq!(first["card"]["steps"][0]["step"], "Review");
    assert_eq!(first["card"]["sessionKey"], KEY);
    assert!(first["card"].get("actor").is_none());
    assert_eq!(
        invoke(&rpc, &another, &admin, GET, get.clone()).await,
        json!({"card":null})
    );
    let overwrite = request(PUT, input.clone());
    assert!(matches!(
        rpc.progress_card(&overwrite, Some((&another, &admin)), || Some(()))
            .await,
        RpcDispatchOutcome::Error { .. }
    ));
    assert!(foreign.try_recv().is_err());
    assert!(!std::fs::read_to_string(&path)
        .unwrap()
        .contains(&writer.verified_key_id));

    let fresh = RpcDispatcher::new();
    patch_config(&fresh, cfg.clone()).await;
    let fetched = invoke(&fresh, &owner, &writer, GET, get.clone()).await;
    assert_eq!(fetched, first);
    let modify = json!({"sessionKey":KEY,"agentId":"main","markdown":"Second"});
    let next = invoke(&fresh, &owner, &writer, PUT, modify.clone()).await;
    assert_eq!(next["card"]["revision"], 2);
    assert!(next["card"].get("steps").is_none());
    let changed = notices.try_recv().unwrap();
    let stale = json!({"sessionKey":"main","expectedRevision":1});
    let same = invoke(&fresh, &owner, &writer, PUT, stale.clone()).await;
    assert_eq!(same, next);
    assert!(notices.try_recv().is_err());
    let clear = json!({"sessionKey":"main","expectedRevision":2});
    let cleared = invoke(&fresh, &owner, &writer, PUT, clear.clone()).await;
    assert_eq!(cleared, json!({"card":null}));
    let gone = notices.try_recv().unwrap();
    assert_eq!(gone["payload"], json!({"sessionKey":KEY,"revision":null}));
    let replacement = invoke(&fresh, &owner, &writer, PUT, input.clone()).await;
    assert_eq!(replacement["card"]["revision"], 4);
    assert!(foreign.try_recv().is_err());

    fresh.sessions.reset(KEY, "reset".into()).await;
    let reset = RpcDispatcher::new();
    patch_config(&reset, cfg).await;
    assert_eq!(
        invoke(&reset, &owner, &writer, GET, get.clone()).await,
        json!({"card":null})
    );
    let restarted = invoke(&reset, &owner, &writer, PUT, modify.clone()).await;
    assert_eq!(restarted["card"]["revision"], 6);
    assert_eq!(
        invoke(
            &reset,
            &owner,
            &writer,
            PUT,
            json!({"sessionKey":"main","expectedRevision":4})
        )
        .await,
        restarted
    );
    println!(
        "card-requests:{}",
        json!([input, get, modify, stale, clear])
    );
    println!(
        "card-results:{}",
        json!([
            first,
            first_event["payload"],
            fetched,
            next,
            changed["payload"],
            same,
            cleared,
            gone["payload"],
            replacement,
            restarted
        ])
    );
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(&root).unwrap();
}

#[tokio::test]
async fn malformed_or_revoked_requests_cannot_change_the_card() {
    let rpc = RpcDispatcher::new();
    read(&rpc, "sessions.create", json!({"key":"main"})).await;
    let peers = presence::Registry::default();
    let peer = peers.join("owner".into(), "a").unwrap();
    let mut notices = peer.watch_notices().unwrap();
    let writer = actor("a");
    let reader = Principal {
        writer: false,
        ..actor("a")
    };
    let req = request(PUT, json!({"sessionKey":"main","markdown":"title"}));
    assert!(matches!(
        rpc.progress_card(&req, None, || Some(())).await,
        RpcDispatchOutcome::Error { .. }
    ));
    assert!(matches!(
        rpc.progress_card(&req, Some((&peer, &reader)), || Some(()))
            .await,
        RpcDispatchOutcome::Error { .. }
    ));
    assert!(matches!(
        rpc.progress_card(&req, Some((&peer, &writer)), || None::<()>)
            .await,
        RpcDispatchOutcome::Error { .. }
    ));
    for (method, value) in [
        (GET, json!({"sessionKey":"main","agentId":"other"})),
        (GET, json!({"sessionKey":"main","markdown":"x"})),
        (PUT, json!({"sessionKey":"main","markdown":null})),
        (
            PUT,
            json!({"sessionKey":"main","markdown":"new","expectedRevision":1}),
        ),
        (PUT, json!({"sessionKey":"main","expectedRevision":0})),
        (
            PUT,
            json!({"sessionKey":"main","expectedRevision":MAX_REVISION+1}),
        ),
        (
            PUT,
            json!({"sessionKey":"main","plan":[{"step":"a","status":"pending","extra":true}]}),
        ),
        (
            PUT,
            json!({"sessionKey":"main","plan":[{"step":"x","status":"started"}]}),
        ),
        (
            PUT,
            json!({"sessionKey":"main","plan":[{"step":"\u{200b}","status":"pending"}]}),
        ),
        (PUT, json!({"sessionKey":"main","device":"other"})),
    ] {
        let request = request(method, value);
        assert!(matches!(
            rpc.progress_card(&request, Some((&peer, &writer)), || Some(()))
                .await,
            RpcDispatchOutcome::Error { .. }
        ));
    }
    assert!(notices.try_recv().is_err());
    assert_eq!(
        invoke(&rpc, &peer, &reader, GET, json!({"sessionKey":"main"})).await,
        json!({"card":null})
    );
}
