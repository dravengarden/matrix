//! Immutable revocation work captured under the account admission lock.
//! Locators retain offline/deleted-session work. They are not dispatch authority
//! or proof that a process stopped, a grant was revoked, or credentials erased.
use super::{ProviderAccountId, grants, logins};
use crate::store::session_marks::agents::Moved;
use anyhow::Result;
use serde::{Deserialize, Serialize};

pub mod account_removals;
pub mod agent_stops;
pub mod browser_revocations;
pub mod busy_machines;
mod completion;
pub mod discovery;
mod grant_admission;
#[cfg(test)]
pub mod grant_tests;
pub mod login_stops;
#[cfg(test)]
mod moved_tests;
mod readiness;
pub mod remote_wipes;
pub(super) mod unknown_agents;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum LocalWipe {
    Wiped { generation: u64 },
    CancelledDiscarded,
}
pub mod stops;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OperationTarget {
    pub operation_id: String,
    pub machine_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SessionTarget {
    pub session_id: String,
    #[serde(default = "legacy_agents", skip_serializing_if = "only_legacy_agent")]
    pub agent_nos: Vec<u32>,
    /// Missing placement must be reconciled; it does not mean no worker exists.
    pub machine_id: Option<String>,
}

impl SessionTarget {
    /// Stands for the agents of a session that nobody can say yet. No agent gets this
    /// number, so its stop is never confirmed. A release that does not know what it means
    /// can still read the plan. It never completes it and keeps the keys, but it removes the
    /// browser profile, as in every revocation there.
    const UNKNOWN: u32 = i32::MAX.unsigned_abs();

    fn unknown(session_id: String) -> Self {
        Self {
            session_id,
            agent_nos: vec![Self::UNKNOWN],
            machine_id: None,
        }
    }

    #[must_use]
    pub fn is_unknown(&self) -> bool {
        self.agent_nos == [Self::UNKNOWN]
    }
}

/// Whoever stops an agent needs its number. The last one stands for those that nobody knows.
pub(in crate::store) fn valid_number(number: i64) -> bool {
    (1..i64::from(i32::MAX)).contains(&number)
}

/// An agent of the account, with its session and its Machine.
pub(super) type AgentRow = (String, Option<String>, i64);

/// The agents of an account by the main Store, for `$1` the owner and `$2` the account.
/// SQLite keeps a number that is too large for an integer as a real one: it is 0 here.
pub(super) const AGENTS_HERE: &str = "SELECT s.id,s.machine_id,CASE WHEN typeof(a.agent_no)='integer' THEN a.agent_no ELSE 0 END FROM sessions s JOIN session_agents a ON a.session_id=s.id WHERE COALESCE(s.owner_user_id,CASE WHEN s.required_policy_schema=1 THEN 'local' END)=$1 AND a.provider_account_id=$2 UNION SELECT s.id,s.machine_id,1 FROM sessions s WHERE COALESCE(s.owner_user_id,CASE WHEN s.required_policy_schema=1 THEN 'local' END)=$1 AND s.provider_account_id=$2 AND NOT EXISTS(SELECT 1 FROM session_agents a WHERE a.session_id=s.id) ORDER BY 1,3";

/// Those that are really here, and those that are in the ledger. An agent counts by its
/// own account, also if its session has another one. The agents of a session are unknown
/// when one that is here has no valid number.
pub(super) fn all_agents(
    mut here: Vec<AgentRow>,
    moved: &mut Moved,
    account: &ProviderAccountId,
) -> Vec<AgentRow> {
    here.retain(|(session, ..)| moved.is_here(session));
    for (session, _, number) in &here {
        if !valid_number(*number) {
            moved.leave_open(session.clone());
        }
    }
    here.retain(|(session, ..)| moved.is_here(session));
    for (session, machine, agent) in moved.of_account(account.as_str()) {
        here.push((session.clone(), machine.clone(), agent.agent_no));
    }
    here
}

fn session_targets(agents: Vec<AgentRow>) -> Vec<SessionTarget> {
    let mut targets = std::collections::BTreeMap::<String, SessionTarget>::new();
    for (session_id, machine_id, agent_no) in agents {
        targets
            .entry(session_id.clone())
            .or_insert_with(|| SessionTarget {
                session_id,
                machine_id,
                agent_nos: Vec::new(),
            })
            .agent_nos
            .push(u32::try_from(agent_no).expect("valid agent number"));
    }
    targets.into_values().collect()
}

fn legacy_agents() -> Vec<u32> {
    vec![1]
}
fn only_legacy_agent(agents: &[u32]) -> bool {
    agents == [1]
}

/// A Machine browser placement of the account; the Machine deletes its
/// profile and hibernates any running instance.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BrowserTarget {
    pub machine_id: String,
    pub instance_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub logins: Vec<OperationTarget>,
    pub grants: Vec<OperationTarget>,
    pub sessions: Vec<SessionTarget>,
    /// Omitted while empty so an older Controller still reads the plan.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub browsers: Vec<BrowserTarget>,
    /// The account held a portable key: its vault and every Machine replica
    /// must be wiped (targets are fixed when the vault is wiped).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub portable_credentials: bool,
}

impl Plan {
    #[must_use]
    pub(super) fn with_portable(mut self, portable_credentials: bool) -> Self {
        self.portable_credentials = portable_credentials;
        self
    }

    pub(super) fn with_unknown(mut self, unknown: impl IntoIterator<Item = String>) -> Self {
        let unknown = unknown.into_iter().map(SessionTarget::unknown);
        self.sessions.extend(unknown);
        self.sort_sessions();
        self
    }

    fn sort_sessions(&mut self) {
        self.sessions
            .sort_by(|a, b| a.session_id.cmp(&b.session_id));
    }

    /// Sessions whose agents could not be read yet, or are about to change. The account is
    /// off, but nothing of it is erased or completed until
    /// [`Store::find_revoked_agents`](crate::store::Store::find_revoked_agents) has them.
    pub fn agents_unknown(&self) -> impl Iterator<Item = &str> {
        let unknown = self.sessions.iter().filter(|target| target.is_unknown());
        unknown.map(|target| target.session_id.as_str())
    }

    #[must_use]
    pub fn has_unknown_agents(&self) -> bool {
        self.agents_unknown().next().is_some()
    }

    pub(super) fn capture(
        account: &ProviderAccountId,
        logins: Vec<(String, String)>,
        grants: Vec<(String, String)>,
        sessions: Vec<AgentRow>,
        browsers: Vec<(String, String)>,
    ) -> Result<Self> {
        let mut plan = Self {
            portable_credentials: false,
            logins: Vec::new(),
            grants: Vec::new(),
            sessions: session_targets(sessions),
            browsers: browsers
                .into_iter()
                .map(|(machine_id, instance_id)| BrowserTarget {
                    machine_id,
                    instance_id,
                })
                .collect(),
        };
        for (operation_id, value) in logins {
            let receipt: logins::Receipt = serde_json::from_str(&value)?;
            anyhow::ensure!(
                &receipt.input.account_id == account,
                "login_account_mismatch"
            );
            // Promotions only record an account-vault commit; they have no
            // temporary login process or home. The original native login and
            // the portable vault's independent wipe remain in the plan.
            if receipt.is_native_promotion() {
                continue;
            }
            plan.logins.push(OperationTarget {
                operation_id,
                machine_id: receipt.input.machine_id,
            });
        }
        for (operation_id, value) in grants {
            let receipt: grants::Receipt = serde_json::from_str(&value)?;
            anyhow::ensure!(&receipt.account_id == account, "grant_account_mismatch");
            anyhow::ensure!(
                receipt.operation_id == operation_id,
                "grant_operation_mismatch"
            );
            plan.grants.push(OperationTarget {
                operation_id,
                machine_id: receipt.machine_id,
            });
        }
        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_retains_grant_history_and_unresolved_placement() {
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let grant = grants::Receipt {
            operation_id: "grant".into(),
            account_id: account.clone(),
            provider_id: "codex".into(),
            machine_id: "offline-machine".into(),
            recipient_fingerprint: "old-enrollment".into(),
            candidate_fingerprint: "candidate".into(),
            identity_fingerprint: "identity".into(),
            expected_generation: 0,
            registry_revision: 1,
            phase: grants::Phase::Cancelled,
        };
        let encoded = serde_json::to_string(&grant).unwrap();
        let plan = Plan::capture(
            &account,
            vec![],
            vec![("grant".into(), encoded.clone())],
            vec![("session".into(), None, 1)],
            vec![("ovh".into(), "b-1".into())],
        )
        .unwrap();
        assert_eq!(
            plan.browsers,
            vec![BrowserTarget {
                machine_id: "ovh".into(),
                instance_id: "b-1".into(),
            }]
        );
        assert_eq!(
            plan.grants,
            vec![OperationTarget {
                operation_id: "grant".into(),
                machine_id: "offline-machine".into(),
            }]
        );
        assert_eq!(
            plan.sessions,
            vec![SessionTarget {
                session_id: "session".into(),
                agent_nos: vec![1],
                machine_id: None
            }]
        );
        assert!(
            Plan::capture(
                &account,
                vec![],
                vec![("wrong".into(), encoded)],
                vec![],
                vec![]
            )
            .is_err()
        );
        assert!(
            Plan::capture(
                &account,
                vec![("login".into(), "broken".into())],
                vec![],
                vec![],
                vec![]
            )
            .is_err()
        );
    }
}

#[cfg(test)]
async fn retired_revocation_fixture(
    url: &str,
    retire_first: bool,
    revoke_now: bool,
) -> (tempfile::TempDir, crate::store::Store, ProviderAccountId) {
    use super::{Change, Mutation, MutationResult};
    let dir = tempfile::tempdir().unwrap();
    let store = crate::store::Store::connect(url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let MutationResult::Applied(created) = store
        .mutate_provider_accounts(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "create",
            &Mutation {
                expected_revision: 0,
                change: Change::Create {
                    provider_id: "claude-code".into(),
                    label: "fixture".into(),
                },
            },
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    let account = created.account_id;
    let mut meta = crate::store::fixtures::session("retired");
    meta.owner_user_id = Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into());
    meta.provider = "claude-code".into();
    meta.provider_account_id = account.clone();
    // The owner FK requires a user row.
    store
        .insert_user(&crate::store::ProductUser {
            id: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            username: "owner".into(),
            password_algo: "argon2id".into(),
            password_hash: "fixture".into(),
            created_at_ms: 0,
            updated_at_ms: 0,
            disabled_at_ms: None,
        })
        .await
        .unwrap();
    store.insert_session(&meta).await.unwrap();
    if retire_first {
        crate::store::fixtures::advance_agent(&store, "retired", 2, "codex", "default", None).await;
    }
    if revoke_now {
        let MutationResult::Applied(_) = store
            .mutate_provider_accounts(
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "revoke",
                &Mutation {
                    expected_revision: created.registry.revision,
                    change: Change::BeginRevocation {
                        id: account.clone(),
                    },
                },
            )
            .await
            .unwrap()
        else {
            panic!()
        };
    }
    (dir, store, account)
}
#[cfg(test)]
#[tokio::test]
async fn switch_back_refuses_retired_target_captured_by_pending_revocation() {
    use crate::store::session_agents::advance::AgentRef;
    let (_dir, store, account) = retired_revocation_fixture("sqlite::memory:", true, true).await;
    let key = crate::session_agent_key::SessionAgentKey::new("retired", 2);
    let from = AgentRef {
        agent_no: 2,
        provider: "codex".into(),
        provider_account_id: "default".into(),
    };
    let to = AgentRef {
        agent_no: 1,
        provider: "claude-code".into(),
        provider_account_id: account.as_str().into(),
    };
    assert!(
        store
            .plan_agent_advance(&key, "switch-back", &from, &to)
            .await
            .unwrap_err()
            .to_string()
            .contains("target account revocation pending")
    );
    assert!(store.pending_agent_advances().await.unwrap().is_empty());
    // Reverse the interleaving: once the target activation is durably planned,
    // a new revocation cannot capture stale retirement evidence: it waits.
    let (_dir, store, account) = retired_revocation_fixture("sqlite::memory:", true, false).await;
    let to = AgentRef {
        provider_account_id: account.as_str().into(),
        ..to
    };
    store
        .plan_agent_advance(&key, "switch-back", &from, &to)
        .await
        .unwrap();
    let outcome = store
        .mutate_provider_accounts(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "revoke",
            &super::Mutation {
                expected_revision: 1,
                change: super::Change::BeginRevocation { id: account },
            },
        )
        .await
        .unwrap();
    let super::MutationResult::Applied(receipt) = outcome else {
        panic!("{outcome:?}")
    };
    let plan = receipt.revocation.unwrap();
    assert_eq!(plan.sessions, [SessionTarget::unknown("retired".into())]);
}

#[cfg(test)]
#[tokio::test]
async fn advance_settles_revocation_that_captured_the_active_agent() {
    let (_dir, store, _account) = retired_revocation_fixture("sqlite::memory:", false, true).await;
    let key = crate::session_agent_key::SessionAgentKey::new("retired", 1);
    assert!(
        store
            .provider_account_agent_stop("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "revoke", &key)
            .await
            .unwrap()
            .is_none()
    );
    crate::store::fixtures::advance_agent(&store, "retired", 2, "codex", "default", None).await;
    assert!(
        store
            .provider_account_agent_stop("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "revoke", &key)
            .await
            .unwrap()
            .unwrap()
            .retired()
    );
}

#[cfg(test)]
async fn begin_revocation_captures_retired_agents_on_the_account_contract(url: &str) {
    let (_dir, store, _account) = retired_revocation_fixture(url, true, true).await;
    let plan = store
        .provider_account_receipt("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "revoke")
        .await
        .unwrap()
        .unwrap()
        .revocation
        .unwrap();
    assert_eq!(plan.sessions[0].session_id, "retired");
    assert_eq!(plan.sessions[0].agent_nos, vec![1]);
    // Legacy agent-one receipt bytes have no new field.
    assert!(
        serde_json::to_value(&plan.sessions[0])
            .unwrap()
            .get("agent_nos")
            .is_none()
    );
}
#[cfg(test)]
async fn retired_agent_target_is_stopped_from_exit_evidence_contract(url: &str) {
    let (_dir, store, _account) = retired_revocation_fixture(url, true, true).await;
    let proof = store
        .provider_account_agent_stop(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "revoke",
            &crate::session_agent_key::SessionAgentKey::new("retired", 1),
        )
        .await
        .unwrap()
        .unwrap();
    assert!(proof.retired());
    let readiness = store
        .provider_revocation_readiness("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "revoke")
        .await
        .unwrap();
    assert!(
        !readiness
            .missing
            .iter()
            .any(|m| m.kind.starts_with("session_"))
    );
}

#[cfg(test)]
#[tokio::test]
async fn begin_revocation_captures_retired_agents_on_the_account() {
    begin_revocation_captures_retired_agents_on_the_account_contract("sqlite::memory:").await;
}

#[cfg(test)]
#[tokio::test]
async fn retired_agent_target_is_stopped_from_exit_evidence() {
    retired_agent_target_is_stopped_from_exit_evidence_contract("sqlite::memory:").await;
}
