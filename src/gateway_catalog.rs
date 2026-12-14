//! Offline snapshot of the upstream core registry. A name match does not imply
//! that runtime plugins, side effects, payloads or transports are equivalent.
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::BTreeSet, sync::LazyLock};

use crate::gateway::supported_rpc_methods;

type Row = (String, Option<String>, String, String, bool);
#[derive(Deserialize)]
struct Catalog {
    revision: String,
    protocol: u32,
    methods: Vec<Row>,
}

static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../parity/manifest/upstream-gateway.json"))
        .expect("invalid embedded upstream registry")
});

pub const PROTOCOL: u32 = 4;

pub fn compatibility() -> Value {
    let supported: BTreeSet<_> = supported_rpc_methods().iter().copied().collect();
    let core: BTreeSet<_> = CATALOG.methods.iter().map(|r| r.0.as_str()).collect();
    let public: BTreeSet<_> = CATALOG
        .methods
        .iter()
        .filter(|r| r.4)
        .map(|r| r.0.as_str())
        .collect();
    let missing: Vec<_> = core.difference(&supported).copied().collect();
    let local: Vec<_> = supported.difference(&core).copied().collect();
    let matches = core.intersection(&supported).count();
    json!({
        "revision": CATALOG.revision,
        "upstreamProtocol": CATALOG.protocol,
        "scope": "exact names only; excludes runtime plugin additions",
        "rustMethods": supported.len(),
        "coreMethods": core.len(),
        "advertisedMethods": public.len(),
        "matchedCoreNames": matches,
        "matchedAdvertisedNames": public.intersection(&supported).count(),
        "missingCoreNames": missing,
        "rustOnlyNames": local
    })
}

/// The baseline role guard remains authoritative. This metadata can narrow
/// access for a modern client but can never turn a denied call into a grant.
pub fn policy(name: &str) -> Option<(&'static str, bool)> {
    CATALOG
        .methods
        .iter()
        .find(|r| r.0.eq_ignore_ascii_case(name))
        .map(|r| (r.2.as_str(), r.4))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_registry_is_complete_unique_and_separates_hidden_routes() {
        let data = compatibility();
        assert_eq!(data["upstreamProtocol"], PROTOCOL);
        assert_eq!(data["coreMethods"], 587);
        assert_eq!(data["advertisedMethods"], 560);
        assert!(data["matchedCoreNames"].as_u64().unwrap() >= 100);
        assert_eq!(CATALOG.revision.len(), 40);
        let names: BTreeSet<_> = CATALOG
            .methods
            .iter()
            .map(|r| r.0.to_ascii_lowercase())
            .collect();
        assert_eq!(names.len(), CATALOG.methods.len());
        let local_names: BTreeSet<_> = supported_rpc_methods()
            .iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();
        assert_eq!(local_names.len(), supported_rpc_methods().len());
        assert_eq!(policy("sessions.get"), Some(("operator.read", false)));
        assert_eq!(policy("chat.SEND"), Some(("operator.write", true)));
        assert_eq!(
            policy("sessions.trajectoryArchive.ack"),
            Some(("operator.admin", true))
        );
        assert_eq!(policy("edge.router.plan"), None);
    }
}
