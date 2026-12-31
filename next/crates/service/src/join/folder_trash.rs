//! A folder batch marks existing rows. It never owns session data. Separate
//! batches survive a parent move, and a single restore leaves the batch.
use super::*;
use rusqlite::{OptionalExtension, Transaction};
use std::collections::BTreeMap;

const CHANGED: &str = "not accepted: the folder or its contents changed, check the list";

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS service_folder_trash(folder TEXT PRIMARY KEY,batch TEXT NOT NULL,since INTEGER NOT NULL,lifted INTEGER NOT NULL,previous_project TEXT) STRICT;
    CREATE TABLE IF NOT EXISTS service_folder_trash_items(session TEXT PRIMARY KEY,batch TEXT NOT NULL,folder TEXT NOT NULL,implicit INTEGER NOT NULL,lifted INTEGER NOT NULL) STRICT;
    CREATE TABLE IF NOT EXISTS service_folder_lifts(batch TEXT NOT NULL,owner TEXT NOT NULL,id TEXT NOT NULL,revision INTEGER NOT NULL,metadata INTEGER NOT NULL,PRIMARY KEY(batch,owner,id)) STRICT;")?;
    Ok(())
}

pub(super) fn check(tx: &Transaction<'_>, offers: &manage::Offers, revision: u64) -> Result<()> {
    ensure!(
        offers.folder_trash && offers.folders && offers.trash,
        "not accepted: folder Trash unavailable"
    );
    let current: u64 = tx.query_row(
        "SELECT coalesce(max(revision),0) FROM service_folder_ops",
        [],
        |r| r.get(0),
    )?;
    ensure!(current == revision, CHANGED);
    Ok(())
}

fn person(who: &Caller) -> Result<&str> {
    let Caller::Person { subject } = who else {
        bail!("person required")
    };
    ensure!(
        Principal::Person(subject.clone()).signed_in(),
        "person required"
    );
    Ok(subject)
}

fn parent(tx: &Transaction<'_>, id: &str) -> Result<Option<String>> {
    Ok(
        tx.query_row("SELECT parent FROM service_folders WHERE id=?", [id], |r| {
            r.get(0)
        })?,
    )
}

fn destination(tx: &Transaction<'_>, mut id: Option<String>) -> Result<Option<String>> {
    for _ in 0..=256 {
        let Some(ref f) = id else { return Ok(None) };
        if !tx
            .prepare("SELECT 1 FROM service_folder_trash WHERE folder=?")?
            .exists([f])?
        {
            return Ok(id);
        }
        id = parent(tx, f)?;
    }
    bail!(CHANGED)
}

fn place(tx: &Transaction<'_>, s: &str, id: Option<&str>) -> Result<()> {
    tx.execute(
        "INSERT OR REPLACE INTO service_places VALUES(?,?)",
        (s, id.unwrap_or("")),
    )?;
    Ok(())
}

pub(super) fn restore_one(tx: &Transaction<'_>, s: &str) -> Result<()> {
    if manage::trashed(tx, s)?.is_none() {
        return Ok(());
    }
    let folder:Option<String>=tx.query_row("SELECT p.folder FROM service_places p JOIN service_folder_trash t ON p.folder=t.folder WHERE p.session=?",[s],|r|r.get(0)).optional()?;
    if folder.is_some() {
        place(tx, s, destination(tx, folder)?.as_deref())?;
        tx.execute("INSERT INTO service_folder_ops(operation,intent) VALUES('restore/'||hex(randomblob(16)),'')",[])?;
    }
    tx.execute(
        "DELETE FROM service_folder_trash_items WHERE session=?",
        [s],
    )?;
    Ok(())
}

type Members = BTreeMap<String, (String, bool)>;

fn members(tx: &Transaction<'_>, folders: &[String]) -> Result<Members> {
    let projects: BTreeMap<String, String> = tx
        .prepare("SELECT project,id FROM service_folders WHERE project IS NOT NULL")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut found = Members::new();
    let mut query=tx.prepare("SELECT s.session,p.folder,s.registration FROM service_sessions s LEFT JOIN service_places p USING(session) WHERE s.session NOT IN (SELECT session FROM service_trash)")?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let explicit: Option<String> = row.get(1)?;
        let implicit = explicit.is_none();
        let id = if let Some(f) = explicit {
            Some(f)
        } else if projects.is_empty() {
            None
        } else {
            let reg: Registration = serde_json::from_slice(row.get_ref(2)?.as_blob()?)?;
            projects
                .get(reg.project().unwrap_or(&reg.provider))
                .cloned()
        };
        if let Some(f) = id.filter(|f| folders.contains(f)) {
            found.insert(row.get(0)?, (f, implicit));
        }
    }
    Ok(found)
}

fn owns(tx: &Transaction<'_>, s: &str, subject: &str) -> Result<()> {
    let reg = Joined::registration_in(tx, s)?.context(CHANGED)?;
    ensure!(
        reg.owner.managed_by(&Principal::Person(subject.into())),
        "not accepted: person required"
    );
    Ok(())
}

pub(super) fn take(
    tx: &Transaction<'_>,
    service: &Joined,
    who: &Caller,
    q: &FolderTrash,
    batch: &str,
) -> Result<()> {
    let subject = person(who)?;
    let only = q.only == Some(true);
    let dest = parent(tx, &q.id)?;
    let folders:Vec<String>=tx.prepare("WITH RECURSIVE tree(id) AS (SELECT ?1 UNION SELECT f.id FROM tree t JOIN service_folders f ON f.parent=t.id WHERE NOT ?2 AND f.id NOT IN (SELECT folder FROM service_folder_trash)) SELECT id FROM tree")?
        .query_map((&q.id,only),|r|r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let since = trash_waits::fresh(tx, (service.now)())?;
    if only {
        lift(tx, subject, &q.id, batch, &dest)?;
    }
    for (s, (folder, implicit)) in members(tx, &folders)? {
        owns(tx, &s, subject)?;
        if only {
            place(tx, &s, dest.as_deref())?;
        } else {
            ensure!(
                !tx.prepare(
                    "SELECT 1 FROM agent_calls WHERE (caller=?1 OR child=?1) AND state='open'"
                )?
                .exists([&s])?,
                "not accepted: a call is running"
            );
            let turn = Journal::read_in(tx, &key(&s), None)?.context(CHANGED)?;
            let state: Value = serde_json::from_str(&turn.proposal.state)?;
            background::before_trash(tx, &s)?;
            service.check_rest(tx, &s, &state["cursor"])?;
            again::drop_wish(tx, &s)?;
            tx.execute("DELETE FROM service_provider_updates WHERE session=?", [&s])?;
            tx.execute("DELETE FROM service_reloads WHERE session=?", [&s])?;
            tx.execute("INSERT INTO service_trash VALUES(?,?)", (&s, since))?;
            purge::moved(tx, &s, since, batch)?;
            if implicit {
                place(tx, &s, Some(&folder))?;
            }
        }
        tx.execute(
            "INSERT OR REPLACE INTO service_folder_trash_items VALUES(?,?,?,?,?)",
            (&s, batch, folder, implicit, only),
        )?;
    }
    ensure!(
        !tx.prepare("SELECT 1 FROM service_places LIMIT 1 OFFSET 4096")?
            .exists([])?,
        "not accepted: too many sessions in folders"
    );
    for f in folders {
        tx.execute("INSERT INTO service_folder_trash SELECT id,?,?,?,project FROM service_folders WHERE id=?",(batch,since,only,&f))?;
        tx.execute("UPDATE service_folders SET project=NULL WHERE id=?", [f])?;
    }
    Ok(())
}

pub(super) fn back(tx: &Transaction<'_>, who: &Caller, q: &FolderRestore, now: u64) -> Result<()> {
    let subject = person(who)?;
    let (batch, only): (String, bool) = tx
        .query_row(
            "SELECT batch,lifted FROM service_folder_trash WHERE folder=?",
            [&q.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .context(CHANGED)?;
    let dest = destination(tx, parent(tx, &q.id)?)?;
    let undo = q.receipt.is_some();
    if let Some(receipt) = &q.receipt {
        ensure!(
            only && receipt == &batch && dest == parent(tx, &q.id)?,
            CHANGED
        );
        unlift(tx, subject, &q.id, &batch, &dest)?;
    }
    tx.execute(
        "UPDATE service_folders SET parent=? WHERE id=?",
        (&dest, &q.id),
    )?;
    let folders:Vec<String>=tx.prepare("WITH RECURSIVE tree(id) AS (SELECT ?1 UNION SELECT f.id FROM tree t JOIN service_folders f ON f.parent=t.id JOIN service_folder_trash m ON m.folder=f.id AND m.batch=?2) SELECT id FROM tree")?
        .query_map((&q.id,&batch),|r|r.get(0))?.collect::<rusqlite::Result<_>>()?;
    for f in folders {
        // A new binding made while the folder was in Trash wins.
        let rebound=tx.execute("UPDATE OR IGNORE service_folders SET project=(SELECT previous_project FROM service_folder_trash WHERE folder=?1) WHERE id=?1",[&f])?==1;
        let mut stmt = tx.prepare(
            "SELECT session,implicit FROM service_folder_trash_items WHERE batch=? AND folder=?",
        )?;
        for row in stmt.query_map((&batch, &f), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))
        })? {
            let (s, implicit) = row?;
            owns(tx, &s, subject)?;
            if undo {
                ensure!(
                    manage::trashed(tx, &s)?.is_none()
                        && tx
                            .prepare("SELECT 1 FROM service_places WHERE session=? AND folder=?")?
                            .exists((&s, dest.as_deref().unwrap_or("")))?,
                    CHANGED
                );
                place(tx, &s, Some(&f))?;
            } else if !only {
                ensure!(
                    tx.execute("DELETE FROM service_trash WHERE session=?", [&s])? == 1,
                    CHANGED
                );
                purge::back(tx, &s, now)?;
            }
            if implicit && undo && rebound {
                tx.execute("DELETE FROM service_places WHERE session=?", [&s])?;
            }
        }
        tx.execute(
            "DELETE FROM service_folder_trash_items WHERE batch=? AND folder=?",
            (&batch, &f),
        )?;
        tx.execute("DELETE FROM service_folder_trash WHERE folder=?", [&f])?;
    }
    tx.execute("DELETE FROM service_folder_lifts WHERE batch=?", [batch])?;
    Ok(())
}

// A folder-only receipt records the direct children moved by this operation.
// Empty owner denotes a shared subfolder. Drafts retain their own owner.
fn lift(
    tx: &Transaction<'_>,
    subject: &str,
    id: &str,
    batch: &str,
    dest: &Option<String>,
) -> Result<()> {
    tx.execute("INSERT INTO service_folder_lifts SELECT ?,'',id,0,0 FROM service_folders WHERE parent=? AND id NOT IN (SELECT folder FROM service_folder_trash)",(batch,id))?;
    tx.execute("UPDATE service_folders SET parent=? WHERE id IN (SELECT id FROM service_folder_lifts WHERE batch=? AND owner='')",(dest,batch))?;
    let mut stmt=tx.prepare("SELECT owner,id FROM library_documents WHERE json_extract(CAST(metadata AS TEXT),'$.parent_id')=?")?;
    let ids = stmt
        .query_map([id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(ids.len() <= 4096, "not accepted: too many drafts");
    for (owner, key) in ids {
        let mut doc = library::document(tx, &owner, &key)?.context(CHANGED)?;
        if doc.deleted {
            continue;
        }
        ensure!(subject == owner, "not accepted: another person's drafts");
        doc.parent_id = dest.clone();
        doc.metadata_revision += 1;
        doc.revision += 1;
        library::save(tx, &owner, &doc)?;
        tx.execute(
            "INSERT INTO service_folder_lifts VALUES(?,?,?,?,?)",
            (batch, &owner, key, doc.revision, doc.metadata_revision),
        )?;
    }
    Ok(())
}

pub(super) fn lifted(tx: &Transaction<'_>, batch: &str, who: &Caller) -> Result<Vec<LiftedDraft>> {
    Ok(tx.prepare("SELECT id,revision,metadata FROM service_folder_lifts WHERE batch=? AND owner=? ORDER BY id")?
    .query_map((batch,person(who)?),|r|Ok(LiftedDraft{id:r.get(0)?,revision:r.get(1)?,metadata_revision:r.get(2)?}))?.collect::<rusqlite::Result<_>>()?)
}

fn unlift(
    tx: &Transaction<'_>,
    subject: &str,
    id: &str,
    batch: &str,
    dest: &Option<String>,
) -> Result<()> {
    let mut stmt =
        tx.prepare("SELECT owner,id,metadata FROM service_folder_lifts WHERE batch=?")?;
    for row in stmt.query_map([batch], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })? {
        let (owner, key, metadata) = row?;
        if owner.is_empty() {
            ensure!(tx.execute("UPDATE service_folders SET parent=? WHERE id=? AND parent IS ? AND id NOT IN (SELECT folder FROM service_folder_trash)",(id,key,dest))?==1,CHANGED);
        } else {
            ensure!(subject == owner, CHANGED);
            let mut doc = library::document(tx, &owner, &key)?.context(CHANGED)?;
            ensure!(
                !doc.deleted && doc.metadata_revision == metadata && &doc.parent_id == dest,
                CHANGED
            );
            doc.parent_id = Some(id.into());
            doc.metadata_revision += 1;
            doc.revision += 1;
            library::save(tx, &owner, &doc)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_only_draft_undo_keeps_edits_and_checks_placement() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        folders::install(&tx)?;
        library::install(&tx)?;
        let who = Caller::Person {
            subject: "person".into(),
        };
        let doc = serde_json::from_value(json!({
            "id":"_note","kind":"document","title":"Note","parent_id":"work",
            "body":"first","revision":1,"body_revision":1,"metadata_revision":1,
            "updated_at_ms":1,"deleted":false
        }))?;
        library::save(&tx, "person", &doc)?;
        lift(&tx, "person", "work", "batch", &None)?;
        let receipt = lifted(&tx, "batch", &who)?;
        assert_eq!(receipt[0].metadata_revision, 2);
        let mut moved = library::document(&tx, "person", "_note")?.context("missing")?;
        assert!(moved.parent_id.is_none());
        moved.body = "second".into();
        moved.body_revision += 1;
        moved.revision += 1;
        library::save(&tx, "person", &moved)?;
        assert!(unlift(&tx, "other", "work", "batch", &None).is_err());
        unlift(&tx, "person", "work", "batch", &None)?;
        let restored = library::document(&tx, "person", "_note")?.context("missing")?;
        assert_eq!(restored.body, "second");
        assert_eq!(restored.parent_id.as_deref(), Some("work"));
        assert!(unlift(&tx, "person", "work", "batch", &None).is_err());
        Ok(())
    }
}
