//! Offline only. One conditional account snapshot save through the same
//! exclusive Journal and pure authority rules used by the service.
use crate::FileData;
use account_authority::{Answer, Lift, Now, Op, Owner, Policy, State, Step, Store, apply};
use anyhow::{Context, Result, ensure};
use ledger::Journal;
use std::{fs, path::Path};

pub fn holds(
    doc: &FileData,
    hash: &str,
    scope: &str,
    number: u64,
    db: &Path,
    witness: &Path,
    policy: &Path,
) -> Result<()> {
    let x = &doc.export;
    ensure!(
        x.target.scope == scope && x.target.number == number,
        "wrong scope or handover"
    );
    ensure!(
        x.sessions
            .iter()
            .chain(&x.machine_sessions)
            .all(|s| s["status"] == "exited"),
        "worker exit unproven"
    );
    let policy: Policy = serde_json::from_slice(&fs::read(policy)?)
        .map_err(|_| anyhow::anyhow!("expected effective account policy"))?;
    policy.check().map_err(anyhow::Error::msg)?;
    let journal = Journal::open(db, witness)?;
    ensure!(
        journal.older(scope)?.is_none(),
        "restored account needs review"
    );
    let taken = journal.take(scope).map_err(anyhow::Error::msg)?;
    let before =
        State::read(&taken.state.context("missing account")?).map_err(anyhow::Error::msg)?;
    ensure!(
        before.owner == Owner::Moving && before.handover == number && before.leaving.is_none(),
        "not a stopped handover"
    );
    ensure!(
        matches!(before.steps.as_slice(),[Step::Disabled{proof},Step::TurnsEnded{proof:ended},Step::Uncertain{items}]
 if *proof==format!("cutover:{hash}") && !ended.trim().is_empty() && *items==doc.uncertain),
        "different handover evidence"
    );
    let after = add(&before, &policy, &doc.holds)?;
    if after != before {
        journal
            .save(
                scope,
                taken.owner,
                &after.write().map_err(anyhow::Error::msg)?,
            )
            .map_err(anyhow::Error::msg)?;
    }
    Ok(())
}

fn add(before: &State, policy: &Policy, reasons: &[String]) -> Result<State> {
    // Freeze the authority clock at its last observation. Do not give credit
    // for downtime. Reject even incidental expiry, recovery or policy changes.
    let opened = before.opened.as_ref().context("missing authority clock")?;
    let now = Now {
        boot: opened.boot.clone(),
        up_ms: opened.up_ms.saturating_add(before.lasted_ms),
        day_ms: 0,
    };
    let mut state = before.clone();
    for reason in reasons {
        if state
            .holds
            .iter()
            .any(|h| h.lift == Lift::Person && h.group.is_none() && h.reason == *reason)
        {
            continue;
        }
        let op = Op::Hold {
            reason: reason.clone(),
        };
        ensure!(
            matches!(apply(&mut state, policy, &now, &op), Ok(Answer::Done)),
            "hold refused"
        );
    }
    ensure!(
        state.holds.starts_with(&before.holds)
            && reasons.iter().all(|r| state
                .holds
                .iter()
                .any(|h| h.lift == Lift::Person && h.group.is_none() && h.reason == *r)),
        "hold capacity or conflict"
    );
    let mut allowed = before.clone();
    allowed.holds.clone_from(&state.holds);
    allowed.next_hold = state.next_hold;
    ensure!(state == allowed, "non-hold state would change");
    Ok(state)
}
