//! Validate optional upstream Ed25519 proofs in addition to, never instead
//! of, the configured shared secret. No pairing, persistent device grants or
//! issuance of trusted device tokens takes place in this transport.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

const ERROR: &str = "invalid gateway device proof";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Proof {
    id: String,
    public_key: String,
    signature: String,
    signed_at: u64,
    nonce: String,
}

fn metadata(input: Option<&Value>) -> Result<String, &'static str> {
    let Some(value) = input else {
        return Ok(String::new());
    };
    let text = value.as_str().ok_or(ERROR)?.trim();
    if text.is_empty() || text.contains('|') || text.len() > 256 {
        return Err(ERROR);
    }
    Ok(text.to_ascii_lowercase())
}

pub fn verify(params: &Value, nonce: &str, now: u64) -> Result<(), &'static str> {
    let d: Proof = serde_json::from_value(params["device"].clone()).map_err(|_| ERROR)?;
    if nonce.is_empty()
        || d.nonce != nonce
        || d.signed_at.abs_diff(now) > 120_000
        || d.public_key.len() != 43
        || d.signature.len() != 86
        || d.id.len() != 64
    {
        return Err(ERROR);
    }
    let key = B64.decode(d.public_key).map_err(|_| ERROR)?;
    let signature = B64.decode(d.signature).map_err(|_| ERROR)?;
    if format!("{:x}", Sha256::digest(&key)) != d.id {
        return Err(ERROR);
    }
    let client = &params["client"];
    let platform = metadata(client.get("platform"))?;
    let family = metadata(client.get("deviceFamily"))?;
    // Scope order is signed, so verify before deduplication.
    let scopes = params["scopes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| v.as_str().ok_or(ERROR))
        .collect::<Result<Vec<_>, _>>()?
        .join(",");
    let token = params["auth"]["token"].as_str().unwrap_or_default();
    let payload = format!(
        "v3|{}|{}|{}|operator|{}|{}|{}|{}|{}|{}",
        d.id,
        client["id"].as_str().ok_or(ERROR)?,
        client["mode"].as_str().ok_or(ERROR)?,
        scopes,
        d.signed_at,
        token,
        nonce,
        platform,
        family
    );
    UnparsedPublicKey::new(&ED25519, &key)
        .verify(payload.as_bytes(), &signature)
        .map_err(|_| ERROR)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;

    #[test]
    fn proof_is_bound_to_clock_connection_client_scope_token_and_platform() {
        let signer = Ed25519KeyPair::from_seed_unchecked(&[11; 32]).unwrap();
        let key = signer.public_key().as_ref();
        let device = format!("{:x}", Sha256::digest(key));
        let signed = format!(
            "v3|{device}|cli|cli|operator|operator.read|200000|sample|random-test|linux|desktop"
        );
        let mut params = json!({"client":{"id":"cli","mode":"cli","platform":"Linux","deviceFamily":"DESKTOP"},
            "scopes":["operator.read"],"auth":{"token":"sample"},
            "device":{"id":device,"publicKey":B64.encode(key),
                "signature":B64.encode(signer.sign(signed.as_bytes()).as_ref()),
                "nonce":"random-test", "signedAt":200000}});
        assert!(verify(&params, "random-test", 200000).is_ok());
        assert!(verify(&params, "other", 200000).is_err());
        assert!(verify(&params, "random-test", 320001).is_err());
        assert!(verify(&params, "random-test", 79999).is_err());
        for (path, new) in [
            ("/client/id", "gateway-client"),
            ("/scopes/0", "operator.admin"),
            ("/client/platform", "ios"),
            ("/auth/token", "other"),
            ("/device/id", "other"),
        ] {
            let mut changed = params.clone();
            *changed.pointer_mut(path).unwrap() = json!(new);
            assert!(verify(&changed, "random-test", 200000).is_err());
        }
        params["device"]["signature"] = json!(B64.encode([0; 64]));
        assert!(verify(&params, "random-test", 200000).is_err());
    }
}
