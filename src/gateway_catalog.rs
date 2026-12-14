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

// These registered names have no working operation upstream. v4 clients get
// the same migration error, not a success, alias, or fallback action. Keep
// them out of SUPPORTED_RPC_METHODS and the feature overlap numerator.
pub(crate) const RETIRED: &[&str] = &[
    "skills.curator.status",
    "skills.curator.pin",
    "skills.curator.unpin",
    "skills.curator.restore",
    "skills.proposals.list",
    "skills.proposals.inspect",
    "skills.proposals.historyStatus",
    "skills.proposals.historyScan",
    "skills.proposals.create",
    "skills.proposals.update",
    "skills.proposals.revise",
    "skills.proposals.requestRevision",
    "skills.proposals.apply",
    "skills.proposals.reject",
    "skills.proposals.quarantine",
    "skills.proposals.events.list",
    "skills.proposals.evaluate",
];

/// Client-visible strings from the pinned upstream skills-retired.ts. The
/// Workshop migration guidance concerns OpenClaw, not a Rust Workshop API.
pub(crate) fn retirement(name: &str) -> Option<&'static str> {
    let registered = RETIRED.iter().find(|r| r.eq_ignore_ascii_case(name))?;
    if registered.starts_with("skills.curator.") {
        Some(concat!(
            "Skill curator methods are retired. Use skills.workshop.list for Workshop skills, ",
            "usage, and saved versions, and skills.workshop.archive/restore to change them ",
            "(CLI: openclaw skills workshop ...)."
        ))
    } else {
        Some(concat!(
            "Skill Workshop proposals are retired. Workshop changes apply immediately and are ",
            "undoable: use skills.workshop.list/changes/read/archive/restore ",
            "(CLI: openclaw skills workshop ...)."
        ))
    }
}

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
        "retirementReplies": {
            "names": RETIRED,
            "remainingOtherNames": missing.iter().filter(|n| retirement(n).is_none()).count(),
        },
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
    fn migration_responses_are_not_working_methods() {
        let replies: BTreeSet<_> = RETIRED.iter().copied().collect();
        assert_eq!(replies.len(), 17);
        assert_eq!(RETIRED.len(), 17);
        let data = compatibility();
        let missing = data["missingCoreNames"].as_array().unwrap();
        for name in replies {
            assert!(!supported_rpc_methods().contains(&name));
            assert!(missing.contains(&json!(name)));
            assert!(retirement(name).unwrap().contains("retired"));
            assert_eq!(retirement(name), retirement(&name.to_ascii_lowercase()));
            assert!(matches!(
                policy(name),
                Some(("operator.read" | "operator.admin", true))
            ));
        }
        assert_eq!(data["retirementReplies"]["names"], json!(RETIRED));
        assert_eq!(
            data["retirementReplies"]["remainingOtherNames"],
            missing.len() - 17
        );
        for name in [
            "skills.proposals",
            "skills.curator.get",
            "skills.proposals.listExtra",
            "skills.library.list",
        ] {
            assert_eq!(retirement(name), None);
        }
    }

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
