//! Shared-secret operator/client subset of OpenClaw v4. HTTP RPC and the
//! unversioned local bridge retain their original response envelopes.
use crate::gateway_catalog::PROTOCOL;
use crate::protocol::{rpc_error_response_frame, rpc_success_response_frame};
use serde_json::{json, Value};

#[derive(Debug, PartialEq, Eq, Copy, Clone)]
pub enum Wire {
    Legacy,
    V4,
}

impl Wire {
    pub fn requested(params: &Value) -> Self {
        if params.get("minProtocol").is_some() || params.get("maxProtocol").is_some() {
            Self::V4
        } else {
            Self::Legacy
        }
    }

    pub fn check_connect(self, params: &Value) -> Result<(), &'static str> {
        if self == Self::Legacy {
            return Ok(());
        }
        let version = u64::from(PROTOCOL);
        match (
            params["minProtocol"].as_u64(),
            params["maxProtocol"].as_u64(),
        ) {
            (Some(min), Some(max)) if min >= 1 && min <= version && max >= version => {}
            _ => return Err("protocol mismatch: expected protocol 4"),
        }
        let client = &params["client"];
        for key in ["id", "mode", "version", "platform"] {
            if client[key].as_str().map(str::trim).unwrap_or("").is_empty() {
                return Err("incomplete gateway client identity");
            }
        }
        if !matches!(
            client["mode"].as_str(),
            Some("cli" | "backend" | "probe" | "ui" | "webchat" | "test")
        ) || !matches!(
            client["id"].as_str(),
            Some(
                "webchat-ui"
                    | "openclaw-control-ui"
                    | "openclaw-browser-copilot"
                    | "openclaw-tui"
                    | "webchat"
                    | "cli"
                    | "gateway-client"
                    | "openclaw-macos"
                    | "openclaw-linux"
                    | "openclaw-ios"
                    | "openclaw-watchos"
                    | "openclaw-android"
                    | "test"
                    | "fingerprint"
                    | "openclaw-probe"
            )
        ) || params.get("role").is_some_and(|role| role != "operator")
        {
            return Err("unsupported gateway client or role");
        }
        if ["workerRuns", "modelCatalog", "computerUse"]
            .iter()
            .any(|k| params.get(k).is_some())
            || params.get("device").is_some_and(|d| {
                !d.is_object()
                    || !["id", "publicKey", "signature", "signedAt", "nonce"]
                        .iter()
                        .all(|k| d.get(k).is_some())
            })
            || params.get("auth").is_some_and(|v| {
                !v.as_object().is_some_and(|auth| {
                    auth.iter().all(|(k, value)| {
                        matches!(k.as_str(), "token" | "password") && value.is_string()
                    })
                })
            })
        {
            return Err("unsupported gateway identity or capability");
        }
        if params.get("scopes").is_some_and(|v| {
            !v.as_array().is_some_and(|a| {
                a.iter().all(|s| {
                    matches!(
                        s.as_str(),
                        Some(
                            "operator.admin"
                                | "operator.read"
                                | "operator.write"
                                | "operator.approvals"
                                | "operator.pairing"
                                | "operator.talk"
                                | "operator.cron"
                                | "operator.questions"
                                | "operator.sessions.read"
                                | "operator.sessions.write"
                        )
                    )
                })
            })
        }) {
            return Err("invalid operator scopes");
        }
        Ok(())
    }

    pub fn check_request(self, frame: &Value) -> Result<(), &'static str> {
        if self == Self::Legacy {
            return Ok(());
        }
        if frame["type"] != "req"
            || !["id", "method"]
                .iter()
                .all(|k| frame[k].as_str().is_some_and(|s| !s.trim().is_empty()))
            || frame
                .get("traceparent")
                .is_some_and(|v| v.as_str().is_none_or(|s| s.len() > 128))
        {
            return Err("invalid request frame");
        }
        // Never drop a caller's profile guard or route it to a different user.
        if frame.get("expectedProfileId").is_some() {
            return Err("profile binding is not supported");
        }
        if frame.as_object().is_some_and(|obj| {
            obj.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "id" | "type" | "method" | "params" | "traceparent"
                )
            })
        }) {
            return Err("unsupported request field");
        }
        Ok(())
    }

    pub fn success(self, id: &str, value: Value) -> Value {
        match self {
            Self::Legacy => rpc_success_response_frame(id, value),
            Self::V4 => json!({"type":"res","id":id,"ok":true,"payload":value}),
        }
    }

    pub fn error(self, id: &str, status: i64, message: &str, details: Option<Value>) -> Value {
        if self == Self::Legacy {
            return rpc_error_response_frame(id, status, message, details);
        }
        let code = match status {
            429 | 500.. => "UNAVAILABLE",
            _ => "INVALID_REQUEST",
        };
        let mut error = json!({"code":code,"message":message});
        if let Some(details) = details {
            error["details"] = details;
        }
        if matches!(status, 429 | 502 | 503 | 504) {
            error["retryable"] = json!(true);
        }
        json!({"type":"res","id":id,"ok":false,"error":error})
    }
}

pub fn cli_connect(id: &str, token: Option<&str>, password: Option<&str>) -> Value {
    let mut frame = json!({
        "type":"req", "id":id, "method":"connect",
        "params":{
            "minProtocol":PROTOCOL, "maxProtocol":PROTOCOL,
            "role":"operator", "scopes":["operator.admin"],
            "client":{
                "id":"cli", "displayName":"OpenClaw Rust", "version":env!("CARGO_PKG_VERSION"),
                "platform":std::env::consts::OS, "mode":"cli"
            }
        }
    });
    for (name, value) in [("token", token), ("password", password)] {
        if let Some(secret) = value.map(str::trim).filter(|s| !s.is_empty()) {
            frame["params"]["auth"][name] = json!(secret);
        }
    }
    frame
}

pub fn check_hello(frame: &Value) -> Result<(), &'static str> {
    match frame["type"].as_str() {
        Some("res")
            if frame["payload"]["type"] == "hello-ok"
                && frame["payload"]["protocol"] == PROTOCOL
                && frame["payload"]["auth"]["role"] == "operator" =>
        {
            Ok(())
        }
        Some("resp")
            if frame["result"]["type"] == "hello-ok" && frame["result"]["protocol"] == 1 =>
        {
            Ok(())
        }
        _ => Err("gateway did not negotiate a supported protocol"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unversioned_connect_can_use_legacy() {
        assert_eq!(Wire::requested(&json!({})), Wire::Legacy);
        for (min, max) in [(0, 4), (1, 3), (5, 9), (4, 3)] {
            let p = json!({"minProtocol":min, "maxProtocol":max});
            assert_eq!(Wire::requested(&p), Wire::V4);
            assert!(Wire::V4.check_connect(&p).is_err());
        }
        let mut request = cli_connect("cli-fixture", Some("  test  "), None);
        assert_eq!(request["params"]["auth"], json!({"token":"test"}));
        assert!(Wire::V4.check_connect(&request["params"]).is_ok());
        request["params"]["minProtocol"] = json!(3);
        request["params"]["maxProtocol"] = json!(5);
        assert!(Wire::V4.check_connect(&request["params"]).is_ok());
        for field in ["minProtocol", "maxProtocol", "client"] {
            let mut params = request["params"].clone();
            params.as_object_mut().unwrap().remove(field);
            assert!(Wire::V4.check_connect(&params).is_err());
        }
        request["params"]["device"] = json!({"id":"unverified-device"});
        assert!(Wire::V4.check_connect(&request["params"]).is_err());
        request["expectedProfileId"] = json!("other");
        assert!(Wire::V4.check_request(&request).is_err());
    }

    #[test]
    fn reply_dialects_do_not_leak_into_each_other() {
        assert_eq!(
            Wire::V4.success("id", json!(12)),
            json!({"type":"res","id":"id","ok":true,"payload":12})
        );
        assert_eq!(
            Wire::Legacy.success("id", json!(12)),
            json!({"type":"resp","id":"id","ok":true,"result":12})
        );
        let busy = Wire::V4.error("id", 503, "busy", Some(json!({"limit":1})));
        assert_eq!(
            busy["error"],
            json!({"code":"UNAVAILABLE","message":"busy","retryable":true,"details":{"limit":1}})
        );
        let bad = Wire::V4.error("id", 403, "missing scope", None);
        assert_eq!(
            bad["error"],
            json!({"code":"INVALID_REQUEST","message":"missing scope"})
        );
        assert!(check_hello(&Wire::V4.success(
            "id",
            json!({"type":"hello-ok","protocol":3,"auth":{"role":"operator"}})
        ))
        .is_err());
    }
}
