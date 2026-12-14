//! A signed connection can inspect its own locally admitted turns.
//! The stamp originates at acceptance, never from chat text or an RPC.
//! It proves only that this gateway admitted a turn. No identity-aware
//! policy, human identity, delegated right or tool approval is inferred.
use super::*;

pub(super) struct Admission {
    domain: String,
    context: String,
    execution: String,
}

fn reference(purpose: &str, owner: &str, sequence: u64) -> String {
    let mut h = Sha256::new();
    h.update(b"local-inspection:v1:");
    h.update(purpose.as_bytes());
    h.update([0]);
    h.update(owner.as_bytes());
    h.update(sequence.to_be_bytes());
    format!("local-{purpose}-{:x}", h.finalize())
}

impl Admission {
    pub(super) fn register(owner: &str, sequence: u64) -> Self {
        Self {
            domain: reference("scope", owner, 0),
            context: reference("context", owner, sequence),
            execution: reference("execution", owner, sequence),
        }
    }

    #[cfg(test)]
    pub(super) fn execution_id(&self) -> &str {
        &self.execution
    }

    fn report(&self, run_id: &str, at: u64) -> Value {
        // "verified" is the origin of the displayed admission row. It is
        // not an authorization receipt. References are connection pseudonyms;
        // no account, profile, host or cross-connection identity is exported.
        let missing = [
            "agent.definition.revision",
            "invoker.principal",
            "runtime.instance",
            "trust.domain",
        ];
        let context = json!({
            "schemaVersion":1,"contextId":self.context,"executionId":self.execution,
            "runId":run_id,"createdAt":at,
            "trustDomain":{"kind":"gateway-cell","domainRef":self.domain,"state":"unknown"},
            "invoker":{"state":"unknown"},
            "ingress":{"kind":"gateway-client","boundary":"local-chat","state":"present"},
            "agentPrincipal":{"kind":"agent","domainRef":self.domain,"principalRef":DEFAULT_AGENT_ID},
            "agentDefinition":{"definitionRef":DEFAULT_AGENT_ID,"state":"unknown"},
            "runtimeInstance":{"runtimeRef":"local-gateway","kind":"gateway","state":"unknown"},
            "applicableGrants":[],"assurance":[],
            "coverageState":"unattributed","missingEvidence":missing
        });
        let display = json!({
            "schemaVersion":1,"selectorId":format!("{}:admission",self.context),"occurredAt":at,
            "action":{"family":"run","operation":"admission",
                "summary":"Run admission was recorded without an identity-aware policy or grant decision."},
            "decision":{"outcome":"not-applicable","reasonCode":"run_admission_identity_not_evaluated"},
            "enforcement":{"coverageState":"unattributed","policyCount":0,"grantCount":0,"contextFieldsUsed":[]},
            "provenance":{"state":"verified","producer":"run-admission"},
            "missingEvidence":missing,
            "remediation":[{"code":"no_identity_enforcement_claimed",
                "text":"Treat this receipt as attribution only; it does not prove authorization."}]
        });
        json!({
            "schemaVersion":1,"run":{"runId":run_id,"executionId":self.execution,"status":"known"},
            "identity":{"state":"present","context":context},
            "decisionDisplays":[display],
            "coverage":{"state":"unattributed","missingEvidence":missing}
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Parameters {
    run_id: Option<String>,
    execution_id: Option<String>,
    execution_limit: Option<u64>,
    decision_limit: Option<u64>,
}

pub(super) enum Lookup {
    Run(String),
    Execution(String),
}
fn reference_ok(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|suffix| {
        suffix.len() == 64
            && suffix
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

impl Lookup {
    pub(super) fn decode(req: &RpcRequestFrame) -> ResultPage<Self> {
        let p: Parameters = session_ops::parse(req)?;
        if p.execution_limit.is_some_and(|n| !(1..=50).contains(&n))
            || p.decision_limit.is_some_and(|n| !(1..=100).contains(&n))
        {
            return Err(invalid());
        }
        // Only one admission per run. A local page never issues cursors.
        match (p.run_id, p.execution_id) {
            (Some(id), None) if reference_ok(&id, "local-") => Ok(Self::Run(id)),
            (None, Some(id))
                if p.execution_limit.is_none() && reference_ok(&id, "local-execution-") =>
            {
                Ok(Self::Execution(id))
            }
            _ => Err(invalid()),
        }
    }

    fn missing(&self) -> Value {
        let (run,why,missing,code,text)=match self {
            Self::Run(id) => (
                json!({"runId":id,"status":"unknown"}),"run_not_found",json!(["run.record","identity.context"]),
                "verify_run_id","Verify the run id; absence of best-effort audit activity is not proof of no run."
            ),
            Self::Execution(id) => (
                json!({"executionId":id,"status":"unknown"}),"execution_not_found",json!(["identity.context"]),
                "verify_execution_id","Verify the exact execution id; absence of best-effort identity evidence is not proof that no run occurred."
            )
        };
        json!({
            "schemaVersion":1,"run":run,
            "identity":{"state":"unknown","reasonCode":why,"missingEvidence":missing,
                "remediation":[{"code":code,"text":text}]},
            "decisionDisplays":[],"coverage":{"state":"unknown","missingEvidence":missing}
        })
    }

    pub(super) fn at(
        &self,
        owner: &str,
        ledger: &Ledger,
        store: &str,
        rows: &HashMap<String, SessionEntry>,
        now: u64,
    ) -> ResultPage<Value> {
        let boundary = read_boundary(owner, ledger, store)?;
        let oldest = now.saturating_sub(RETAIN);
        let mut found = None;
        for run in ledger.runs.values() {
            let Some(mark) = visible(run, owner, &boundary, rows) else {
                continue;
            };
            if !(oldest..=now.min(MAX_SAFE)).contains(&mark.start.at) {
                continue;
            }
            let id = opaque(owner, mark.start.sequence);
            let selected = match self {
                Self::Run(key) => *key == id,
                Self::Execution(key) => *key == mark.admission.execution,
            };
            if selected {
                if found.is_some() {
                    return Err(unavailable());
                }
                found = Some(mark.admission.report(&id, mark.start.at));
            }
        }
        Ok(found.unwrap_or_else(|| self.missing()))
    }
}
