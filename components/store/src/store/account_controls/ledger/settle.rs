//! Which holds go on after a restore left nobody certain about them. Every named Claude
//! account is held then, and only the owner releases one.
use std::collections::{BTreeMap, BTreeSet};

use anyhow::Context as _;
use serde_json::{Value, json};

use super::{
    AccountFenceAction, CONTROL, ControlRow, FENCE, FenceRow, HoldTables, Raise, Result, Rows,
    Store, Stored, Tx, action_name, control, fence_operation_id, held_after_restore, raised,
    restored_accounts, sql, stored_row,
};
use crate::{
    account_controls::{AccountState, claude_hold, merge_rate_limit},
    store::ledger_place::{Keep, Settle},
};

/// What the holds after a choice depend on besides both sides.
pub(in crate::store) struct With {
    /// The named Claude accounts, each with its owner.
    accounts: BTreeMap<String, String>,
    now_ms: i64,
}

#[cfg(test)]
impl With {
    pub(in crate::store) fn none() -> Self {
        Self {
            accounts: BTreeMap::new(),
            now_ms: 20,
        }
    }
}

fn raise_row(stored: Option<ControlRow>, raise: &Raise<'_>, above: i64) -> Result<ControlRow> {
    let stored = stored.map(control).transpose()?;
    let mut before = stored.as_ref().map_or(Stored::NONE, |control| Stored {
        state: control.state,
        reason: control.reason.clone(),
        until_ms: control.until_ms,
        revision: control.revision,
    });
    // No operation of either side has a revision that comes later.
    before.revision = before.revision.max(above);
    if let Some((written, _)) = raised(before, raise) {
        return Ok(stored_row(&written));
    }
    let mut kept = stored.context("a raise without a record writes one")?;
    kept.revision = kept.revision.max(above);
    Ok(stored_row(&kept))
}

fn state(row: &ControlRow) -> Result<AccountState> {
    AccountState::parse(&row.3).context("unknown stored account state")
}

/// Whether the units of the account may not run.
fn stops(controls: &BTreeMap<String, ControlRow>, account: &str) -> Result<bool> {
    let state = controls.get(account).map(state).transpose()?;
    Ok(state.is_some_and(AccountState::stops_units))
}

/// The stricter state of both sides, and a hold for each Claude account.
fn joined(kept: Rows, other: Option<&Rows>, with: &With) -> Result<Rows> {
    let mut controls: BTreeMap<_, _> = kept
        .controls
        .into_iter()
        .map(|row| (row.0.clone(), row))
        .collect();
    let mut accounts = with.accounts.clone();
    for row in other.map_or(&[][..], |other| &other.controls) {
        let raise = Raise {
            account_id: &row.0,
            owner_user_id: &row.1,
            provider_id: &row.2,
            state: (state(row)?, &row.4, row.5),
            stop_units: false,
            machines: &[],
            now_ms: with.now_ms,
        };
        let next = raise_row(controls.remove(&row.0), &raise, row.7)?;
        controls.insert(row.0.clone(), next);
    }
    for row in controls.values().filter(|row| row.2 == "claude-code") {
        accounts.entry(row.0.clone()).or_insert(row.1.clone());
    }
    for (account, owner) in &accounts {
        let raise = held_after_restore(account, owner, with.now_ms);
        let next = raise_row(controls.remove(account), &raise, 0)?;
        controls.insert(account.clone(), next);
    }
    let mut differ = BTreeSet::new();
    let mut fences: BTreeMap<_, _> = kept
        .fences
        .into_iter()
        .map(|row| ((row.0.clone(), row.1.clone()), row))
        .collect();
    for row in other.map_or(&[][..], |other| &other.fences) {
        let key = (row.0.clone(), row.1.clone());
        // The Machine refuses a command that is older than the last one it got, and only
        // the other side may know that one.
        if fences.get(&key).is_some_and(|own| own != row) {
            differ.insert(key.clone());
        }
        if row.2 == "stop" || stops(&controls, &row.0)? {
            fences.entry(key).or_insert_with(|| row.clone());
        }
    }
    // Wherever a side knew an account that must not run, it is stopped again, and so is
    // one that a side has stopped if the other one differs.
    let mut above = BTreeSet::new();
    for (key, row) in &mut fences {
        let (account, machine) = key;
        let again = stops(&controls, account)? || row.2 == "stop" && differ.contains(key);
        let Some(control) = controls.get_mut(account).filter(|_| again) else {
            continue;
        };
        // Its own revision, above those of both sides.
        if above.insert(account.clone()) {
            control.7 = control.7.saturating_add(1);
        }
        let stop = AccountFenceAction::Stop;
        action_name(stop).clone_into(&mut row.2);
        row.3 = fence_operation_id(account, machine, stop, control.7);
        "pending".clone_into(&mut row.4);
        row.5 = String::new();
        row.6 = with.now_ms;
    }
    Ok(Rows {
        controls: controls.into_values().collect(),
        fences: fences.into_values().collect(),
        dealt: kept.dealt,
    })
}

fn verification_reason(home: &ControlRow, main: &ControlRow) -> Result<String> {
    let held = control(home.clone())?;
    let other = control(main.clone())?;
    // A newer sign-in can only discharge one known rejection.
    if let (Some(a), Some(b)) = (
        claude_hold::rejected_login(&held),
        claude_hold::rejected_login(&other),
    ) && a != b
    {
        return Ok(claude_hold::UNKNOWN_LOGIN.to_owned());
    }
    Ok(
        if claude_hold::keeps((held.state, &held.reason), (other.state, &other.reason)) {
            held.reason
        } else {
            other.reason
        },
    )
}

// A return is not a restore. Carry the actual observations and pending
// operations forward, without raising unrelated accounts or replaying work.
pub(super) fn returning(main: &Rows, mut home: Rows) -> Result<Rows> {
    let mut controls = BTreeMap::new();
    for row in home.controls.drain(..).chain(main.controls.iter().cloned()) {
        let next = state(&row)?;
        let own: &mut ControlRow = controls.entry(row.0.clone()).or_insert_with(|| row.clone());
        anyhow::ensure!(
            own.1 == row.1 && own.2 == row.2,
            "hold belongs to another owner or provider"
        );
        let prior = state(own)?;
        let rank = |s: AccountState, until: Option<i64>| {
            (s.severity(), s.stops_usage(), until.unwrap_or(i64::MAX))
        };
        let mut revision = own.7.max(row.7);
        if prior == next && next == AccountState::VerificationRequired && own.4 != row.4 {
            let reason = verification_reason(own, &row)?;
            if reason != own.4 {
                // Invalidate a sign-in release already prepared against Home.
                revision = revision.checked_add(1).context("hold revision exhausted")?;
                own.4 = reason;
            }
            own.5 = own.5.zip(row.5).map(|(a, b)| a.max(b));
        } else if prior == next && next == AccountState::RateLimited && own.4 != row.4 {
            // Replay the later observation over the earlier limit at the time it was made.
            let (first, last) = if own.6 < row.6 {
                (&*own, &row)
            } else {
                (&row, &*own)
            };
            (own.4, own.5) = merge_rate_limit((&first.4, first.5), (&last.4, last.5), last.6);
            own.6 = own.6.max(row.6);
        } else if rank(next, row.5) > rank(prior, own.5) {
            *own = row;
        }
        own.7 = revision;
    }
    let mut fences = BTreeMap::new();
    let mut replace = BTreeSet::new();
    for row in home.fences.drain(..).chain(main.fences.iter().cloned()) {
        super::fence(row.clone())?;
        let key = (row.0.clone(), row.1.clone());
        let own: &mut FenceRow = fences.entry(key).or_insert_with(|| row.clone());
        if own.3 == row.3 {
            anyhow::ensure!(own.2 == row.2, "different actions for the same fence");
            if own.4 == "pending" && row.4 == "confirmed" {
                *own = row;
            }
        } else if row.2 == "stop" && (own.2 != "stop" || own.4 == "confirmed" && row.4 == "pending")
        {
            replace.insert((row.0, row.1));
        }
    }
    let mut raised = BTreeSet::new();
    for (key, row) in &mut fences {
        let (account, machine) = key;
        let control = controls.get_mut(account).context("fence without control")?;
        if replace.contains(key) || row.2 == "admit" && state(control)?.stops_units() {
            // The Machine may already have seen the newer Admit. A stale
            // Stop cannot supersede it, even if that Stop was confirmed.
            if raised.insert(account.clone()) {
                control.7 = control
                    .7
                    .checked_add(1)
                    .context("hold revision exhausted")?;
            }
            let stop = AccountFenceAction::Stop;
            action_name(stop).clone_into(&mut row.2);
            row.3 = fence_operation_id(account, machine, stop, control.7);
            "pending".clone_into(&mut row.4);
            row.5.clear();
            row.6 = control.6;
        }
    }
    home.controls = controls.into_values().collect();
    home.fences = fences.into_values().collect();
    Ok(home)
}

/// Both sides can have the same.
fn once(all: impl Iterator<Item = Value>) -> Vec<Value> {
    let mut once = Vec::new();
    for one in all {
        if !once.contains(&one) {
            once.push(one);
        }
    }
    once
}

impl Settle for HoldTables {
    type With = With;

    const AFTER: &'static str = "Every named Claude account is held until its owner releases \
         it. If both sides know a state of an account, the stricter one goes on. A block or a \
         suspension that neither side has is not known: check the accounts at their Provider.";

    fn join(kept: Rows, other: Option<&Rows>, with: &With) -> Result<Rows> {
        joined(kept, other, with)
    }

    fn facts(rows: &Rows) -> Value {
        let accounts = rows.controls.iter().map(|row| {
            json!({"account": row.0, "provider": row.2, "state": row.3, "revision": row.7,
                "updated_at_ms": row.6})
        });
        let commands = rows.fences.iter().map(
            |row| json!({"account": row.0, "machine": row.1, "action": row.2, "state": row.4}),
        );
        json!({
            "accounts": accounts.collect::<Vec<_>>(),
            "commands": commands.collect::<Vec<_>>(),
        })
    }

    fn copy(rows: &Rows) -> Result<Value> {
        Ok(Self::facts(rows))
    }

    fn loses(joined: &Rows, sides: &[&Rows]) -> Value {
        let controls: BTreeMap<_, _> = joined.controls.iter().map(|row| (&row.0, row)).collect();
        let less_strict = sides
            .iter()
            .flat_map(|side| &side.controls)
            .filter_map(|row| {
                let goes_on = controls.get(&row.0)?;
                let severity =
                    |row: &ControlRow| AccountState::parse(&row.3).map(AccountState::severity);
                (severity(row) < severity(goes_on))
                    .then(|| json!({"account": row.0, "state": row.3, "instead": goes_on.3}))
            });
        let fences: BTreeMap<_, _> = joined
            .fences
            .iter()
            .map(|row| ((&row.0, &row.1), row))
            .collect();
        let commands = sides
            .iter()
            .flat_map(|side| &side.fences)
            .filter_map(|row| {
                let goes_on = fences.get(&(&row.0, &row.1));
                goes_on.is_none_or(|goes_on| goes_on.3 != row.3).then(|| {
                    json!({"account": row.0, "machine": row.1, "action": row.2, "state": row.4,
                    "instead": goes_on.map(|goes_on| &goes_on.2)})
                })
            });
        json!({
            "released_accounts": once(less_strict),
            "commands": once(commands),
        })
    }

    async fn change_main(db: &mut sqlx::SqliteConnection, rows: &Rows) -> Result<()> {
        let query = format!(
            "INSERT INTO provider_account_controls({CONTROL}) VALUES($1,$2,$3,$4,$5,$6,$7,$8) \
             ON CONFLICT(account_id) DO UPDATE SET owner_user_id=excluded.owner_user_id, \
                 provider_id=excluded.provider_id,state=excluded.state,reason=excluded.reason, \
                 until_ms=excluded.until_ms,updated_at_ms=excluded.updated_at_ms, \
                 revision=excluded.revision"
        );
        for row in &rows.controls {
            let write = sql::query(&query).bind(&row.0).bind(&row.1).bind(&row.2);
            let write = write.bind(&row.3).bind(&row.4).bind(row.5);
            write.bind(row.6).bind(row.7).execute(&mut *db).await?;
        }
        let query = format!(
            "INSERT INTO provider_account_fences({FENCE}) VALUES($1,$2,$3,$4,$5,$6,$7) \
             ON CONFLICT(account_id,machine_id) DO UPDATE SET action=excluded.action, \
                 operation_id=excluded.operation_id,state=excluded.state, \
                 detail=excluded.detail,updated_at_ms=excluded.updated_at_ms"
        );
        for row in &rows.fences {
            let write = sql::query(&query).bind(&row.0).bind(&row.1).bind(&row.2);
            let write = write.bind(&row.3).bind(&row.4).bind(&row.5);
            write.bind(row.6).execute(&mut *db).await?;
        }
        Ok(())
    }

    fn clear(tx: &Tx<'_>) -> Result<()> {
        for table in ["controls", "fences", "restores", "unobserved", "moved"] {
            tx.execute(&format!("DELETE FROM core_holds_{table}"), [])?;
        }
        Ok(())
    }
}

impl Store {
    /// Whether anybody can say which accounts are held. If not, all are.
    pub async fn holds_available(&self) -> bool {
        self.is_available::<HoldTables>().await
    }

    /// What a person has to choose about the holds, `None` while nothing is in doubt.
    /// Works without an open Home.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn holds_doubt(&self) -> Result<Option<Value>> {
        // The other accounts of `settle_holds` have no record that could be lost.
        let accounts = restored_accounts(&[], self.registries_of_owners().await?)?;
        let now_ms = chrono::Utc::now().timestamp_millis();
        self.doubt::<HoldTables>(&With { accounts, now_ms }).await
    }

    /// Go on with the holds of one side. Every named Claude account is held afterwards.
    /// `used` are the accounts of the sessions, see `hold_claude_after_restore`.
    /// `accept` is what `holds_doubt` said.
    ///
    /// # Errors
    /// When nothing is in doubt, or the holds are not those any more. After any other
    /// failure every account stays held.
    pub async fn settle_holds(
        &self,
        keep: Keep,
        accept: &str,
        used: &[(String, String)],
        now_ms: i64,
    ) -> Result<()> {
        let registries = self.registries_of_owners().await?;
        let accounts = restored_accounts(used, registries)?;
        let with = With { accounts, now_ms };
        // Whoever changes a hold, or decides by one, holds the place that this takes alone.
        self.settle::<HoldTables>(keep, accept, &with).await
    }
}
