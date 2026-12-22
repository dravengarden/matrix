//! The one-way import of the rows an earlier release kept. It leaves them as
//! they are. An automation that has an actor is never imported again, so the
//! import can be repeated after a crash.
use std::collections::BTreeMap;

use anyhow::{Context as _, Result};
use serde_json::{Value, json};

use super::stage::without_text;
use super::{ActorState, Challenge, Fence, INDEX, Ledger, Receipt, RevisionBody, RunBody};
use crate::store::automations::{LegacyAutomation, OperationReceiptRecord};

const MAX_ENDED_RUNS: usize = 100;
const MAX_RECEIPTS: usize = 100;

/// The automation an operation was about, and what the Pack would remember.
fn receipt(row: OperationReceiptRecord) -> Result<Option<(String, Receipt)>> {
    let mut response: Value = serde_json::from_str(&row.response_json)?;
    let (automation, value) = match row.action.as_str() {
        "stage" => (
            response["automation"]["id"].take(),
            json!({"revision_id": response["revision"]["id"]}),
        ),
        "pause" => (response["id"].take(), Value::Null),
        "run_now" => {
            let run = response["run"].take();
            response["run_id"] = run["id"].clone();
            if let Some(fields) = response.as_object_mut() {
                fields.remove("run");
            }
            (run["automation_id"].clone(), response)
        }
        _ => return Ok(None),
    };
    let Some(automation) = automation.as_str() else {
        return Ok(None);
    };
    let receipt = Receipt {
        operation_id: row.operation_id,
        action: row.action,
        request_hash: row.request_hash,
        value,
        created_at_ms: row.created_at_ms,
    };
    Ok(Some((automation.to_owned(), receipt)))
}

impl Ledger {
    pub(super) async fn import(&self) -> Result<()> {
        let mut receipts = BTreeMap::<String, BTreeMap<String, Vec<Receipt>>>::new();
        for legacy in self.store.legacy_automations().await? {
            let (id, owner) = (&legacy.automation.id, &legacy.automation.owner_user_id);
            if self.state(id).await?.is_some() {
                continue;
            }
            if !receipts.contains_key(owner) {
                let mut found = BTreeMap::<_, Vec<_>>::new();
                for row in self.store.legacy_automation_receipts(owner).await? {
                    if let Some((automation, receipt)) = receipt(row)? {
                        found.entry(automation).or_default().push(receipt);
                    }
                }
                receipts.insert(owner.clone(), found);
            }
            let mine = receipts.get_mut(owner).and_then(|found| found.remove(id));
            let id = id.clone();
            self.import_one(legacy, mine.unwrap_or_default())
                .await
                .with_context(|| format!("import automation {id}"))?;
        }
        Ok(())
    }

    /// The state comes last: without it, the next start imports all again.
    async fn import_one(&self, legacy: LegacyAutomation, receipts: Vec<Receipt>) -> Result<()> {
        let id = legacy.automation.id.clone();
        let mut revisions = Vec::new();
        for (revision, binding) in legacy.revisions {
            revisions.push(without_text(&revision)?);
            let body = RevisionBody {
                canonical_config_json: revision.canonical_config_json,
                prompt_text: revision.prompt_text,
                context_files_json: revision.context_files_json,
                pinned_files_json: revision.pinned_files_json,
                binding,
            };
            self.put_body(&revision.id, body).await?;
        }
        let mut runs = legacy.runs;
        for run in &mut runs {
            let body = RunBody {
                summary_md: run.summary_md.take(),
                outcome_json: run.outcome_json.take(),
                artifacts_json: run.artifacts_json.take(),
                usage_json: run.usage_json.take(),
                run: None,
            };
            let ended = run.state.is_terminal().then(|| run.clone());
            self.put_body(&run.id, RunBody { run: ended, ..body })
                .await?;
        }
        let ended = runs.iter().filter(|run| run.state.is_terminal()).count();
        let mut extra = ended.saturating_sub(MAX_ENDED_RUNS);
        runs.retain(|run| {
            let drop = extra > 0 && run.state.is_terminal();
            extra -= usize::from(drop);
            !drop
        });
        let challenges = legacy.challenges.into_iter();
        let fences = legacy.fences.into_iter();
        let state = ActorState {
            automation: legacy.automation,
            revisions: Vec::new(),
            runs,
            challenges: challenges
                .map(|(record, token_sha256)| Challenge {
                    record,
                    token_sha256,
                })
                .collect(),
            fences: fences
                .map(|fence| Fence {
                    run_id: fence.run_id,
                    machine_id: fence.machine_id,
                    created_at_ms: fence.created_at_ms,
                    updated_at_ms: fence.updated_at_ms,
                })
                .collect(),
            receipts: receipts
                .into_iter()
                .rev()
                .take(MAX_RECEIPTS)
                .rev()
                .collect(),
            results: Vec::new(),
            wake_at_ms: None,
        };
        let mut state = serde_json::to_value(state)?;
        state["revisions"] = json!(revisions);
        self.turn(INDEX, json!({"type": "index.add", "id": id}))
            .await?;
        let input = json!({"type": "import", "state": state});
        self.turn(&super::actor(&id), input).await.map(|_| ())
    }
}
