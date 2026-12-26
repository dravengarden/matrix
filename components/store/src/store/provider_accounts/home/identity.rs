//! The registry owns membership. All identity rows of an owner follow that
//! owner's registry in a restore. Link receipts have no foreign keys and
//! remain in the shared operation journal, even after an identity is gone.
use super::super::{Account, Registry, identities::Group};
use super::{BTreeMap, Connection, CoreTx, Result, Rows, TABLES, Tables, Value};
use crate::model::short_id::{TIER_M, is_prefixed_crockford, mint_m};
use crate::store::provider_accounts::identities::IdentityChange;
use anyhow::{Context as _, ensure};
use rusqlite::OptionalExtension as _;
use rusqlite::params;
use std::collections::BTreeSet;

#[cfg(test)]
mod tests;

pub(super) const GROUP: [&str; 7] = [
    "account_metadata",
    "identities",
    "entitlements",
    "provider_accounts",
    "identity_links",
    "quota_pools",
    "quota_observation_pools",
];

fn registries(rows: &Rows) -> Result<BTreeMap<&str, (i64, &Value, usize)>> {
    let mut owners = BTreeMap::new();
    for (index, row) in rows
        .get("provider_account_registries")
        .context("missing registries")?
        .iter()
        .enumerate()
    {
        let [Value::String(owner), revision, raw @ Value::String(_)] = row.as_slice() else {
            anyhow::bail!("invalid registry row {index}");
        };
        let revision = revision.as_i64().context("invalid registry revision")?;
        ensure!(
            owners
                .insert(owner.as_str(), (revision, raw, index))
                .is_none(),
            "duplicate registry row {index}"
        );
    }
    Ok(owners)
}

/// Run before the shared registry denial merge. Skip GROUP in the per-table
/// loop. Only the selected side supplies a group on a tie. A missing owner
/// on that side cannot be recreated by a child or by an operation receipt.
pub(super) fn reconcile(kept: &mut Rows, other: &Rows) -> Result<()> {
    let selected = registries(kept)?;
    let alternative = registries(other)?;
    let mut replace = BTreeSet::new();
    for (owner, (revision, raw, index)) in selected {
        if let Some(&(next, value, j)) = alternative.get(owner) {
            ensure!(
                revision != next || raw == value,
                "conflicting registries at revision {revision} in selected row {index} and other row {j}"
            );
            if next > revision {
                replace.insert(owner.to_owned());
            }
        }
    }
    for table in TABLES.iter().filter(|t| GROUP.contains(&t.name)) {
        let before = kept
            .get_mut(table.name)
            .context("missing selected identity table")?;
        let after = other
            .get(table.name)
            .context("missing other identity table")?;
        for row in before.iter().chain(after) {
            ensure!(
                row.first().is_some_and(Value::is_string),
                "invalid owner in {}",
                table.name
            );
        }
        if !replace.is_empty() {
            before.retain(|r| !replace.contains(r[0].as_str().unwrap()));
            before.extend(
                after
                    .iter()
                    .filter(|r| replace.contains(r[0].as_str().unwrap()))
                    .cloned(),
            );
            before.sort_by_cached_key(|row| table.key(row));
        }
    }
    Ok(())
}

type Tx<'a> = CoreTx<'a, Tables>;

/// The registry reader from the operations module uses the same handle.
pub(super) trait Operations {
    fn registry(db: &Connection, owner: &str) -> Result<Option<(i64, String)>>;
}

fn registry<O: Operations>(db: &Connection, owner: &str) -> Result<Registry> {
    let (revision, raw) = O::registry(db, owner)?.context("missing registry")?;
    let current: Registry = serde_json::from_str(&raw).map_err(|error| {
        anyhow::anyhow!(
            "invalid registry at line {} column {}",
            error.line(),
            error.column()
        )
    })?;
    ensure!(
        revision >= 0 && current.revision == revision,
        "registry changed"
    );
    Ok(current)
}

pub(super) struct Metadata {
    pub vendor: String,
    pub kind: String,
    pub schema: String,
    pub custody: String,
    pub lifecycle: String,
    pub version: i64,
    pub scope: String,
    pub fingerprint: Option<String>,
    pub agent_use: Option<String>,
}

pub(super) fn metadata(db: &Connection, owner: &str, account: &str) -> Result<Option<Metadata>> {
    Ok(db.query_row(
        "SELECT vendor,kind,credential_schema,custody,credential_lifecycle,identity_version,
             identity_scope,fingerprint,agent_initiated_use FROM core_account_registry_account_metadata
         WHERE owner_user_id=? AND account_id=?", (owner,account), |r| Ok(Metadata {
             vendor:r.get(0)?, kind:r.get(1)?, schema:r.get(2)?, custody:r.get(3)?,
             lifecycle:r.get(4)?, version:r.get(5)?, scope:r.get(6)?, fingerprint:r.get(7)?, agent_use:r.get(8)?
         })).optional()?)
}

/// Project only legacy fields. In particular a refresh cannot lift a
/// revocation, overwrite a fingerprint, or change agent permission.
pub(super) fn project(
    tx: &Tx<'_>,
    owner: &str,
    account: &str,
    m: &Metadata,
    pinned: bool,
) -> Result<()> {
    ensure!(m.version == 1, "unexpected metadata version");
    tx.execute("INSERT INTO core_account_registry_account_metadata AS m
        (owner_user_id,account_id,vendor,kind,credential_schema,custody,credential_lifecycle,identity_version,identity_scope,fingerprint)
        VALUES(?,?,?,?,?,?,?,1,?,?)
        ON CONFLICT(owner_user_id,account_id) DO UPDATE SET
        custody=CASE WHEN ? AND excluded.kind='subscription' AND excluded.custody='machine_native'
            AND m.kind='subscription' AND m.custody='portable' THEN 'machine_native' ELSE m.custody END,
        credential_lifecycle=CASE WHEN m.identity_version=1 AND m.credential_lifecycle IN ('unset','ready')
            THEN excluded.credential_lifecycle ELSE m.credential_lifecycle END,
        fingerprint=CASE WHEN m.identity_version=1 THEN coalesce(m.fingerprint,excluded.fingerprint) ELSE m.fingerprint END",
        params![owner,account,m.vendor,m.kind,m.schema,m.custody,m.lifecycle,m.scope,m.fingerprint,pinned])?;
    Ok(())
}

pub(super) fn set_agent_use(
    tx: &Tx<'_>,
    owner: &str,
    account: &str,
    value: Option<&str>,
) -> Result<()> {
    ensure!(
        tx.execute(
            "UPDATE core_account_registry_account_metadata SET agent_initiated_use=?
        WHERE owner_user_id=? AND account_id=?",
            (value, owner, account)
        )? == 1,
        "missing metadata"
    );
    Ok(())
}

/// Supplied by the signed provider method lookup, independently of the
/// stored metadata. Unknown providers or kinds must not yield a method.
pub(super) struct SignedMethod {
    pub provider: String,
    pub vendor: String,
    pub kind: &'static str,
    pub schema: String,
}

impl Metadata {
    fn matches(&self, account: &Account, method: &SignedMethod) -> bool {
        !account.revoking
            && !account.id.is_default()
            && !matches!(self.lifecycle.as_str(), "revoking" | "revoked")
            && method.provider == account.provider_id
            && !method.vendor.is_empty()
            && method.vendor == self.vendor
            && self.kind == method.kind
            && !method.schema.is_empty()
            && self.schema == method.schema
            && match self.version {
                1 => self.scope == account.provider_id,
                2 => self.scope == self.schema,
                _ => false,
            }
    }
}

/// Supply and replacement read these rows under the owner's registry lock.
pub(super) fn entitlements(db: &Connection, owner: &str) -> Result<BTreeMap<String, String>> {
    let mut statement = db.prepare(
        "SELECT p.account_id,p.entitlement_id
        FROM core_account_registry_provider_accounts p
        JOIN core_account_registry_entitlements e USING(owner_user_id,entitlement_id)
        WHERE p.owner_user_id=? ORDER BY p.account_id",
    )?;
    Ok(statement
        .query_map([owner], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(super) fn identity_revision(db: &Connection, owner: &str, account: &str) -> Result<i64> {
    Ok(db.query_row(
        "SELECT i.revision FROM core_account_registry_provider_accounts p
        JOIN core_account_registry_entitlements e USING(owner_user_id,entitlement_id)
        JOIN core_account_registry_identities i USING(owner_user_id,identity_id,vendor)
        WHERE p.owner_user_id=? AND p.account_id=?",
        (owner, account),
        |r| r.get(0),
    )?)
}

fn group(db: &Connection, owner: &str, account: &Account, m: &Metadata) -> Result<Option<Group>> {
    let mut rows = db.prepare("SELECT i.identity_id,i.revision,i.handle,e.entitlement_id,l.primary_identity_id,
             q.quota_pool_id,q.meter_kind
        FROM core_account_registry_provider_accounts p
        JOIN core_account_registry_entitlements e USING(owner_user_id,entitlement_id)
        JOIN core_account_registry_identities i USING(owner_user_id,identity_id,vendor)
        LEFT JOIN core_account_registry_identity_links l ON l.owner_user_id=i.owner_user_id
            AND l.member_identity_id=i.identity_id AND l.vendor=i.vendor
        JOIN core_account_registry_quota_pools q ON q.owner_user_id=e.owner_user_id AND q.entitlement_id=e.entitlement_id
        WHERE p.owner_user_id=? AND p.account_id=? AND e.vendor=? AND e.kind=?
            AND e.source_account_id=p.account_id AND i.source_account_id=p.account_id ORDER BY q.quota_pool_id")?;
    let mut rows = rows.query(params![owner, account.id.as_str(), m.vendor, m.kind])?;
    let mut result = None;
    let mut unknown = false;
    while let Some(r) = rows.next()? {
        let pool: String = r.get(5)?;
        if !is_prefixed_crockford(&pool, "qpl", TIER_M) {
            return Ok(None);
        }
        unknown |= r.get::<_, String>(6)? == "unknown";
        let g = result.get_or_insert(Group {
            identity_id: r.get(0)?,
            revision: r.get(1)?,
            handle: r.get(2)?,
            entitlement_id: r.get(3)?,
            primary_identity_id: r.get(4)?,
            vendor: m.vendor.clone(),
            kind: m.kind.clone(),
            quota_pool_ids: Vec::new(),
            linkable: matches!(m.lifecycle.as_str(), "ready" | "expiring")
                && (m.version != 1
                    || (account.metadata_lifecycle() == "ready"
                        && m.fingerprint == account.identity_fingerprint)),
        });
        g.quota_pool_ids.push(pool);
    }
    Ok(result.filter(|g| {
        unknown
            && is_prefixed_crockford(&g.identity_id, "idn", TIER_M)
            && is_prefixed_crockford(&g.entitlement_id, "ent", TIER_M)
    }))
}

fn unique(registry: &Registry) -> BTreeMap<&str, Option<&Account>> {
    let mut members = BTreeMap::new();
    for account in &registry.accounts {
        members
            .entry(account.id.as_str())
            .and_modify(|entry| *entry = None)
            .or_insert(Some(account));
    }
    members
}

fn groups(
    db: &Connection,
    owner: &str,
    registry: &Registry,
    method: impl Fn(&str) -> Option<SignedMethod>,
) -> Result<BTreeMap<String, Group>> {
    let mut result = BTreeMap::new();
    for (id, account) in unique(registry) {
        if let Some(account) = account
            && let Some(m) = metadata(db, owner, id)?
            && m.fingerprint.as_deref() != Some("")
            && method(&account.provider_id).is_some_and(|signed| m.matches(account, &signed))
            && let Some(g) = group(db, owner, account, &m)?
        {
            result.insert(id.to_owned(), g);
        }
    }
    Ok(result)
}

pub(super) fn account_groups<O: Operations>(
    db: &Connection,
    owner: &str,
    expected: &Registry,
    method: impl Fn(&str) -> Option<SignedMethod>,
) -> Result<BTreeMap<String, Group>> {
    if registry::<O>(db, owner)? != *expected {
        return Ok(BTreeMap::new());
    }
    let mut result = groups(db, owner, expected, method)?;
    let roots: BTreeSet<_> = result
        .values()
        .filter(|g| g.primary_identity_id.is_none())
        .map(|g| (g.identity_id.clone(), g.vendor.clone()))
        .collect();
    for g in result.values_mut() {
        if g.primary_identity_id
            .as_ref()
            .is_some_and(|id| !roots.contains(&(id.clone(), g.vendor.clone())))
        {
            g.primary_identity_id = None;
        }
    }
    Ok(result)
}

/// The caller propagates any failure out of the Home write. A conflict on
/// the source account can reuse only an identity of the same provenance.
pub(super) fn ensure_entitlement(
    tx: &Tx<'_>,
    owner: &str,
    account: &str,
    vendor: &str,
    kind: &str,
    label: &str,
) -> Result<String> {
    let m = metadata(tx, owner, account)?.context("missing metadata")?;
    ensure!(
        m.vendor == vendor && m.kind == kind,
        "account metadata changed"
    );
    tx.execute(
        "INSERT INTO core_account_registry_provider_accounts(owner_user_id,account_id)
        VALUES(?,?) ON CONFLICT(owner_user_id,account_id) DO NOTHING",
        (owner, account),
    )?;
    let existing: Option<String> = tx.query_row(
        "SELECT entitlement_id FROM core_account_registry_provider_accounts
        WHERE owner_user_id=? AND account_id=?",
        (owner, account),
        |r| r.get(0),
    )?;
    let identity = resolve(
        "idn",
        || {
            tx.query_row(
        "SELECT identity_id,vendor=? FROM core_account_registry_identities WHERE owner_user_id=? AND source_account_id=?",
        (vendor,owner,account),|r|Ok((r.get(0)?,r.get(1)?))).optional()
        },
        |id| {
            tx.execute(
        "INSERT INTO core_account_registry_identities VALUES(?,?,?,?,?,?,1) ON CONFLICT DO NOTHING",
        (owner,id,vendor,label,label,account))
        },
    )?;
    let entitlement = resolve(
        "ent",
        || {
            tx.query_row(
        "SELECT entitlement_id,(vendor=? AND identity_id=? AND kind=?) FROM core_account_registry_entitlements
        WHERE owner_user_id=? AND source_account_id=?", (vendor,&identity,kind,owner,account),
        |r|Ok((r.get(0)?,r.get(1)?))).optional()
        },
        |id| {
            tx.execute(
        "INSERT INTO core_account_registry_entitlements VALUES(?,?,?,?,?,?,1) ON CONFLICT DO NOTHING",
        (owner,id,&identity,vendor,kind,account))
        },
    )?;
    resolve(
        "qpl",
        || {
            tx.query_row(
                "SELECT quota_pool_id,TRUE FROM core_account_registry_quota_pools
        WHERE owner_user_id=? AND entitlement_id=? AND meter_kind='unknown'",
                (owner, &entitlement),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
        },
        |id| {
            tx.execute(
        "INSERT INTO core_account_registry_quota_pools VALUES(?,?,?,'unknown',1) ON CONFLICT DO NOTHING",
        (owner,id,&entitlement))
        },
    )?;
    if let Some(id) = existing {
        ensure!(id == entitlement, "inconsistent account entitlement");
    } else {
        ensure!(
            tx.execute(
                "UPDATE core_account_registry_provider_accounts SET entitlement_id=?
            WHERE owner_user_id=? AND account_id=? AND entitlement_id IS NULL",
                (&entitlement, owner, account)
            )? == 1,
            "account membership changed"
        );
    }
    Ok(entitlement)
}

fn resolve(
    prefix: &str,
    find: impl FnOnce() -> rusqlite::Result<Option<(String, bool)>>,
    insert: impl Fn(&str) -> rusqlite::Result<usize>,
) -> Result<String> {
    if let Some((id, valid)) = find()? {
        ensure!(
            valid && is_prefixed_crockford(&id, prefix, TIER_M),
            "inconsistent identity group"
        );
        return Ok(id);
    }
    for _ in 0..8 {
        let id = mint_m(prefix);
        if insert(&id)? == 1 {
            return Ok(id);
        }
    }
    anyhow::bail!("group ID collision limit")
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Linked,
    Complete,
    Deferred,
    Retry,
}

pub(super) fn link_account<O: Operations>(
    tx: &Tx<'_>,
    owner: &str,
    revision: i64,
    account: &Account,
    method: &SignedMethod,
) -> Result<Outcome> {
    let current = registry::<O>(tx, owner)?;
    let id = account.id.as_str();
    if current.revision != revision || unique(&current).get(id) != Some(&Some(account)) {
        return Ok(Outcome::Retry);
    }
    let Some(m) = metadata(tx, owner, id)?
        .filter(|m| m.matches(account, method) && m.fingerprint.as_deref() != Some(""))
    else {
        return Ok(Outcome::Deferred);
    };
    let linked: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_account_registry_provider_accounts
        WHERE owner_user_id=? AND account_id=? AND entitlement_id IS NOT NULL)",
        (owner, id),
        |r| r.get(0),
    )?;
    if linked {
        ensure!(
            group(tx, owner, account, &m)?.is_some(),
            "inconsistent identity group"
        );
        return Ok(Outcome::Complete);
    }
    ensure_entitlement(tx, owner, id, &m.vendor, &m.kind, &account.label)?;
    Ok(Outcome::Linked)
}

fn receipt(
    tx: &Tx<'_>,
    owner: &str,
    id: &str,
    request: &str,
    before: &str,
    after: &str,
) -> Result<()> {
    tx.execute(
        "INSERT INTO core_account_registry_identity_link_operations
        VALUES(?1,?2,?1,?3,?4,?5,'committed')",
        (owner, id, request, before, after),
    )?;
    Ok(())
}

/// Check the person even on replay. The receipt, link and both revisions
/// are part of the same transaction. A lost answer cannot apply a link twice.
pub(super) fn change_identity<O: Operations>(
    tx: &Tx<'_>,
    owner: &str,
    change: &IdentityChange,
    person: impl FnOnce() -> bool,
    method: impl Fn(&str) -> Option<SignedMethod>,
) -> Result<()> {
    ensure!(
        person() && change.confirmed && (1..=128).contains(&change.operation_id.len()),
        "confirmation required"
    );
    let request = serde_json::to_string(change)?;
    let previous: Option<(String, String)> = tx
        .query_row(
            "SELECT request,result FROM core_account_registry_identity_link_operations
        WHERE owner_user_id=? AND operation_id=?",
            (owner, &change.operation_id),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((prior, result)) = previous {
        ensure!(
            prior == request && result == "committed",
            "operation conflict"
        );
        return Ok(());
    }
    let current = registry::<O>(tx, owner)?;
    ensure!(
        current.revision == change.registry_revision,
        "registry changed"
    );
    let all = groups(tx, owner, &current, method)?;
    let find = |id: &str| {
        all.values()
            .find(|g| g.identity_id == id && g.linkable)
            .context("invalid identity")
    };
    let member = find(&change.member)?;
    let primary = find(&change.primary)?;
    ensure!(
        member.revision == change.member_revision && primary.revision == change.primary_revision,
        "stale identity"
    );
    ensure!(
        member.vendor == primary.vendor && change.member != change.primary,
        "invalid vendor or identity"
    );
    ensure!(
        member.primary_identity_id.as_ref() == change.unlink.then_some(&change.primary),
        "membership changed"
    );
    let mut edges=tx.prepare("SELECT member_identity_id,primary_identity_id FROM core_account_registry_identity_links WHERE owner_user_id=?")?;
    let mut edges = edges.query([owner])?;
    while let Some(row) = edges.next()? {
        let (leaf, root): (String, String) = (row.get(0)?, row.get(1)?);
        ensure!(
            root != change.member && leaf != change.primary,
            "detach leaves first"
        );
        if root == change.primary {
            ensure!(find(&leaf)?.vendor == primary.vendor, "incomplete group");
        }
    }
    let pair = (owner, &change.member, &change.primary);
    let (before, after) = if change.unlink {
        ensure!(tx.execute("DELETE FROM core_account_registry_identity_links WHERE owner_user_id=? AND member_identity_id=? AND primary_identity_id=?",pair)?==1,"missing edge");
        (&change.primary, &change.member)
    } else {
        tx.execute(
            "INSERT INTO core_account_registry_identity_links VALUES(?,?,?,?)",
            (owner, &change.member, &change.primary, &primary.vendor),
        )?;
        (&change.member, &change.primary)
    };
    ensure!(tx.execute("UPDATE core_account_registry_identities SET revision=revision+1 WHERE owner_user_id=? AND identity_id IN (?,?)",pair)?==2,"missing identity");
    receipt(tx, owner, &change.operation_id, &request, before, after)
}

pub(super) fn detach_revoked(
    tx: &Tx<'_>,
    owner: &str,
    account: &str,
    operation: &str,
) -> Result<()> {
    let mut remove=tx.prepare("DELETE FROM core_account_registry_identity_links
        WHERE owner_user_id=?1 AND EXISTS (SELECT 1 FROM core_account_registry_identities i
        WHERE i.owner_user_id=?1 AND i.source_account_id=?2 AND i.identity_id IN (member_identity_id,primary_identity_id))
        RETURNING member_identity_id,primary_identity_id")?;
    let mut affected = BTreeSet::new();
    for row in remove.query_map((owner, account), |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (member, primary) = row?;
        let request = serde_json::json!({"revocation_operation_id":operation,"account_id":account,"member":member,"primary":primary,"unlink":true});
        receipt(
            tx,
            owner,
            &mint_m("op"),
            &request.to_string(),
            &primary,
            &member,
        )?;
        affected.extend([member, primary]);
    }
    for id in affected {
        ensure!(tx.execute("UPDATE core_account_registry_identities SET revision=revision+1 WHERE owner_user_id=? AND identity_id=?",(owner,id))?==1,"missing identity");
    }
    Ok(())
}

/// Observations add a sibling pool. The unknown meter remains unknown.
pub(super) fn record_verified_pool(
    tx: &Tx<'_>,
    owner: &str,
    account: &str,
    meter: &str,
    observed: i64,
    key: &str,
) -> Result<()> {
    ensure!(
        observed > 0
            && !meter.trim().is_empty()
            && !meter.eq_ignore_ascii_case("unknown")
            && !key.trim().is_empty(),
        "incomplete evidence"
    );
    let entitlement:String=tx.query_row("SELECT p.entitlement_id FROM core_account_registry_provider_accounts p
        JOIN core_account_registry_entitlements e USING(owner_user_id,entitlement_id)
        JOIN core_account_registry_identities i USING(owner_user_id,identity_id,vendor)
        WHERE p.owner_user_id=? AND p.account_id=? AND e.source_account_id=p.account_id AND i.source_account_id=p.account_id",
        (owner,account), |r| r.get(0))?;
    tx.execute(
        "INSERT INTO core_account_registry_quota_pools VALUES(?,?,?,?,1)
        ON CONFLICT(owner_user_id,entitlement_id,meter_kind) DO NOTHING",
        (owner, mint_m("qpl"), &entitlement, meter),
    )?;
    let digest = crate::digest::hex_sha256(&serde_json::to_vec(&(owner, key))?);
    ensure!(tx.execute("INSERT INTO core_account_registry_quota_observation_pools AS v
        SELECT owner_user_id,quota_pool_id,meter_kind,?,? FROM core_account_registry_quota_pools
        WHERE owner_user_id=? AND entitlement_id=? AND meter_kind=?
        ON CONFLICT(owner_user_id,quota_pool_id,meter,observed_at_ms) DO UPDATE
        SET verified_pool_key=excluded.verified_pool_key WHERE v.verified_pool_key=excluded.verified_pool_key",
        (observed,digest,owner,entitlement,meter))?==1,"pool evidence mismatch");
    Ok(())
}

pub(super) fn verified_pools(
    db: &Connection,
    owner: &str,
    account: &str,
    observed: i64,
) -> Result<BTreeMap<String, String>> {
    let mut stmt = db.prepare(
        "SELECT v.meter,v.verified_pool_key FROM core_account_registry_quota_observation_pools v
        JOIN core_account_registry_quota_pools q USING(owner_user_id,quota_pool_id)
        JOIN core_account_registry_entitlements e USING(owner_user_id,entitlement_id)
        JOIN core_account_registry_provider_accounts p USING(owner_user_id,entitlement_id)
        WHERE v.owner_user_id=? AND p.account_id=? AND v.observed_at_ms=? AND q.meter_kind=v.meter
          AND q.meter_kind<>'unknown' AND p.account_id=e.source_account_id",
    )?;
    Ok(stmt
        .query_map((owner, account, observed), |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}
