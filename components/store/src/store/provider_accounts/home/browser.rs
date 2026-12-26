//! Browser records of one registry. Call only inside the registry handle.
//! An error aborts the entire transaction, including the operation receipt.
//! The caller holds the external admission locks first. Nothing here sends
//! a command or resumes a pending action.
use super::super::{
    Mutation, Receipt, Registry,
    browser_pending_navigations::{PENDING_NAVIGATION_TTL_MS, PendingNavigationRecord},
    browser_placements::{Placement, Retirement, retirement_slot},
    browser_shares::{self, Member, PendingReset, ShareContext, Shares, share_key},
    revocation::browser_revocations::Evidence,
};
use super::{Connection, CoreTx, Result, Rows, Tables, Value, ensure};
use crate::provider_account::ProviderAccountId;
use anyhow::Context as _;
use rusqlite::{OptionalExtension as _, params};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod tests;

type Tx<'a> = CoreTx<'a, Tables>;

/// The operation owner implements this on the same checked transaction.
/// A missing CAS target, changed hash or revision is an error.
pub(super) trait Operations {
    fn open_registry(tx: &Tx<'_>, owner: &str) -> Result<()>;
    fn registry(tx: &Tx<'_>, owner: &str) -> Result<Option<(i64, String)>>;
    fn save_registry(tx: &Tx<'_>, owner: &str, expected: i64, value: &str) -> Result<()>;
    fn operation(tx: &Tx<'_>, owner: &str, id: &str) -> Result<Option<(String, String)>>;
    fn insert(tx: &Tx<'_>, owner: &str, id: &str, hash: &str, result: &str) -> Result<()>;
    fn replace(tx: &Tx<'_>, owner: &str, id: &str, before: &str, result: &str) -> Result<()>;
    fn confirm_retirement(tx: &Tx<'_>, owner: &str, slot: &str, hash: &str) -> Result<()>;
}

pub(super) const GROUP: [&str; 6] = [
    "browser_placements",
    "browser_pending_navigations",
    "provider_browser_shares",
    "provider_browser_share_members",
    "provider_browser_share_bindings",
    "provider_legacy_browsers",
];

/// Use the same owner selection as identity, made before registry denials
/// can bump revisions. Preserve every outstanding navigation and Machine
/// that may need cleanup. The private copies retain all displaced rows.
pub(super) fn reconcile_owners(
    kept: &mut Rows,
    other: &Rows,
    replace: &BTreeSet<String>,
) -> Result<()> {
    for table in super::TABLES.iter().filter(|t| GROUP.contains(&t.name)) {
        let rows = kept
            .get_mut(table.name)
            .context("missing selected browser table")?;
        let alternative = other
            .get(table.name)
            .context("missing other browser table")?;
        let mut pairs = BTreeMap::new();
        for (side, source) in [rows.as_slice(), alternative.as_slice()]
            .into_iter()
            .enumerate()
        {
            for (i, row) in source.iter().enumerate() {
                let pair = pairs.entry(table.key(row)).or_insert([None, None]);
                ensure!(
                    pair[side].replace((i, row)).is_none(),
                    "duplicate browser key"
                );
            }
        }
        let mut joined = Vec::new();
        for mut pair in pairs.into_values() {
            // Navigation IDs are global. Neither side can drop a request
            // or reuse the same ID for a different owner or payload.
            if table.name == "browser_pending_navigations" {
                if let [Some((i, a)), Some((j, b))] = pair {
                    ensure!(
                        a == b,
                        "conflicting navigation in selected row {i} and other row {j}"
                    );
                }
            } else {
                // Every other table has the owner first in its primary key.
                let (_, row) = pair[0].or(pair[1]).context("missing browser row")?;
                let owner = row[0].as_str().context("invalid browser owner")?;
                if replace.contains(owner) {
                    pair.swap(0, 1);
                }
            }
            let [preferred, fallback] = pair;
            let Some((_, row)) = preferred else {
                if matches!(
                    table.name,
                    "browser_placements" | "browser_pending_navigations"
                ) {
                    joined.push(fallback.context("missing browser row")?.1.clone());
                }
                continue;
            };
            let mut selected = row.clone();
            if table.name == "provider_browser_shares"
                && let Some((_, old)) = fallback
            {
                if selected[6].is_null() {
                    selected[6] = old[6].clone();
                }
                if prefer_other_reset(&selected[7], &old[7]) {
                    selected[7] = old[7].clone();
                }
            }
            joined.push(selected);
        }
        *rows = joined;
    }
    Ok(())
}

// A reset can finish and another start without a revision change. Compare
// the decoded times only, retaining the original text. An unreadable fence
// must survive until deletion. Ties keep the registry owner's side.
fn prefer_other_reset(selected: &Value, other: &Value) -> bool {
    if other.is_null() || selected == other {
        return false;
    }
    if selected.is_null() {
        return true;
    }
    let started = |value: &Value| {
        serde_json::from_str::<PendingReset>(value.as_str()?)
            .ok()
            .map(|reset| reset.started_ms)
    };
    match (started(selected), started(other)) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(left), Some(right)) => right > left,
    }
}

// Serde's message can quote a stored field or value. Keep the category
// and position for diagnosis without including any account data.
fn invalid_json(reason: &str, error: &serde_json::Error) -> anyhow::Error {
    anyhow::anyhow!(
        "{reason}: {:?} at {}:{}",
        error.classify(),
        error.line(),
        error.column()
    )
}

fn registry<O: Operations>(tx: &Tx<'_>, owner: &str) -> Result<Registry> {
    let (revision, raw) = O::registry(tx, owner)?.context("account_unavailable")?;
    let registry: Registry =
        serde_json::from_str(&raw).map_err(|error| invalid_json("unreadable registry", &error))?;
    ensure!(
        registry.revision == revision && revision >= 0,
        "registry changed"
    );
    Ok(registry)
}

fn advance<O: Operations>(tx: &Tx<'_>, owner: &str, registry: &mut Registry) -> Result<()> {
    let before = registry.revision;
    registry.revision = before.checked_add(1).context("revision_exhausted")?;
    O::save_registry(tx, owner, before, &serde_json::to_string(registry)?)
}

/// Mirror `browser_shares::decode`. An unreadable reset fences only its
/// share. The raw text stays in storage until explicit deletion.
pub(super) fn shares(db: &Connection, owner: &str) -> Result<Shares> {
    use browser_shares::{Binding, Share, ShareMember, UnreadableBinding};
    let mut result = Shares::default();
    let mut query = db.prepare("SELECT share_id,browser_key,label,created_ms,revision,deleting_ms,pending_reset
        FROM core_account_registry_provider_browser_shares WHERE owner_user_id=? ORDER BY created_ms,share_id")?;
    let mut rows = query.query([owner])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        if !browser_shares::share_id_valid(&id) {
            continue;
        }
        let key = share_key(owner, &id);
        let pending: Option<String> = row.get(6)?;
        result.shares.push(Share {
            share_id: id,
            browser_key: key,
            label: row.get(2)?,
            created_ms: row.get(3)?,
            revision: row.get(4)?,
            deleting_ms: row.get(5)?,
            pending_reset: pending.map(|value| {
                serde_json::from_str(&value).unwrap_or(PendingReset {
                    operation_id: String::new(),
                    machine_id: String::new(),
                    expected_profile_revision: 0,
                    started_ms: 0,
                    released: Vec::new(),
                })
            }),
        });
    }
    let mut query = db.prepare(
        "SELECT member,share_id,family FROM core_account_registry_provider_browser_share_members
        WHERE owner_user_id=? ORDER BY member",
    )?;
    let mut rows = query.query([owner])?;
    while let Some(row) = rows.next()? {
        let Some(member) = Member::decode(&row.get::<_, String>(0)?) else {
            continue;
        };
        result.members.push(ShareMember {
            member,
            share_id: row.get(1)?,
            family: row.get(2)?,
        });
    }
    let mut query = db.prepare(
        "SELECT share_id,family,member FROM core_account_registry_provider_browser_share_bindings
        WHERE owner_user_id=? ORDER BY share_id,family",
    )?;
    let mut rows = query.query([owner])?;
    while let Some(row) = rows.next()? {
        let (share_id, family, member): (String, String, String) =
            (row.get(0)?, row.get(1)?, row.get(2)?);
        match Member::decode(&member) {
            Some(member) => result.bindings.push(Binding {
                share_id,
                family,
                member,
            }),
            None => result.unreadable_bindings.push(UnreadableBinding {
                share_id,
                family,
                member,
            }),
        }
    }
    Ok(result)
}

fn membership(tx: &Tx<'_>, owner: &str, shares: &Shares) -> Result<()> {
    // Leave unknown member encodings intact for their own cleanup.
    let mut query = tx.prepare("SELECT member FROM core_account_registry_provider_browser_share_members WHERE owner_user_id=?")?;
    let members = query
        .query_map([owner], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for member in members {
        if Member::decode(&member).is_some() {
            tx.execute("DELETE FROM core_account_registry_provider_browser_share_members WHERE owner_user_id=? AND member=?", [owner,&member])?;
        }
    }
    tx.execute(
        "DELETE FROM core_account_registry_provider_browser_share_bindings WHERE owner_user_id=?",
        [owner],
    )?;
    for row in &shares.members {
        tx.execute(
            "INSERT INTO core_account_registry_provider_browser_share_members VALUES(?,?,?,?)",
            params![owner, row.member.encode(), row.share_id, row.family],
        )?;
    }
    let insert =
        "INSERT INTO core_account_registry_provider_browser_share_bindings VALUES(?,?,?,?)";
    for row in &shares.bindings {
        tx.execute(
            insert,
            params![owner, row.share_id, row.family, row.member.encode()],
        )?;
    }
    for row in &shares.unreadable_bindings {
        tx.execute(insert, params![owner, row.share_id, row.family, row.member])?;
    }
    Ok(())
}

/// Return the original operation text on replay, even after the registry
/// advances. This is historical evidence, never permission to open a profile.
pub(super) fn mutate<O: Operations>(
    tx: &Tx<'_>,
    owner: &str,
    operation: &str,
    input: &Mutation,
    now_ms: i64,
) -> Result<String> {
    ensure!(
        crate::managed_calls::valid_id(operation)
            && input.expected_revision >= 0
            && input.change.is_browser_share(),
        "invalid_argument"
    );
    let hash = crate::digest::hex_sha256(&serde_json::to_vec(input)?);
    if let Some((saved, result)) = O::operation(tx, owner, operation)? {
        ensure!(saved == hash, "operation_reused");
        return Ok(result);
    }
    O::open_registry(tx, owner)?;
    let mut registry = registry::<O>(tx, owner)?;
    ensure!(
        registry.revision == input.expected_revision,
        "registry changed"
    );
    let mut state = shares(tx, owner)?;
    let mut query = tx.prepare("SELECT DISTINCT account_id FROM core_account_registry_browser_placements WHERE owner_user_id=?")?;
    let placed = query
        .query_map([owner], |r| r.get::<_, String>(0))?
        .map(|key| ProviderAccountId::try_from(key?).map_err(anyhow::Error::msg))
        .collect::<Result<_>>()?;
    let ctx = ShareContext {
        owner,
        registry: &registry,
        placed: &placed,
        now_ms,
        new_share_id: uuid::Uuid::new_v4().to_string(),
    };
    let applied =
        browser_shares::apply(&mut state, &input.change, &ctx).map_err(anyhow::Error::msg)?;
    if let Some(id) = &applied.share_id {
        if let Some(share) = state.share(id) {
            // Renaming a share must not re-encode its pending reset.
            tx.execute("INSERT INTO core_account_registry_provider_browser_shares VALUES(?,?,?,?,?,?,?,NULL)
                ON CONFLICT(owner_user_id,share_id) DO UPDATE SET label=excluded.label,revision=excluded.revision,
                deleting_ms=excluded.deleting_ms,pending_reset=CASE WHEN excluded.deleting_ms IS NULL THEN pending_reset END",
                params![owner,id,share.browser_key.as_str(),share.label,share.created_ms,share.revision,share.deleting_ms])?;
        } else {
            tx.execute("DELETE FROM core_account_registry_provider_browser_shares WHERE owner_user_id=? AND share_id=?",[owner,id])?;
        }
        if state
            .share(id)
            .is_none_or(|share| share.deleting_ms.is_some())
        {
            tx.execute("DELETE FROM core_account_registry_provider_browser_share_members WHERE owner_user_id=? AND share_id=?", [owner,id])?;
        }
    }
    // Joining another share also leaves the old one. Both revisions
    // invalidate resets prepared against the former membership.
    for share in &state.shares {
        if applied.share_id.as_ref() != Some(&share.share_id) {
            tx.execute("UPDATE core_account_registry_provider_browser_shares SET revision=? WHERE owner_user_id=? AND share_id=? AND revision<>?1",
                params![share.revision,owner,share.share_id])?;
        }
    }
    membership(tx, owner, &state)?;
    advance::<O>(tx, owner, &mut registry)?;
    let result = serde_json::to_string(&Receipt {
        registry,
        account_id: applied.subject,
        browser_share_id: applied.share_id,
        ..Receipt::default()
    })?;
    O::insert(tx, owner, operation, &hash, &result)?;
    Ok(result)
}

pub(super) fn retire_cards<O: Operations>(tx: &Tx<'_>) -> Result<usize> {
    let mut query = tx.prepare("SELECT owner_user_id FROM core_account_registry_provider_browser_share_members WHERE member LIKE 'card:%'
        UNION SELECT owner_user_id FROM core_account_registry_provider_legacy_browsers")?;
    let owners = query
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for owner in &owners {
        if O::registry(tx, owner)?.is_some() {
            advance::<O>(tx, owner, &mut registry::<O>(tx, owner)?)?;
        }
        tx.execute("UPDATE core_account_registry_provider_browser_shares SET revision=revision+1 WHERE owner_user_id=?1 AND share_id IN
            (SELECT share_id FROM core_account_registry_provider_browser_share_members WHERE owner_user_id=?1 AND member LIKE 'card:%')",[owner])?;
        tx.execute("DELETE FROM core_account_registry_provider_browser_share_members WHERE owner_user_id=? AND member LIKE 'card:%'",[owner])?;
        tx.execute(
            "DELETE FROM core_account_registry_provider_legacy_browsers WHERE owner_user_id=?",
            [owner],
        )?;
    }
    Ok(owners.len())
}

/// External controls and the current Machine observation are pinned by
/// the caller until commit. This check must be local: no I/O from Home.
pub(super) struct Admission<'a> {
    pub owner: &'a str,
    pub account: &'a ProviderAccountId,
    pub revision: i64,
    pub key: &'a ProviderAccountId,
    pub machine: &'a str,
    pub instance: &'a str,
    pub incarnation: u64,
    pub current: &'a dyn Fn(&Admission<'_>) -> bool,
}

fn elsewhere(db: &Connection, owner: &str, key: &ProviderAccountId, machine: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_account_registry_browser_placements
        WHERE owner_user_id=? AND account_id=? AND machine_id<>?)",
        params![owner, key.as_str(), machine],
        |r| r.get(0),
    )?)
}

impl Admission<'_> {
    fn check<O: Operations>(&self, tx: &Tx<'_>) -> Result<()> {
        let registry = registry::<O>(tx, self.owner)?;
        ensure!(
            registry.revision == self.revision
                && !self.account.is_default()
                && registry
                    .accounts
                    .iter()
                    .any(|a| &a.id == self.account && a.available() && a.browser_enabled),
            "account_unavailable"
        );
        let state = shares(tx, self.owner)?;
        let member = Member::account(self.account.clone());
        if let Some(row) = state.membership(&member) {
            let share = state
                .share(&row.share_id)
                .context("browser_share_changed")?;
            ensure!(
                &share.browser_key == self.key && share.deleting_ms.is_none(),
                "browser_share_changed"
            );
            let members = state.members_of(&row.share_id);
            let family = |m: &Member| browser_shares::family_of(m, &registry);
            ensure!(
                browser_shares::families_distinct(&members)
                    && members
                        .iter()
                        .all(|m| family(&m.member).as_ref() == Some(&m.family))
                    // browser::shares::resolve_key sets blocked for this
                    // refusal and browser::authorize_shared rejects Launch.
                    && browser_shares::binding_refusal(
                        &state,
                        &row.share_id,
                        (&member, &row.family),
                        family
                    )
                    .is_none(),
                "browser_share_family_bound"
            );
            ensure!(
                !elsewhere(tx, self.owner, self.key, self.machine)?,
                "browser_not_placed"
            );
        } else {
            ensure!(self.key == self.account, "browser_identity_changed");
        }
        ensure!(
            O::operation(tx, self.owner, &retirement_slot(self.key, self.machine))?.is_none(),
            "browser_retirement_pending"
        );
        ensure!((self.current)(self), "browser_instance_changed");
        Ok(())
    }

    pub(super) fn admit<O: Operations>(&self, tx: &Tx<'_>, now_ms: i64) -> Result<()> {
        self.check::<O>(tx)?;
        tx.execute(
            "INSERT INTO core_account_registry_browser_placements VALUES(?,?,?,?,0,?)
            ON CONFLICT(owner_user_id,account_id,machine_id) DO UPDATE SET
            instance_id=excluded.instance_id,last_open_ms=excluded.last_open_ms",
            params![
                self.owner,
                self.key.as_str(),
                self.machine,
                self.instance,
                now_ms
            ],
        )?;
        self.check::<O>(tx)
    }

    /// Only a new request creates a fence. A retry never extends its TTL.
    pub(super) fn record_navigation<O: Operations>(
        &self,
        tx: &Tx<'_>,
        record: &PendingNavigationRecord,
    ) -> Result<bool> {
        ensure!(
            record.owner_user_id == self.owner
                && &record.browser_key == self.key
                && record.machine_id == self.machine
                && record.instance_id == self.instance
                && record.incarnation == self.incarnation,
            "browser_instance_changed"
        );
        if let Some(old) = navigation(tx, &record.request_id)? {
            ensure!(old == *record, "navigation request reused");
            return Ok(false);
        }
        self.check::<O>(tx)?;
        let placement =
            placement(tx, self.owner, self.key, self.machine)?.context("browser_not_placed")?;
        ensure!(
            placement.instance_id == self.instance,
            "browser_instance_changed"
        );
        tx.execute(
            "INSERT INTO core_account_registry_browser_pending_navigations VALUES(?,?,?,?,?,?,?,?)",
            params![
                record.request_id,
                self.owner,
                self.key.as_str(),
                self.machine,
                self.instance,
                i64::try_from(record.incarnation)?,
                record.observed_at_ms,
                record.started_at_ms
            ],
        )?;
        self.check::<O>(tx)?;
        Ok(true)
    }
}

pub(super) fn placement(
    db: &Connection,
    owner: &str,
    key: &ProviderAccountId,
    machine: &str,
) -> Result<Option<Placement>> {
    let query = "SELECT instance_id,profile_revision,last_open_ms FROM core_account_registry_browser_placements
        WHERE owner_user_id=? AND account_id=? AND machine_id=?";
    Ok(db
        .query_row(query, params![owner, key.as_str(), machine], |r| {
            Ok(Placement {
                account_id: key.clone(),
                machine_id: machine.into(),
                instance_id: r.get(0)?,
                profile_revision: r.get(1)?,
                last_open_ms: r.get(2)?,
            })
        })
        .optional()?)
}

pub(super) fn observe_profile(tx: &Tx<'_>, owner: &str, placement: &Placement) -> Result<bool> {
    let update = "UPDATE core_account_registry_browser_placements SET profile_revision=?
        WHERE owner_user_id=? AND account_id=? AND machine_id=?";
    let changed = tx.execute(
        update,
        params![
            i64::try_from(placement.profile_revision).unwrap_or(i64::MAX),
            owner,
            placement.account_id.as_str(),
            placement.machine_id
        ],
    )?;
    Ok(changed == 1)
}

pub(super) fn navigation(
    db: &Connection,
    request: &str,
) -> Result<Option<PendingNavigationRecord>> {
    let mut query = db.prepare("SELECT owner_user_id,browser_key,machine_id,instance_id,incarnation,observed_at_ms,started_at_ms
        FROM core_account_registry_browser_pending_navigations WHERE request_id=?")?;
    let mut rows = query.query([request])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    Ok(Some(PendingNavigationRecord {
        request_id: request.into(),
        owner_user_id: row.get(0)?,
        browser_key: ProviderAccountId::try_from(row.get::<_, String>(1)?)
            .map_err(anyhow::Error::msg)?,
        machine_id: row.get(2)?,
        instance_id: row.get(3)?,
        incarnation: row.get(4)?,
        observed_at_ms: row.get(5)?,
        started_at_ms: row.get(6)?,
    }))
}

/// A late acknowledgement cannot clear a different incarnation's fence.
pub(super) fn finish_navigation(tx: &Tx<'_>, record: &PendingNavigationRecord) -> Result<bool> {
    if navigation(tx, &record.request_id)?.as_ref() != Some(record) {
        return Ok(false);
    }
    Ok(tx.execute(
        "DELETE FROM core_account_registry_browser_pending_navigations WHERE request_id=?",
        [&record.request_id],
    )? == 1)
}

pub(super) fn pending(
    db: &Connection,
    owner: &str,
    key: &ProviderAccountId,
    now_ms: i64,
    revoked: impl Fn(&str) -> bool,
) -> Result<bool> {
    let mut query = db.prepare(
        "SELECT machine_id FROM core_account_registry_browser_pending_navigations
        WHERE owner_user_id=? AND browser_key=? AND started_at_ms>?",
    )?;
    let mut rows = query.query(params![
        owner,
        key.as_str(),
        now_ms.saturating_sub(PENDING_NAVIGATION_TTL_MS)
    ])?;
    while let Some(row) = rows.next()? {
        if !revoked(&row.get::<_, String>(0)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn begin_profile_reset(
    tx: &Tx<'_>,
    owner: &str,
    (id, revision): (&str, i64),
    (machine, profile): (&str, u64),
    operation: &str,
    now: i64,
    revoked: impl Fn(&str) -> bool,
) -> Result<()> {
    let state = shares(tx, owner)?;
    let share = state
        .share(id)
        .filter(|s| s.deleting_ms.is_none())
        .context("browser_share_changed")?;
    ensure!(share.revision == revision, "browser_identity_changed");
    ensure!(share.pending_reset.is_none(), "browser_share_reset_pending");
    ensure!(
        !pending(tx, owner, &share.browser_key, now, revoked)?,
        "browser_navigation_pending"
    );
    let members = state.members_of(id);
    let released = state
        .bindings
        .iter()
        .filter(|row| row.share_id == id && !members.iter().any(|m| m.member == row.member))
        .map(|row| row.member.encode())
        .collect();
    let reset = PendingReset {
        operation_id: operation.into(),
        machine_id: machine.into(),
        expected_profile_revision: profile,
        started_ms: now,
        released,
    };
    ensure!(
        tx.execute(
            "UPDATE core_account_registry_provider_browser_shares SET pending_reset=?
        WHERE owner_user_id=? AND share_id=? AND pending_reset IS NULL",
            params![serde_json::to_string(&reset)?, owner, id]
        )? == 1,
        "browser_share_changed"
    );
    Ok(())
}

pub(super) fn finish_reset<O: Operations>(
    tx: &Tx<'_>,
    owner: &str,
    id: &str,
    operation: &str,
    fresh: bool,
) -> Result<Option<i64>> {
    let mut state = shares(tx, owner)?;
    let Some(reset) = state
        .share(id)
        .and_then(|s| s.pending_reset.clone())
        .filter(|p| !p.operation_id.is_empty() && p.operation_id == operation)
    else {
        return Ok(None);
    };
    let mut registry = registry::<O>(tx, owner)?;
    let released = reset
        .released
        .iter()
        .filter_map(|m| Member::decode(m))
        .collect::<Vec<_>>();
    let renewed = fresh
        && !elsewhere(tx, owner, &share_key(owner, id), &reset.machine_id)?
        && state.renew_current(id, &released, |m| browser_shares::family_of(m, &registry));
    tx.execute("UPDATE core_account_registry_provider_browser_shares SET pending_reset=NULL WHERE owner_user_id=? AND share_id=?",[owner,id])?;
    if renewed {
        membership(tx, owner, &state)?;
        advance::<O>(tx, owner, &mut registry)?;
    }
    Ok(renewed.then_some(registry.revision))
}

/// Store a retirement claim once. A pending slot is evidence to inspect,
/// never a fresh command, even if the observed profile revision advanced.
pub(super) fn claim_retirement<O: Operations>(
    tx: &Tx<'_>,
    owner: &str,
    expected: &Placement,
    operation: &str,
) -> Result<Option<Retirement>> {
    let key = &expected.account_id;
    let machine = &expected.machine_id;
    let slot = retirement_slot(key, machine);
    let Some(current) = placement(tx, owner, key, machine)? else {
        return Ok(None);
    };
    if let Some((hash, raw)) = O::operation(tx, owner, &slot)? {
        #[derive(serde::Deserialize)]
        struct Pending {
            retirement: Retirement,
        }
        let Pending { retirement } = serde_json::from_str(&raw)
            .map_err(|error| invalid_json("unreadable retirement", &error))?;
        ensure!(hash == retirement.operation_id, "retirement claim changed");
        return Ok((expected.profile_revision == current.profile_revision
            || expected.profile_revision == retirement.before_revision)
            .then_some(retirement));
    }
    if current.profile_revision != expected.profile_revision {
        return Ok(None);
    }
    let mut result = serde_json::to_value(Receipt {
        account_id: key.clone(),
        ..Receipt::default()
    })?;
    let retirement = Retirement {
        operation_id: operation.to_owned(),
        before_revision: current.profile_revision,
    };
    result["retirement"] = serde_json::to_value(&retirement)?;
    O::insert(tx, owner, &slot, operation, &result.to_string())?;
    Ok(Some(retirement))
}

/// Confirmed removal covers the closed profile on this Machine, including
/// a restored placement that still names an earlier instance.
fn remove_profile<O: Operations>(
    tx: &Tx<'_>,
    owner: &str,
    key: &ProviderAccountId,
    machine: &str,
) -> Result<()> {
    tx.execute("DELETE FROM core_account_registry_browser_placements WHERE owner_user_id=? AND account_id=? AND machine_id=?",
            params![owner,key.as_str(),machine])?;
    let slot = retirement_slot(key, machine);
    if let Some((hash, _)) = O::operation(tx, owner, &slot)? {
        O::confirm_retirement(tx, owner, &slot, &hash)?;
    }
    tx.execute(
        "DELETE FROM core_account_registry_browser_pending_navigations
        WHERE owner_user_id=? AND browser_key=? AND machine_id=?",
        params![owner, key.as_str(), machine],
    )?;
    Ok(())
}

/// Record a report only. The revocation plan, including unknown fields,
/// remains in the operation owner's receipt. Replays grant no authority.
pub(super) fn revoked<O: Operations>(
    tx: &Tx<'_>,
    owner: &str,
    operation: &str,
    evidence: &Evidence,
    current: impl Fn() -> bool,
) -> Result<()> {
    let (_, raw) = O::operation(tx, owner, operation)?.context("missing revocation")?;
    let receipt: Value = serde_json::from_str(&raw)
        .map_err(|error| invalid_json("unreadable revocation", &error))?;
    let machine = &evidence.machine_id;
    let report = serde_json::to_value(evidence)?;
    if let Some(old) = receipt["browser_revocations"].get(machine.as_str()) {
        ensure!(old == &report, "browser_revocation_conflict");
        return Ok(());
    }
    let key = ProviderAccountId::try_from(
        receipt["account_id"]
            .as_str()
            .context("missing account")?
            .to_owned(),
    )
    .map_err(anyhow::Error::msg)?;
    ensure!(
        !key.is_default()
            && receipt["revocation"]["browsers"]
                .as_array()
                .is_some_and(
                    |targets| targets.iter().any(|t| t["machine_id"] == machine.as_str()
                        && t["instance_id"] == evidence.instance_id)
                ),
        "browser_revocation_scope_mismatch"
    );
    let registry = registry::<O>(tx, owner)?;
    ensure!(
        registry
            .accounts
            .iter()
            .any(|a| a.id == key && a.revoking && !a.enabled),
        "account_not_revoking"
    );
    ensure!(current(), "machine_connection_changed");
    ensure!(
        receipt["browser_revocations"].is_object() || receipt.get("browser_revocations").is_none(),
        "invalid browser evidence"
    );
    // Patch only this report. In particular, do not re-encode a future
    // plan or round numbers in fields this reader does not understand.
    let updated: String = tx.query_row(
        "SELECT json_set(?1,'$.browser_revocations',
            json_patch(coalesce(json_extract(?1,'$.browser_revocations'),'{}'),
                       json_object(?2,json(?3))))",
        params![raw, machine, report.to_string()],
        |row| row.get(0),
    )?;
    O::replace(tx, owner, operation, &raw, &updated)?;
    remove_profile::<O>(tx, owner, &key, machine)?;
    ensure!(current(), "machine_connection_changed");
    Ok(())
}

pub(super) fn share_revoked<O: Operations>(
    tx: &Tx<'_>,
    owner: &str,
    id: &str,
    machine: &str,
    current: impl Fn() -> bool,
) -> Result<bool> {
    let deleting: Option<Option<i64>> = tx
        .query_row(
            "SELECT deleting_ms FROM core_account_registry_provider_browser_shares
        WHERE owner_user_id=? AND share_id=?",
            [owner, id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(deleting) = deleting else {
        return Ok(true);
    };
    ensure!(deleting.is_some(), "browser_share_not_deleting");
    ensure!(current(), "machine_connection_changed");
    let key = share_key(owner, id);
    remove_profile::<O>(tx, owner, &key, machine)?;
    let gone = !elsewhere(tx, owner, &key, machine)?;
    if gone {
        tx.execute("DELETE FROM core_account_registry_provider_browser_share_bindings WHERE owner_user_id=? AND share_id=?",[owner,id])?;
        tx.execute("DELETE FROM core_account_registry_provider_browser_shares WHERE owner_user_id=? AND share_id=?",[owner,id])?;
    }
    ensure!(current(), "machine_connection_changed");
    Ok(gone)
}
