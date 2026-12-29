//! How long the drafts and folders in Trash have waited, as `purge` counts it
//! for the sessions, and what of all three can only go together. A row counts
//! for the state its mark names. Any other state begins again at nothing.
use super::*;
use rusqlite::{OptionalExtension, Transaction};
use std::collections::{BTreeMap, BTreeSet};

const DRAFT: &str = "draft";
const FOLDER: &str = "folder";

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_trash_waits(kind TEXT NOT NULL,owner TEXT NOT NULL,
         id TEXT NOT NULL,folder TEXT NOT NULL,mark TEXT NOT NULL,waited INTEGER NOT NULL,
         PRIMARY KEY(kind,owner,id)) STRICT;",
    )?;
    Ok(())
}

/// The drafts of a person that are in Trash, each with the time of its move. One
/// that is not deleted itself is there as long as its folder is.
const DRAFTS: &str = "SELECT d.owner owner,d.id id,d.revision revision,d.parent parent,d.deleted deleted,
      CASE WHEN d.deleted THEN d.since ELSE t.since END since,t.batch batch
    FROM (SELECT owner,id,json_extract(m,'$.revision') revision,coalesce(json_extract(m,'$.parent_id'),'') parent,
      coalesce(json_extract(m,'$.deleted'),0) deleted,json_extract(m,'$.trashed_at_ms') since
      FROM (SELECT owner,id,CAST(metadata AS TEXT) m FROM library_documents)) d
    LEFT JOIN service_folder_trash t ON t.folder=d.parent
    WHERE CASE WHEN d.deleted THEN d.since ELSE t.since END IS NOT NULL";

/// The time of the move that has this folder in Trash.
pub(super) fn since(tx: &Transaction<'_>, folder: &str) -> Result<Option<i64>> {
    Ok(tx
        .query_row(
            "SELECT since FROM service_folder_trash WHERE folder=?",
            [folder],
            |r| r.get(0),
        )
        .optional()?)
}

/// A draft in a folder is named by the time of the folder's move only, so two
/// moves never have the same one, also when they come in one millisecond.
pub(super) fn fresh(tx: &Transaction<'_>, now: u64) -> Result<u64> {
    let last: Option<u64> = tx
        .query_row(
            "SELECT waited FROM service_trash_waits WHERE kind='last'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let now = match last {
        Some(last) if last >= now => last.checked_add(1).context("Trash move number exhausted")?,
        _ => now,
    };
    tx.execute(
        "INSERT OR REPLACE INTO service_trash_waits VALUES('last','','','','',?)",
        [now],
    )?;
    Ok(now)
}

pub(super) type Key = (&'static str, String, String);
/// What is in Trash beside the sessions, and in which state.
pub(super) type Held = BTreeMap<Key, String>;

fn rows(tx: &Transaction<'_>, offers: &manage::Offers) -> Result<BTreeMap<Key, (String, String)>> {
    let mut found = BTreeMap::new();
    if offers.folders && offers.folder_trash {
        let mut query = tx.prepare("SELECT folder,batch||':'||since FROM service_folder_trash")?;
        for row in query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))? {
            let (id, mark) = row?;
            found.insert((FOLDER, String::new(), id.clone()), (id, mark));
        }
    }
    if offers.draft_library {
        let mut query = tx.prepare(&format!(
            "SELECT owner,id,parent,revision||':'||since||':'||CASE WHEN deleted THEN '' ELSE batch END FROM ({DRAFTS})"
        ))?;
        for row in query.query_map([], |r| {
            Ok(((DRAFT, r.get(0)?, r.get(1)?), (r.get(2)?, r.get(3)?)))
        })? {
            let (key, value) = row?;
            found.insert(key, value);
        }
    }
    Ok(found)
}

pub(super) fn held(tx: &Transaction<'_>, offers: &manage::Offers) -> Result<Held> {
    Ok(rows(tx, offers)?
        .into_iter()
        .map(|(key, (_, mark))| (key, mark))
        .collect())
}

/// Credits this time to what was there before it and is still the same.
pub(super) fn count(
    tx: &Transaction<'_>,
    offers: &manage::Offers,
    there: &Held,
    passed: u64,
) -> Result<()> {
    let now = rows(tx, offers)?;
    let known = tx
        .prepare("SELECT kind,owner,id FROM service_trash_waits WHERE kind IN ('draft','folder')")?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (kind, owner, id) in known {
        let kind = if kind == DRAFT { DRAFT } else { FOLDER };
        let key = (kind, owner, id);
        if !now.contains_key(&key) {
            tx.execute(
                "DELETE FROM service_trash_waits WHERE kind=? AND owner=? AND id=?",
                (key.0, &key.1, &key.2),
            )?;
        }
    }
    for (key, (folder, mark)) in &now {
        let more = if there.get(key) == Some(mark) {
            passed
        } else {
            0
        };
        tx.execute(
            "INSERT INTO service_trash_waits VALUES(?1,?2,?3,?4,?5,0) ON CONFLICT(kind,owner,id) DO UPDATE
             SET waited=CASE WHEN mark=?5 THEN waited+?6 ELSE 0 END,mark=?5,folder=?4",
            (key.0, &key.1, &key.2, folder, mark, more),
        )?;
    }
    Ok(())
}

/// What waited at least so long in the state that it has now.
pub(super) fn due(tx: &Transaction<'_>, offers: &manage::Offers, wait: u64) -> Result<Held> {
    let mut now = held(tx, offers)?;
    let mut query = tx.prepare(
        "SELECT 1 FROM service_trash_waits WHERE kind=? AND owner=? AND id=? AND mark=? AND waited>=?",
    )?;
    let mut keep = BTreeSet::new();
    for (key, mark) in &now {
        if query.exists((key.0, &key.1, &key.2, mark, wait))? {
            keep.insert(key.clone());
        }
    }
    now.retain(|key, _| keep.contains(key));
    Ok(now)
}

pub(super) fn folder(id: &str) -> Key {
    (FOLDER, String::new(), id.into())
}

/// Folders and sessions of which none can go by time without the others.
#[derive(Default)]
pub(super) struct Unit {
    pub sessions: BTreeSet<String>,
    pub folders: BTreeSet<String>,
}

fn list(tx: &Transaction<'_>, sql: &str, of: &str) -> Result<Vec<String>> {
    Ok(tx
        .prepare_cached(sql)?
        .query_map([of], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// The folder that took this session along, if it did.
pub(super) fn holder(tx: &Transaction<'_>, s: &str) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT folder FROM service_folder_trash_items WHERE session=? AND lifted=0",
            [s],
            |r| r.get(0),
        )
        .optional()?)
}

/// The folder in Trash that no other one in Trash holds.
fn top(tx: &Transaction<'_>, folder: &str) -> Result<String> {
    Ok(tx.query_row(
        "WITH RECURSIVE up(id,n) AS (SELECT ?1,0 UNION SELECT f.parent,n+1 FROM up
           JOIN service_folders f ON f.id=up.id JOIN service_folder_trash t ON t.folder=f.parent WHERE n<256)
         SELECT id FROM up ORDER BY n DESC LIMIT 1",
        [folder],
        |r| r.get(0),
    )?)
}

/// Everything that goes with this session or folder: the whole folder above it
/// with all that is filed there, and what is tied to any of these by calls.
pub(super) fn unit(
    tx: &Transaction<'_>,
    session: Option<&str>,
    folder: Option<&str>,
) -> Result<Unit> {
    let mut unit = Unit::default();
    let mut sessions: Vec<String> = session.into_iter().map(Into::into).collect();
    let mut folders: Vec<String> = folder
        .map(|f| top(tx, f))
        .transpose()?
        .into_iter()
        .collect();
    loop {
        if let Some(s) = sessions.pop() {
            if unit.sessions.contains(&s) {
                continue;
            }
            for one in purge::circle(tx, &s)? {
                if unit.sessions.insert(one.clone())
                    && let Some(folder) = holder(tx, &one)?
                {
                    folders.push(top(tx, &folder)?);
                }
            }
        } else if let Some(f) = folders.pop() {
            if !unit.folders.insert(f.clone()) {
                continue;
            }
            folders.extend(list(
                tx,
                "SELECT f.id FROM service_folders f JOIN service_folder_trash t ON t.folder=f.id WHERE f.parent=?",
                &f,
            )?);
            sessions.extend(list(
                tx,
                "SELECT session FROM service_places WHERE folder=?1
                 UNION SELECT session FROM service_folder_trash_items WHERE folder=?1 AND lifted=0",
                &f,
            )?);
        } else {
            return Ok(unit);
        }
    }
}

/// How long the last one beside the sessions waited. None: there is nothing else.
pub(super) fn least(tx: &Transaction<'_>, folders: &BTreeSet<String>) -> Result<Option<u64>> {
    let mut least = None;
    for f in folders {
        let ms: u64 = tx.query_row(
            "SELECT coalesce((SELECT min(waited) FROM service_trash_waits WHERE folder=?1 AND kind IN ('draft','folder')),0)",
            [f],
            |r| r.get(0),
        )?;
        least = Some(least.map_or(ms, |l: u64| l.min(ms)));
    }
    Ok(least)
}

/// What the end of the waiting time deletes in one commit.
#[derive(Default)]
pub(super) struct Swept {
    /// Every draft and folder in it, in the state that waited.
    pub held: Held,
    pub drafts: BTreeMap<String, Vec<TrashDraft>>,
    pub folders: Option<FolderPlan>,
}

/// None: a name that no plan can hold. It stays and stops nothing else.
fn draft(id: &str, revision: u64, since: u64) -> Option<TrashDraft> {
    serde_json::from_value(json!({"id":id,"revision":revision,"trashed_ms":since})).ok()
}

/// The plan for these folders, or none while something in them is not due.
pub(super) fn sweep(
    tx: &Transaction<'_>,
    folders: &BTreeSet<String>,
    due: &Held,
) -> Result<Option<Swept>> {
    let mut plan = Swept::default();
    let mut items = Vec::new();
    for f in folders {
        let key = folder(f);
        let Some(mark) = due.get(&key) else {
            return Ok(None);
        };
        plan.held.insert(key, mark.clone());
        items.push(tx.query_row(
            "SELECT folder,batch,since FROM service_folder_trash WHERE folder=?",
            [f],
            |r| Ok(json!({"id":r.get::<_, String>(0)?,"batch":r.get::<_, String>(1)?,"trashed_ms":r.get::<_, u64>(2)?})),
        )?);
        let mut query = tx.prepare(&format!(
            "SELECT owner,id,revision,since FROM ({DRAFTS}) WHERE parent=? ORDER BY owner,id"
        ))?;
        for row in query.query_map([f], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get(2)?,
                r.get(3)?,
            ))
        })? {
            let (owner, id, revision, since) = row?;
            let key = (DRAFT, owner.clone(), id.clone());
            let Some(mark) = due.get(&key) else {
                return Ok(None);
            };
            plan.held.insert(key, mark.clone());
            let Some(draft) = draft(&id, revision, since) else {
                return Ok(None);
            };
            plan.drafts.entry(owner).or_default().push(draft);
        }
    }
    if !items.is_empty() {
        let revision: u64 = tx.query_row(
            "SELECT coalesce(max(revision),0) FROM service_folder_ops",
            [],
            |r| r.get(0),
        )?;
        plan.folders = Some(serde_json::from_value(
            json!({"revision":revision,"items":items}),
        )?);
    }
    Ok(Some(plan))
}

/// Drafts that were deleted themselves wait for nothing else.
pub(super) fn loose(tx: &Transaction<'_>, due: &Held) -> Result<Vec<Swept>> {
    let mut plans = Vec::new();
    let mut query = tx.prepare(&format!(
        "SELECT revision,since FROM ({DRAFTS}) WHERE owner=? AND id=? AND deleted"
    ))?;
    for (key, mark) in due.iter().filter(|(key, _)| key.0 == DRAFT) {
        let row: Option<(u64, u64)> = query
            .query_row((&key.1, &key.2), |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let Some(draft) = row.and_then(|(revision, since)| draft(&key.2, revision, since)) else {
            continue;
        };
        plans.push(Swept {
            held: [(key.clone(), mark.clone())].into(),
            drafts: [(key.1.clone(), vec![draft])].into(),
            folders: None,
        });
    }
    Ok(plans)
}

// Only the legacy presentation needs a wall-clock time. Return elapsed
// durations, bound to the actual move, never another person's draft.
impl Joined {
    pub(crate) fn trash_clocks(&self, subject: &str) -> Result<Vec<Value>> {
        self.db.read_with(|tx| {
            let mut clocks = Vec::new();
            let mut times = BTreeMap::new();
            let mut bounds = BTreeMap::new();
            let mut get = tx.prepare("SELECT waited FROM service_trash_waits
                WHERE kind=? AND owner=? AND id=? AND mark=?")?;
            for ((kind, owner, id), (folder, mark)) in rows(tx, &self.offers)? {
                let elapsed: u64 = get.query_row((kind,&owner,&id,&mark),|r|r.get(0)).optional()?.unwrap_or(0);
                if kind == FOLDER {
                    times.insert(id.clone(), (since(tx,&id)?,elapsed));
                } else if let Some((rev, rest)) = mark.split_once(':')
                    && let Some((at, "")) = rest.split_once(':') {
                    if owner == subject {
                        clocks.push(json!({"draft":id,"revision":rev.parse::<u64>()?,"at":at.parse::<u64>()?,"waited":elapsed}));
                    }
                }
                if !folder.is_empty() {
                    let value = bounds.entry(folder).or_insert(elapsed);
                    *value = (*value).min(elapsed);
                }
            }
            while let Some((id,_)) = times.first_key_value() {
                let group = unit(tx,None,Some(id))?;
                ensure!(group.folders.contains(id), "incomplete folder group");
                let mut waited = group.folders.iter().filter_map(|f|bounds.get(f)).copied().min().unwrap_or(0);
                for session in group.sessions {
                    waited = waited.min(purge::waited(tx,&session)?.unwrap_or(0));
                }
                for f in group.folders {
                    if let Some((at,_))=times.remove(&f) {
                        clocks.push(json!({"folder":f,"at":at,"waited":waited}));
                    }
                }
            }
            Ok(clocks)
        })
    }
}
