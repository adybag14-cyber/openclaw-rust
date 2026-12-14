//! The native helper is neither the JavaScript package updater nor a checkout
//! manager. Keep the upstream unmanaged-install refusal honest: do not report
//! a successful update, schedule a restart, write a sentinel or start a job.
use super::*;

const UNMANAGED: &str = "unmanaged-package-install";

fn skipped() -> Value {
    json!({
        "runId": null,
        "ok": false,
        "code": UNMANAGED,
        "message": "Update this installation with its original installation method.",
        "result": {"status":"skipped", "reason":UNMANAGED},
    })
}

pub(super) fn run(req: &RpcRequestFrame) -> RpcDispatchOutcome {
    let Ok(params) = decode_params::<UpdateRunParams>(&req.params) else {
        return RpcDispatchOutcome::bad_request("invalid update.run params");
    };
    // Keep legacy aliases, but never reflect the supplied note, delivery
    // destination or restart request. An explicit null is not an omission.
    let UpdateRunParams {
        session_key,
        note,
        restart_delay_ms,
        timeout_ms,
    } = params;
    if !req.params.is_object()
        || req
            .params
            .as_object()
            .is_some_and(|p| p.values().any(Value::is_null))
        || timeout_ms == Some(0)
        || timeout_ms
            .into_iter()
            .chain(restart_delay_ms)
            .any(|n| n > 9_007_199_254_740_991)
        || session_key.as_ref().is_some_and(|s| s.len() > 16384)
        || note.as_ref().is_some_and(|s| s.len() > 65536)
    {
        return RpcDispatchOutcome::bad_request("invalid update.run params");
    }
    RpcDispatchOutcome::Handled(skipped())
}

pub(crate) fn handles(name: &str) -> bool {
    normalize(name) == "update.status"
}

fn cached_status(cfg: &Value) -> Option<Value> {
    if !cfg.is_object()
        || cfg.pointer("/agents/ownership").is_some()
        || cfg.pointer("/gateway/roles/definitions").is_some()
    {
        return None;
    }
    let mut response = json!({"sentinel":null,"updateAvailable":null});
    // The local helper has no managed install or background update checker.
    // Report an effective stream only if it was explicitly selected.
    if let Some(update) = cfg.get("update") {
        if let Some(value) = update.as_object()?.get("channel") {
            let channel = value.as_str()?.trim().to_ascii_lowercase();
            if !matches!(
                channel.as_str(),
                "stable" | "extended-stable" | "beta" | "dev"
            ) {
                return None;
            }
            response["effectiveChannel"] = Value::String(channel);
        }
    }
    Some(response)
}

impl RpcDispatcher {
    pub(crate) async fn update_status<T>(
        &self,
        req: &RpcRequestFrame,
        principal: Option<&session_feedback::Principal>,
        authority: impl FnOnce() -> Option<T>,
    ) -> RpcDispatchOutcome {
        let unavailable =
            || RpcDispatchOutcome::internal_error("local update status not available");
        if !handles(&req.method)
            || !principal.is_some_and(|p| p.admin && tool_usage::hex64(&p.verified_key_id))
        {
            return unavailable();
        }
        let Some(params) = req.params.as_object() else {
            return RpcDispatchOutcome::bad_request("invalid update.status params");
        };
        if params.keys().any(|key| key != "refreshCheckout")
            || params
                .get("refreshCheckout")
                .is_some_and(|v| !v.is_boolean())
        {
            return RpcDispatchOutcome::bad_request("invalid update.status params");
        }
        if params.get("refreshCheckout") == Some(&Value::Bool(true)) {
            return unavailable();
        }
        let lock = self.config.state.lock().await;
        let Some(status) = cached_status(&lock.config) else {
            return unavailable();
        };
        let Some(_authority) = authority() else {
            return unavailable();
        };
        RpcDispatchOutcome::Handled(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_claim_restart_and_never_echo_delivery_details() {
        for params in [
            json!({}),
            json!({"sessionKey":"PRIVATE","note":"PRIVATE","restartDelayMs":0,"timeoutMs":1}),
            json!({"session_key":"PRIVATE","note":"PRIVATE","restart_delay_ms":200,"timeout_ms":1000}),
        ] {
            let req = RpcRequestFrame {
                id: "unmanaged".into(),
                method: "update.run".into(),
                params,
            };
            let RpcDispatchOutcome::Handled(value) = run(&req) else {
                panic!("expected an unmanaged refusal")
            };
            assert_eq!(value.get("runId"), Some(&Value::Null));
            assert_eq!(value.get("ok"), Some(&json!(false)));
            assert_eq!(value["result"]["status"], "skipped");
            assert_eq!(value["result"]["reason"], "unmanaged-package-install");
            assert!(!value.to_string().contains("PRIVATE"));
            assert!(value.get("restart").is_none());
            assert!(value.get("sentinel").is_none());
            assert!(value.get("handoff").is_none());
        }
    }

    #[test]
    fn reject_ambiguous_or_unsupported_update_requests() {
        for params in [
            Value::Null,
            json!({"timeoutMs":0}),
            json!({"restartDelayMs":-1}),
            json!({"timeout_ms":null}),
            json!({"timeout_ms":2,"timeoutMs":1}),
            json!({"other":true}),
            json!({"note":0}),
            json!({"target":{"kind":"git"}}),
            json!({"checkout":{"packageRoot":"PRIVATE"}}),
            json!({"timeoutMs":9007199254740992_u64}),
        ] {
            let req = RpcRequestFrame {
                id: "invalid".into(),
                method: "update.run".into(),
                params,
            };
            assert!(matches!(
                run(&req),
                RpcDispatchOutcome::Error { code: 400, .. }
            ));
        }
    }

    #[test]
    fn cached_status_exposes_only_configured_streams() {
        let blank = json!({"sentinel":null,"updateAvailable":null});
        let valid = ["stable", "exTended-Stable", "  BETA", "dev "];
        let mut cases = vec![];
        for value in valid {
            let status = cached_status(
                &json!({"update":{"channel":value,"private":"PRIVATE"},"secret":"PRIVATE"}),
            )
            .unwrap();
            assert_eq!(
                status,
                json!({"sentinel":null,"updateAvailable":null,
                "effectiveChannel":value.trim().to_ascii_lowercase()})
            );
            cases.push(json!({"channel":value,"result":status}));
        }
        for cfg in [json!({}), json!({"update":{}})] {
            assert_eq!(cached_status(&cfg), Some(blank.clone()));
        }
        for cfg in [
            json!({"update":null}),
            json!({"update":{"channel":42}}),
            json!({"update":{"channel":"garbage"}}),
            json!({"agents":{"ownership":{}}}),
            json!({"gateway":{"roles":{"definitions":[]}}}),
        ] {
            assert_eq!(cached_status(&cfg), None);
        }
        let mut samples = vec![blank.clone()];
        samples.extend(cases.iter().map(|case| case["result"].clone()));
        println!("local-update-status-fixture:{}", json!(samples));
        println!(
            "LOCAL_UPDATE_CASES={}",
            json!({"refusal":skipped(),"empty":blank,"cases":cases})
        );
    }

    #[tokio::test]
    async fn cache_view_requires_live_signed_admin_and_never_takes_checkout_updates() {
        let rpc = RpcDispatcher::new();
        let signed = session_feedback::Principal {
            verified_key_id: "4".repeat(64),
            admin: true,
            writer: false,
        };
        let read = session_feedback::Principal {
            verified_key_id: "5".repeat(64),
            admin: false,
            writer: true,
        };
        let malformed = session_feedback::Principal {
            verified_key_id: "invalid".to_owned(),
            admin: true,
            writer: false,
        };
        let mut req = RpcRequestFrame {
            id: "view".into(),
            method: "update.status".into(),
            params: json!({}),
        };
        assert!(matches!(
            rpc.handle_request(&req).await,
            RpcDispatchOutcome::Error { .. }
        ));
        for actor in [None, Some(&malformed), Some(&read)] {
            assert!(matches!(
                rpc.update_status(&req, actor, || Some(())).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
        assert!(matches!(
            rpc.update_status(&req, Some(&signed), || None::<()>).await,
            RpcDispatchOutcome::Error { .. }
        ));
        for params in [
            Value::Null,
            json!({"refreshCheckout":true}),
            json!({"refreshCheckout":null}),
            json!({"refreshCheckout":1}),
            json!({"location":"PRIVATE"}),
        ] {
            req.params = params;
            assert!(matches!(
                rpc.update_status(&req, Some(&signed), || Some(())).await,
                RpcDispatchOutcome::Error { .. }
            ));
        }
        req.params = json!({"refreshCheckout":false});
        let RpcDispatchOutcome::Handled(data) =
            rpc.update_status(&req, Some(&signed), || Some(())).await
        else {
            panic!("signed admin should read local status")
        };
        assert_eq!(data, json!({"sentinel":null,"updateAvailable":null}));
    }
}
