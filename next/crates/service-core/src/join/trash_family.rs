//! Membership belongs to two specific moves. A second move in the same
//! millisecond, or another child of the same parent, cannot inherit an Undo.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

pub(super) fn root(tx: &Transaction<'_>, s: &str) -> Result<Option<u64>> {
    Ok(tx
        .kept_row(
            "SELECT m.root_version FROM service_trash_children m
        JOIN service_trash_moves c ON c.version=m.child_version AND c.session=m.session
        JOIN service_trash_moves p ON p.version=m.root_version
        JOIN service_trash t ON t.session=p.session AND t.since=p.since
        WHERE m.session=?",
            [s],
            |r| r.get(0),
        )
        .optional()?)
}

fn owns(tx: &Transaction<'_>, s: &str, caller: &Principal) -> Result<()> {
    let reg = Joined::registration_in(tx, s)?.context("not accepted: missing child")?;
    ensure!(
        reg.owner.managed_by(caller),
        "not accepted: person required"
    );
    Ok(())
}

fn active(tx: &Transaction<'_>, s: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached(
            "SELECT 1 FROM agent_calls WHERE (caller=?1 OR child=?1)
             AND state IN ('open','unclear','needs_person')",
        )?
        .exists([s])?)
}

/// The sessions of its calls that are not in the Trash, also those of theirs.
pub(super) fn called(tx: &Transaction<'_>, parent: &str) -> Result<Vec<String>> {
    Ok(tx
        .prepare_cached(
            "WITH RECURSIVE tree(id) AS (SELECT ?1
             UNION SELECT a.child FROM agent_calls a JOIN tree t ON a.caller=t.id)
             SELECT id FROM tree WHERE id<>?1 AND id NOT IN (SELECT session FROM service_trash)
             AND EXISTS(SELECT 1 FROM service_sessions WHERE session=id) ORDER BY id",
        )?
        .query_map([parent], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

impl Joined {
    pub(super) fn take_children(
        &self,
        tx: &Transaction<'_>,
        who: &Principal,
        parent: &str,
        since: u64,
    ) -> Result<()> {
        // The original sidebar folds unfiled forks under their source. An
        // explicit placement elsewhere or Detach starts a separate subtree.
        let reg = Self::registration_in(tx, parent)?.context("missing parent")?;
        let folder: String = tx.query_row(
            "SELECT coalesce((SELECT folder FROM service_places WHERE session=?1),
                             (SELECT id FROM service_folders WHERE project=?2),'')",
            (parent, reg.project().unwrap_or(&reg.provider)),
            |row| row.get(0),
        )?;
        self.take(tx, who, parent, since, family(tx, parent, &folder)?)
    }

    /// The sessions of its calls. While one of them is at work, none goes along,
    /// and a deletion says that.
    pub(super) fn take_called(
        &self,
        tx: &Transaction<'_>,
        who: &Principal,
        parent: &str,
        called: Vec<String>,
    ) -> Result<()> {
        let since = tx.query_row(
            "SELECT since FROM service_trash WHERE session=?",
            [parent],
            |r| r.get(0),
        )?;
        for s in called.iter().map(String::as_str).chain([parent]) {
            if active(tx, s)? {
                return Ok(());
            }
        }
        self.take(tx, who, parent, since, called)
    }

    fn take(
        &self,
        tx: &Transaction<'_>,
        who: &Principal,
        parent: &str,
        since: u64,
        group: Vec<String>,
    ) -> Result<()> {
        let root = purge::version(tx, parent)?.context("missing move")?;
        ensure!(group.len() <= 1000, "not accepted: too many child sessions");
        for child in group {
            let s = child.as_str();
            owns(tx, s, who)?;
            ensure!(
                !active(tx, s)?,
                "not accepted: a call is still active or needs review"
            );
            if s == parent {
                continue;
            }
            let turn = Journal::read_in(tx, &key(s), None)?
                .context("not accepted: missing child history")?;
            let state: Value = serde_json::from_str(&turn.proposal.state)?;
            self.check_rest(tx, s, &state["cursor"])?;
            again::drop_wish(tx, s)?;
            tx.execute("DELETE FROM service_provider_updates WHERE session=?", [s])?;
            tx.execute("DELETE FROM service_reloads WHERE session=?", [s])?;
            tx.execute("INSERT INTO service_trash VALUES(?,?)", (s, since))?;
            purge::along(tx, s, since, root)?;
        }
        Ok(())
    }
}

pub(super) fn restore(tx: &Transaction<'_>, who: &Principal, parent: &str, now: u64) -> Result<()> {
    let Some(version) = purge::version(tx, parent)? else {
        return Ok(());
    };
    let children = tx
        .prepare(
            "SELECT c.session FROM service_trash_children c
        JOIN service_trash_moves m ON m.version=c.child_version AND m.session=c.session
        JOIN service_trash t ON t.session=m.session AND t.since=m.since
        WHERE c.root_version=?",
        )?
        .query_map([version], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    for s in children {
        owns(tx, &s, who)?;
        folder_trash::restore_one(tx, &s)?;
        tx.execute("DELETE FROM service_trash WHERE session=?", [&s])?;
        purge::back(tx, &s, now)?;
    }
    Ok(())
}

fn family(tx: &Transaction<'_>, parent: &str, folder: &str) -> Result<Vec<String>> {
    let mut query = tx.prepare(
            "WITH RECURSIVE links(session,source) AS (
              SELECT session,source FROM service_forks
              UNION ALL SELECT session,json_extract(CAST(registration AS TEXT),'$.delegation.planner')
                FROM service_sessions
            ), tree(id) AS (
              SELECT ?1
              UNION SELECT a.child FROM agent_calls a JOIN tree t ON a.caller=t.id
                WHERE NOT EXISTS(SELECT 1 FROM service_trash WHERE session=a.child)
                  AND EXISTS(SELECT 1 FROM service_sessions WHERE session=a.child)
              UNION SELECT f.session FROM links f JOIN tree t ON f.source=t.id
                WHERE NOT EXISTS(SELECT 1 FROM service_trash WHERE session=f.session)
                  AND NOT EXISTS(SELECT 1 FROM service_detached WHERE session=f.session)
                  AND NOT EXISTS(SELECT 1 FROM service_places WHERE session=f.session AND folder<>?2)
                  AND NOT EXISTS(SELECT 1 FROM agent_calls WHERE child=f.session)
            ) SELECT id FROM tree ORDER BY id",
        )?;
    let group = query
        .query_map((parent, folder), |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;

    Ok(group)
}

#[test]
fn delegation_follows_the_same_folder_and_detach_rules_as_a_fork() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    tx.execute_batch(
        "CREATE TABLE service_sessions(session,registration);
        CREATE TABLE service_forks(session,source);
        CREATE TABLE agent_calls(child,caller);
        CREATE TABLE service_trash(session);
        CREATE TABLE service_detached(session);
        CREATE TABLE service_places(session,folder);
        INSERT INTO service_forks VALUES('fork','parent');
        INSERT INTO agent_calls VALUES('call','parent'),('half-deleted','parent');
        INSERT INTO service_places VALUES('moved','other');
        INSERT INTO service_detached VALUES('detached');
        INSERT INTO service_sessions VALUES('call','{}');
        INSERT INTO service_trash VALUES('gone');",
    )?;
    for child in ["delegate", "nested", "moved", "detached", "gone"] {
        let planner = if child == "nested" {
            "delegate"
        } else {
            "parent"
        };
        tx.execute(
            "INSERT INTO service_sessions VALUES(?,?)",
            (
                child,
                serde_json::to_vec(&serde_json::json!({"delegation":{"planner":planner}}))?,
            ),
        )?;
    }
    assert_eq!(
        family(&tx, "parent", "home")?,
        ["call", "delegate", "fork", "nested", "parent"]
    );
    Ok(())
}
