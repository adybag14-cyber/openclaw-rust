use super::policy::{Expected, Goal, Operation};
use super::*;
use Change::*;

#[test]
fn exact_transitions_match_the_main_reference_for_sessions_without_a_fresh_token_count() {
    let mut cases = Vec::new();
    let session = "local-session-123";
    let mk_operation = |id: &str, change: Change| {
        let goal_id = derive_id(session, id);
        Operation {
            operation_id: id.to_owned(),
            goal_id,
            issued_at_ms: 1000,
            change,
        }
    };
    let mut current: Option<Goal> = None;
    let start = |objective: &str, expected_completed_goal: Option<Expected>| Start {
        objective: objective.to_owned(),
        expected_completed_goal,
    };
    let mut step = |op: Operation, now: u64| {
        let before = current.clone();
        let out = match op.apply(current.as_ref(), now) {
            Ok((next, changed)) => {
                let result = op.result(session, next.as_ref(), false, false);
                current = next;
                json!({"result":result,"changed":changed})
            }
            Err(Reject(reason, message)) => json!({"error":reason,"message":message}),
        };
        cases.push(json!([session, before, op, now, out]));
    };
    let id = derive_id(session, "start-a");
    let mutation = |change| Operation {
        operation_id: "operation".into(),
        goal_id: id.clone(),
        issued_at_ms: 1000,
        change,
    };
    step(mutation(Clear), 1000);
    step(
        mutation(Edit {
            objective: "missing".into(),
        }),
        1001,
    );
    step(mk_operation("blank", start("  ", None)), 1002);
    step(mk_operation("start-a", start("Initial", None)), 1003);
    step(mk_operation("start-a", start("New label", None)), 1004);
    step(mk_operation("start-b", start("Collision", None)), 1005);
    step(
        mutation(Pause {
            note: Some("Hold".into()),
        }),
        1006,
    );
    step(mutation(Pause { note: None }), 1007);
    step(
        mutation(Pause {
            note: Some("Hold".into()),
        }),
        1008,
    );
    step(
        mutation(Pause {
            note: Some("Later".into()),
        }),
        1009,
    );
    step(mutation(Resume { note: None }), 1010);
    step(
        mutation(Resume {
            note: Some("Ready".into()),
        }),
        1011,
    );
    step(mutation(Block { note: None }), 1012);
    step(
        mutation(Edit {
            objective: "Initial".into(),
        }),
        1013,
    );
    step(
        mutation(Edit {
            objective: "  ".into(),
        }),
        1014,
    );
    step(
        mutation(Edit {
            objective: "Adjusted".into(),
        }),
        1015,
    );
    let replace = |objective: &str, time| Replace {
        objective: objective.into(),
        expected_goal_updated_at: time,
        expected_run_id: "run-123".into(),
    };
    step(mutation(replace("Adjusted", 1000)), 1016);
    step(mutation(replace("Changed", 1000)), 1017);
    step(mutation(replace("Changed", 1015)), 1018);
    step(
        mutation(Complete {
            note: Some("Done".into()),
        }),
        1019,
    );
    step(
        mutation(Complete {
            note: Some("Reviewed".into()),
        }),
        1020,
    );
    step(mutation(Complete { note: None }), 1021);
    step(mutation(Block { note: None }), 1022);
    step(mutation(Pause { note: None }), 1023);
    step(
        mutation(Edit {
            objective: "Too late".into(),
        }),
        1024,
    );
    step(mutation(Resume { note: None }), 1025);
    step(mutation(Complete { note: None }), 1026);
    let expected = |updated_at| {
        Some(Expected {
            id: id.clone(),
            updated_at,
        })
    };
    step(mk_operation("start-b", start("Next", expected(1019))), 1027);
    step(mk_operation("start-b", start("Next", expected(1026))), 1028);
    step(mutation(Clear), 1029);
    step(mk_operation("start-b", Clear), 1030);
    step(mk_operation("start-b", Clear), 1031);
    assert_eq!(cases.len(), 32);
    assert!(current.is_none());
    println!("goal-transitions:{}", json!(cases));
}

#[test]
fn stable_operation_window_guards_stale_and_unsafe_retries() {
    let now = 100_000_000;
    let mut cases = Vec::new();
    for (issued, err) in [
        (0, Some("expired")),
        (now - 86_400_000, Some("expired")),
        (now - 86_399_999, None),
        (now, None),
        (now + 300_000, None),
        (now + 300_001, Some("invalid")),
        (9_007_199_254_740_992, Some("invalid")),
    ] {
        let op = Operation {
            operation_id: "request".into(),
            goal_id: "goal".into(),
            issued_at_ms: issued,
            change: Clear,
        };
        let result = op.check_time(now).err().map(|e| e.0);
        assert_eq!(result, err);
        cases.push(json!([issued, now, result]));
    }
    println!("goal-validity:{}", json!(cases));
}

fn service() -> Arc<LocalChat> {
    LocalChat::new(
        LocalChatConfig {
            address: "127.0.0.1:8888".parse().unwrap(),
            model: "fixture".into(),
            enable_suggestions: false,
            enable_companion: false,
        },
        Arc::new(RpcDispatcher::new()),
    )
    .unwrap()
}
fn principal(name: &str) -> Principal {
    Principal {
        verified_key_id: name.to_owned(),
        admin: false,
        writer: true,
    }
}
fn frame(method: &str, params: Value) -> RpcRequestFrame {
    RpcRequestFrame {
        id: "goal-client".into(),
        method: method.to_owned(),
        params,
    }
}
fn begin() -> RpcRequestFrame {
    frame(
        "chat.send",
        json!({"sessionKey":"main","message":"First objective","idempotencyKey":"goal-start",
       "intent":{"kind":"session-goal-start","version":1,"issuedAtMs":now_ms()}}),
    )
}
fn update(session: &str, goal: &str, id: &str, action: &str) -> RpcRequestFrame {
    let mut params = json!({"sessionKey":"main","sessionId":session,"operationId":id,"goalId":goal,"issuedAtMs":now_ms()});
    if action == "clear" {
        return frame("sessions.goal.clear", params);
    }
    params["action"] = json!(action);
    frame("sessions.goal.update", params)
}
async fn apply(chat: &LocalChat, p: &Principal, req: &RpcRequestFrame) -> V<(Value, Option<Job>)> {
    chat.apply_goal(req, "one", Some(p), || Some(())).await
}
async fn describe(chat: &LocalChat, p: Option<&Principal>) -> Value {
    let req = frame("sessions.describe", json!({"key":"main"}));
    let RpcDispatchOutcome::Handled(value) = chat.rpc.handle_sessions_describe(&req, p).await
    else {
        panic!("missing local session")
    };
    value["session"].clone()
}
#[tokio::test]
async fn owner_resume_uses_one_real_turn_and_retries_cannot_roll_back_edits() {
    let chat = service();
    let p = principal("owner");
    let other = Principal {
        admin: true,
        ..principal("other")
    };
    let start = begin();
    let (ack, job) = apply(&chat, &p, &start).await.unwrap();
    assert_eq!(ack["status"], "started");
    let job = job.unwrap();
    let session = &job.session_id;
    let id = derive_id(session, "goal-start");
    assert_eq!(describe(&chat, Some(&p)).await["goal"]["id"], id);
    for actor in [None, Some(&other)] {
        assert!(describe(&chat, actor).await.get("goal").is_none());
    }
    assert_eq!(
        apply(&chat, &p, &start).await.unwrap().0["status"],
        "in_flight"
    );
    let paused = update(session, &id, "pause-at-start", "pause");
    assert!(apply(&chat, &other, &paused).await.is_err());
    let pause = apply(&chat, &p, &paused).await.unwrap().0;
    assert_eq!(pause["goal"]["status"], "paused");
    chat.finish(&job, Ok("first result".into())).await;
    let mut edit = update(session, &id, "edit-after-pause", "edit");
    edit.params["objective"] = json!("Second objective");
    let edited = apply(&chat, &p, &edit).await.unwrap().0;
    let replay = apply(&chat, &p, &paused).await.unwrap().0;
    assert_eq!(replay["goal"]["objective"], "Second objective");
    assert_eq!(replay["replayed"], true);
    let mut conflicting = paused.clone();
    conflicting.params["note"] = json!("not the same request");
    assert!(apply(&chat, &p, &conflicting).await.is_err());
    let mut replacement = update(session, &id, "replace-before-resume", "replace");
    replacement.params["objective"] = json!("Third objective");
    replacement.params["expectedGoalUpdatedAt"] = edited["goal"]["updatedAt"].clone();
    replacement.params["expectedRunId"] = json!("other-turn");
    assert!(apply(&chat, &p, &replacement).await.is_err());
    replacement.params["expectedRunId"] = json!("goal-start");
    let replaced = apply(&chat, &p, &replacement).await.unwrap().0;
    let mut resume = update(session, &id, "resume-goal", "resume");
    resume.params["note"] = json!("Follow the outline");
    let (a, b) = tokio::join!(apply(&chat, &p, &resume), apply(&chat, &p, &resume));
    let mut replies = [a.unwrap(), b.unwrap()];
    replies.sort_by_key(|r| r.1.is_none());
    let [(accepted, turn), (again, none)] = replies;
    assert!(none.is_none());
    assert_eq!(accepted["status"], "started");
    assert_eq!(again["replayed"], true);
    assert_eq!(again["runId"], "resume-goal");
    let turn = turn.unwrap();
    assert_eq!(turn.messages.last().unwrap()["content"],"Continue pursuing the current goal.\nObjective: Third objective\nOperator note: Follow the outline");
    chat.finish(&turn, Ok("second result".into())).await;
    let done = update(session, &id, "done-goal", "complete");
    let finished = apply(&chat, &p, &done).await.unwrap().0;
    assert_eq!(finished["goal"]["status"], "complete");
    let clear = update(session, &id, "clear-goal", "clear");
    let cleared = apply(&chat, &p, &clear).await.unwrap().0;
    assert_eq!(cleared["status"], "cleared");
    assert!(describe(&chat, Some(&p)).await.get("goal").is_none());
    assert!(apply(&chat, &p, &start).await.is_err());
    assert!(apply(&chat, &p, &resume).await.is_err());
    assert_eq!(apply(&chat, &p, &clear).await.unwrap().0["replayed"], true);
    println!(
        "goal-requests:{}",
        json!([
            start.params,
            paused.params,
            edit.params,
            replacement.params,
            resume.params,
            done.params,
            clear.params
        ])
    );
    println!(
        "goal-outputs:{}",
        json!([pause, edited, replay, replaced, accepted, again, finished, cleared])
    );
}

#[tokio::test]
async fn invalid_intents_cannot_dispatch_text_or_select_a_different_owner() {
    let chat = service();
    let p = principal("a");
    let reader = Principal {
        writer: false,
        ..principal("a")
    };
    let start = begin();
    for actor in [None, Some(&reader)] {
        assert!(chat
            .apply_goal(&start, "a", actor, || Some(()))
            .await
            .is_err());
    }
    for (path, value) in [
        ("/intent/version", json!(2)),
        ("/intent/issuedAtMs", json!(0)),
        ("/intent/kind", json!("session-goal-resume")),
        ("/message", json!(" \t")),
        ("/idempotencyKey", json!("x".repeat(129))),
    ] {
        let mut bad = start.clone();
        *bad.params.pointer_mut(path).unwrap() = value;
        assert!(apply(&chat, &p, &bad).await.is_err(), "{path}");
    }
    for (key, value) in [
        ("deliver", json!(true)),
        ("sessionId", json!("missing")),
        ("agentId", json!("wrong")),
        ("intent", Value::Null),
        ("owner", json!("other")),
        ("attachments", json!([{"payload":"unsupported"}])),
    ] {
        let mut bad = start.clone();
        bad.params[key] = value;
        assert!(apply(&chat, &p, &bad).await.is_err(), "{key}");
    }
    assert!(chat.ledger.lock().await.runs.is_empty());
    assert!(chat
        .rpc
        .sessions
        .entries
        .lock()
        .await
        .values()
        .all(|r| r.goals.is_empty()));
}

#[tokio::test]
async fn a_busy_session_or_reused_turn_never_receives_two_goal_prompts() {
    let chat = service();
    let p = principal("a");
    let start = begin();
    let (_, job) = apply(&chat, &p, &start).await.unwrap();
    let job = job.unwrap();
    let session = &job.session_id;
    let id = derive_id(session, "goal-start");
    let paused = update(session, &id, "pause", "pause");
    apply(&chat, &p, &paused).await.unwrap();
    let resume = update(session, &id, "resume", "resume");
    let (busy, no_job) = apply(&chat, &p, &resume).await.unwrap();
    assert!(no_job.is_none());
    assert_eq!(busy["status"], "updated");
    assert_eq!(busy["goal"]["status"], "active");
    chat.finish(&job, Ok("completed text".into())).await;
    assert!(apply(&chat, &p, &resume).await.unwrap().1.is_none());
    let retry = update(session, &id, "goal-start", "resume");
    assert!(apply(&chat, &p, &retry).await.is_err());
    let mut stale = update(session, &id, "stale", "edit");
    stale.params["sessionId"] = json!("not-current");
    stale.params["objective"] = json!("new request");
    assert!(apply(&chat, &p, &stale).await.is_err());
    assert_eq!(chat.ledger.lock().await.runs.len(), 1);
    assert_eq!(
        describe(&chat, Some(&p)).await["goal"]["objective"],
        "First objective"
    );
}

#[tokio::test(start_paused = true)]
async fn changed_authority_and_missing_writer_capacity_cannot_start_a_goal() {
    let chat = service();
    let p = principal("device");
    let start = begin();
    let (tx, mut rx) = mpsc::channel(1);
    assert!(
        chat.dispatch_goal(&start, "a", Some(&p), &tx, || None::<()>)
            .await
    );
    let Message::Text(error) = rx.recv().await.unwrap() else {
        panic!("expected error")
    };
    let frame: Value = serde_json::from_str(&error).unwrap();
    assert_eq!(frame["ok"], false);
    assert_eq!(frame["error"]["details"]["code"], "GOAL_OPERATION_REJECTED");
    assert!(!error.contains("First objective"));
    tx.try_send(Message::Text("busy".into())).unwrap();
    assert!(
        !chat
            .dispatch_goal(&start, "a", Some(&p), &tx, || Some(()))
            .await
    );
    assert_eq!(rx.recv().await.unwrap(), Message::Text("busy".into()));
    assert!(rx.try_recv().is_err());
    drop(rx);
    assert!(
        !chat
            .dispatch_goal(&start, "a", Some(&p), &tx, || Some(()))
            .await
    );
    assert!(chat.ledger.lock().await.runs.is_empty());
    assert!(chat
        .rpc
        .sessions
        .entries
        .lock()
        .await
        .values()
        .all(|entry| entry.goals.is_empty() && entry.history.is_empty()));
}

#[tokio::test]
async fn disk_reopen_preserves_actor_and_retries_but_reset_removes_the_goal() {
    use crate::gateway::tests::patch_config;
    const KEY: &str = "agent:main:main";
    let root = std::env::temp_dir().join(format!("signed-goals-{}", next_session_id()));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("sessions.json");
    let cfg = json!({"session":{"storePath":path}});
    let p = principal("never-store-the-synthetic-device-key");
    let start = begin();
    let chat = service();
    patch_config(&chat.rpc, cfg.clone()).await;
    let (_, job) = apply(&chat, &p, &start).await.unwrap();
    let job = job.unwrap();
    let id = derive_id(&job.session_id, "goal-start");
    chat.finish(&job, Ok("answer".into())).await;
    let mut pause = update(&job.session_id, &id, "disk-pause", "pause");
    pause.params["note"] = json!("Progress paused");
    apply(&chat, &p, &pause).await.unwrap();
    let disk = std::fs::read_to_string(&path).unwrap();
    assert!(!disk.contains(&p.verified_key_id));
    assert!(!disk.contains("disk-pause"));

    let fresh = service();
    patch_config(&fresh.rpc, cfg.clone()).await;
    let view = describe(&fresh, Some(&p)).await;
    assert_eq!(view["goal"]["status"], "paused");
    assert_eq!(view["goal"]["lastStatusNote"], "Progress paused");
    assert!(describe(&fresh, Some(&principal("other")))
        .await
        .get("goal")
        .is_none());
    assert_eq!(apply(&fresh, &p, &pause).await.unwrap().0["replayed"], true);
    assert!(apply(&fresh, &p, &start).await.is_err());
    assert!(fresh.ledger.lock().await.runs.is_empty());
    fresh.rpc.sessions.reset(KEY, "reset".into()).await;
    let reset = service();
    patch_config(&reset.rpc, cfg).await;
    assert!(describe(&reset, Some(&p)).await.get("goal").is_none());
    assert!(apply(&reset, &p, &pause).await.is_err());
    assert!(!std::fs::read_to_string(&path)
        .unwrap()
        .contains("Progress paused"));
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(&root).unwrap();
}
