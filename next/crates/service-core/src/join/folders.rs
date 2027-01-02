//! The arrangement of the session list: folders, which session is in which,
//! and both orders. One for the person, the same on every device. An older
//! release ignores these tables and shows all sessions at the top.
use super::*;
use rusqlite::{OptionalExtension, Transaction};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

const FOLDERS: usize = 256;
const PLACES: usize = 4096;
const NAME: usize = 80;
const GONE: &str = "not accepted: this folder no longer exists";
/// A session at the top although its project has a folder.
const TOP: &str = "";

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_folders(id TEXT PRIMARY KEY,name TEXT NOT NULL,parent TEXT,position INTEGER NOT NULL,project TEXT UNIQUE) STRICT;
         CREATE TABLE IF NOT EXISTS service_places(session TEXT PRIMARY KEY,folder TEXT NOT NULL) STRICT;
         CREATE TABLE IF NOT EXISTS service_orders(name TEXT PRIMARY KEY,keys TEXT NOT NULL) STRICT;
         CREATE TABLE IF NOT EXISTS service_folder_ops(revision INTEGER PRIMARY KEY AUTOINCREMENT,operation TEXT NOT NULL UNIQUE,intent TEXT NOT NULL) STRICT;",
    )?;
    folder_trash::install(tx)?;
    folder_defaults::install(tx)?;
    sidebar::install(tx)?;
    Ok(())
}

fn order(tx: &Transaction<'_>, name: &str) -> Result<Vec<String>> {
    let keys: Option<String> = tx
        .query_row(
            "SELECT keys FROM service_orders WHERE name=?",
            [name],
            |r| r.get(0),
        )
        .optional()?;
    Ok(keys.map_or(Ok(vec![]), |keys| serde_json::from_str(&keys))?)
}

fn read(tx: &Transaction<'_>, offers: &manage::Offers) -> Result<Folders> {
    let mut folders: Vec<Folder> = tx
        .prepare("SELECT id,name,parent,project,t.since,t.batch FROM service_folders f LEFT JOIN service_folder_trash t ON t.folder=f.id ORDER BY position,id")?
        .query_map([], |r| {
            Ok(Folder {
                trashed_ms:r.get(4)?,trash_batch:r.get(5)?,defaults: None,
                id: r.get(0)?,
                name: r.get(1)?,
                parent: r.get(2)?,
                project: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    if offers.folder_defaults {
        for f in &mut folders {
            f.defaults = folder_defaults::read(tx, &f.id)?;
        }
    }
    let places = tx
        .prepare("SELECT session,nullif(folder,'') FROM service_places ORDER BY session")?
        .query_map([], |r| {
            Ok(FolderPlace {
                session: r.get(0)?,
                folder: r.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Folders {
        lifted_drafts: None,
        detached: if offers.sidebar_detach {
            Some(sidebar::list(tx)?)
        } else {
            None
        },
        revision: tx.query_row(
            "SELECT coalesce(max(revision),0) FROM service_folder_ops",
            [],
            |r| r.get(0),
        )?,
        folders,
        places,
        sessions: order(tx, "sessions")?,
        rows: order(tx, "rows")?,
    })
}

fn name(given: &str) -> Result<&str> {
    let name = given.trim();
    ensure!(
        !name.is_empty() && name.chars().count() <= NAME,
        "not accepted: a folder name has 1 to {NAME} characters"
    );
    ensure!(
        !name.contains(char::is_control) && manage::readable(name),
        "not accepted: the name has hidden characters only, or changes the text direction"
    );
    Ok(name)
}

fn exists(tx: &Transaction<'_>, folder: Option<&Id>) -> Result<()> {
    if let Some(id) = folder {
        ensure!(
            tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM service_folders WHERE id=? AND id NOT IN (SELECT folder FROM service_folder_trash))",
                [id],
                |r| r.get::<_, bool>(0)
            )?,
            GONE
        );
    }
    Ok(())
}

/// Behind the last folder beside it.
fn next(tx: &Transaction<'_>, parent: Option<&Id>) -> Result<i64> {
    Ok(tx.kept_row(
        "SELECT coalesce(max(position),-1)+1 FROM service_folders WHERE parent IS ?",
        [parent],
        |r| r.get(0),
    )?)
}

fn unbound(tx: &Transaction<'_>, id: &str, project: Option<&str>) -> Result<()> {
    ensure!(
        !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_folders WHERE project=? AND id<>?)",
            (project, id),
            |r| r.get::<_, bool>(0)
        )?,
        "not accepted: another folder already has the sessions of this project"
    );
    Ok(())
}

fn apply(tx: &Transaction<'_>, ask: &FolderAsk, service: &Joined, caller: &Caller) -> Result<()> {
    let offers = &service.offers;
    let change = &ask.change;
    let trimmed = |project: &Option<String>| project.as_deref().map(|p| p.trim().to_owned());
    match change {
        FolderChange::FolderTrash(q) => {
            folder_trash::check(tx, offers, q.revision)?;
            exists(tx, Some(&q.id))?;
            folder_trash::take(tx, service, caller, q, &ask.operation)?;
        }
        FolderChange::FolderRestore(q) => {
            folder_trash::check(tx, offers, q.revision)?;
            folder_trash::back(tx, caller, q, (service.now)())?;
        }
        FolderChange::SidebarDetach(q) => {
            ensure!(offers.sidebar_detach, "not accepted: detach unavailable");
            sidebar::detach(tx, q)?;
        }
        FolderChange::FolderCreate(q) => {
            let count: usize =
                tx.query_row("SELECT count(*) FROM service_folders", [], |r| r.get(0))?;
            ensure!(count < FOLDERS, "not accepted: there are too many folders");
            exists(tx, q.parent.as_ref())?;
            let project = trimmed(&q.project);
            unbound(tx, &q.id, project.as_deref())?;
            let added = tx.execute(
                "INSERT OR IGNORE INTO service_folders VALUES(?,?,?,?,?)",
                (
                    &q.id,
                    name(&q.name)?,
                    &q.parent,
                    next(tx, q.parent.as_ref())?,
                    project,
                ),
            )?;
            ensure!(added == 1, "not accepted: this folder exists already");
            tx.execute(
                "DELETE FROM service_folder_defaults WHERE folder=?",
                [&q.id],
            )?;
            if let Some(values) = &q.defaults {
                folder_defaults::update(tx, &q.id, values, &[], offers.folder_defaults)?;
            }
        }
        FolderChange::FolderDefaults(q) => {
            exists(tx, Some(&q.id))?;
            folder_defaults::update(tx, &q.id, &q.values, &q.inherit, offers.folder_defaults)?;
        }
        FolderChange::FolderRename(q) => {
            exists(tx, Some(&q.id))?;
            tx.execute(
                "UPDATE service_folders SET name=? WHERE id=?",
                (name(&q.name)?, &q.id),
            )?;
        }
        FolderChange::FolderMove(q) => {
            exists(tx, Some(&q.id))?;
            exists(tx, q.parent.as_ref())?;
            let inside: bool = tx.query_row(
                "WITH RECURSIVE up(id) AS (SELECT ?1 UNION
 SELECT f.parent FROM up JOIN service_folders f ON f.id=up.id WHERE f.parent IS NOT NULL)
 SELECT EXISTS(SELECT 1 FROM up WHERE id=?2)",
                (&q.parent, &q.id),
                |r| r.get(0),
            )?;
            ensure!(!inside, "not accepted: a folder cannot be inside itself");
            tx.execute(
                "UPDATE service_folders SET parent=?,position=? WHERE id=?",
                (&q.parent, next(tx, q.parent.as_ref())?, &q.id),
            )?;
        }
        FolderChange::FolderSort(q) => {
            let beside: Vec<Id> = tx
                .prepare("SELECT id FROM service_folders WHERE parent IS ? ORDER BY position,id")?
                .query_map([&q.parent], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            // Another device can have added or taken a folder meanwhile. The
            // named ones change places, all others stay where they are.
            let mut named = Vec::<&Id>::new();
            for id in &q.order {
                if beside.contains(id) && !named.contains(&id) {
                    named.push(id);
                }
            }
            let mut moved = named.iter().copied();
            for (position, id) in beside.iter().enumerate() {
                let id = if named.contains(&id) {
                    moved.next().context("folder order")?
                } else {
                    id
                };
                tx.execute(
                    "UPDATE service_folders SET position=? WHERE id=?",
                    (position, id),
                )?;
            }
        }
        FolderChange::FolderBind(q) => {
            exists(tx, Some(&q.id))?;
            let project = trimmed(&q.project);
            unbound(tx, &q.id, project.as_deref())?;
            tx.execute(
                "UPDATE service_folders SET project=? WHERE id=?",
                (project, &q.id),
            )?;
        }
        FolderChange::FolderFile(q) => {
            exists(tx, q.folder.as_ref())?;
            for session in &q.sessions {
                shelved::open(tx, session)?;
                ensure!(
                    tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM service_sessions WHERE session=?)",
                        [session],
                        |r| r.get::<_, bool>(0)
                    )?,
                    "not accepted: this session does not exist here"
                );
                tx.execute(
                    "INSERT OR REPLACE INTO service_places VALUES(?,?)",
                    (session, q.folder.as_deref().unwrap_or(TOP)),
                )?;
            }
            let count: usize =
                tx.query_row("SELECT count(*) FROM service_places", [], |r| r.get(0))?;
            ensure!(
                count <= PLACES,
                "not accepted: there are too many sessions in folders"
            );
        }
        // What was directly inside goes one level up, behind what is there and
        // in its order, as in the old Matrix. Nothing else is removed.
        FolderChange::FolderRemove(q) => {
            exists(tx, Some(&q.id))?;
            let parent: Option<Id> = tx.query_row(
                "SELECT parent FROM service_folders WHERE id=?",
                [&q.id],
                |r| r.get(0),
            )?;
            let inside: Vec<Id> = tx
                .prepare("SELECT id FROM service_folders WHERE parent=? ORDER BY position,id")?
                .query_map([&q.id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for id in inside {
                tx.execute(
                    "UPDATE service_folders SET parent=?,position=? WHERE id=?",
                    (&parent, next(tx, parent.as_ref())?, id),
                )?;
            }
            tx.execute(
                "UPDATE service_places SET folder=? WHERE folder=?",
                (parent.as_deref().unwrap_or(TOP), &q.id),
            )?;
            library::unfile(tx, &q.id, parent.as_ref())?;
            tx.execute(
                "DELETE FROM service_folder_defaults WHERE folder=?",
                [&q.id],
            )?;
            tx.execute("DELETE FROM service_folders WHERE id=?", [&q.id])?;
        }
        FolderChange::SortSessions(q) if q.named == Some(true) => {
            let now = order(tx, "sessions")?;
            sort(tx, "sessions", &exchanged(now, &q.order))?;
        }
        FolderChange::SortSessions(q) => sort(tx, "sessions", &q.order)?,
        FolderChange::SortRows(q) if q.named == Some(true) => {
            let now = order(tx, "rows")?;
            sort(tx, "rows", &first(now, &q.order))?;
        }
        FolderChange::SortRows(q) => sort(tx, "rows", &q.order)?,
    }
    Ok(())
}

/// The most keys that one order holds, as in the contract.
const KEYS: usize = 4096;

/// The named ones change places among themselves, new ones go to the end.
fn exchanged(mut now: Vec<String>, named: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let named = named.iter().filter(|key| seen.insert((*key).clone()));
    let known: HashSet<_> = now.iter().cloned().collect();
    let (old, new): (Vec<_>, Vec<_>) = named.cloned().partition(|key| known.contains(key));
    let mut old = old.into_iter();
    for key in now.iter_mut().filter(|key| seen.contains(*key)) {
        if let Some(next) = old.next() {
            *key = next;
        }
    }
    now.extend(new);
    now.truncate(KEYS);
    now
}

/// The named ones go first, the others keep their order behind them.
fn first(now: Vec<String>, named: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let all = named.iter().cloned().chain(now);
    all.filter(|key| seen.insert(key.clone()))
        .take(KEYS)
        .collect()
}

#[cfg(test)]
#[test]
fn an_order_of_some_keeps_the_rest() {
    let all = |text: &str| text.split(' ').map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(exchanged(all("a b c d"), &all("d x b d")), all("a d c b x"));
    assert_eq!(first(all("a b c d"), &all("d x b d")), all("d x b a c"));
}

fn sort(tx: &Transaction<'_>, name: &str, keys: &[String]) -> Result<()> {
    tx.execute(
        "INSERT OR REPLACE INTO service_orders VALUES(?,?)",
        (name, serde_json::to_string(keys)?),
    )?;
    Ok(())
}

/// A copy goes where its source is, directly behind it.
pub(super) fn beside(tx: &Transaction<'_>, source: &str, copy: &str) -> Result<()> {
    let filed = tx.execute(
        "INSERT INTO service_places SELECT ?,folder FROM service_places WHERE session=?",
        (copy, source),
    )?;
    let mut keys = order(tx, "sessions")?;
    let at = keys.iter().position(|key| key == source);
    if let Some(at) = at {
        keys.insert(at + 1, copy.into());
        sort(tx, "sessions", &keys)?;
    }
    if filed == 1 || at.is_some() {
        tx.execute(
            "INSERT INTO service_folder_ops(operation,intent) VALUES(?,'')",
            [format!("fork/{copy}")],
        )?;
    }
    Ok(())
}

/// The folder in which the list shows this session, empty for the top level.
pub(super) fn home(tx: &Transaction<'_>, session: &str) -> Result<String> {
    let reg = Joined::registration_in(tx, session)?.context("unknown session")?;
    Ok(tx.query_row(
        "SELECT coalesce((SELECT folder FROM service_places WHERE session=?1),
           (SELECT id FROM service_folders WHERE project=?2
             AND id NOT IN (SELECT folder FROM service_folder_trash)),?3)",
        (session, reg.project().unwrap_or(&reg.provider), TOP),
        |r| r.get(0),
    )?)
}

/// A session that another one asked for goes into the named folder, or beside
/// that one: directly behind it and what it asked for before.
pub(super) fn spawned(
    tx: &Transaction<'_>,
    creator: &str,
    session: &str,
    folder: Option<&str>,
) -> Result<()> {
    let to = match folder {
        Some(folder) => {
            let id = Some(folder.to_owned()).filter(|id| !id.is_empty());
            exists(tx, id.as_ref())?;
            folder.to_owned()
        }
        None => home(tx, creator)?,
    };
    let moves = home(tx, session)? != to;
    if moves {
        tx.execute("INSERT INTO service_places VALUES(?,?)", (session, to))?;
    }
    let mut keys = order(tx, "sessions")?;
    let at = keys.iter().position(|key| key == creator);
    let at = at.filter(|_| folder.is_none());
    if let Some(at) = at {
        let mut asked = tx.prepare(
            "SELECT 1 FROM agent_operations WHERE caller=? AND json_extract(receipt,'$.result.session_id')=?",
        )?;
        let mut next = at + 1;
        while next < keys.len() && asked.exists((creator, &keys[next]))? {
            next += 1;
        }
        keys.insert(next, session.into());
        sort(tx, "sessions", &keys)?;
    }
    if moves || at.is_some() {
        tx.execute(
            "INSERT INTO service_folder_ops(operation,intent) VALUES(?,'')",
            [format!("spawn/{session}")],
        )?;
    }
    Ok(())
}

impl Joined {
    fn arranges(&self, caller: &Caller) -> bool {
        self.offers.folders && matches!(caller, Caller::Person { .. })
    }

    pub(crate) fn observed_folders(&self, tx: &Transaction<'_>) -> Result<Folders> {
        read(tx, &self.offers)
    }

    pub(crate) fn folders(&self, caller: &Caller) -> Result<Folders> {
        ensure!(self.arranges(caller), "not accepted: person required");
        self.db.read_with(|tx| read(tx, &self.offers))
    }

    /// One change with its receipt, as a part of a larger write.
    pub(super) fn arrange_in(
        &self,
        tx: &Transaction<'_>,
        caller: &Caller,
        q: &FolderAsk,
    ) -> Result<()> {
        let intent: String = Sha256::digest(serde_json::to_vec(&q.change)?)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let prior: Option<String> = tx
            .query_row(
                "SELECT intent FROM service_folder_ops WHERE operation=?",
                [&q.operation],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(prior) = prior {
            ensure!(prior == intent, "operation conflict");
            return Ok(());
        }
        apply(tx, q, self, caller)?;
        tx.execute(
            "INSERT INTO service_folder_ops(operation,intent) VALUES(?,?)",
            (&q.operation, &intent),
        )?;
        Ok(())
    }

    /// The Review folder that one folder gives its sessions. `expected` is the
    /// override that the caller saw, and `change` the one to set, or none to
    /// inherit again. Answers the present override when it is another one.
    pub(crate) fn review_folder(
        &self,
        tx: &Transaction<'_>,
        owner: &str,
        operation: &str,
        folder: &str,
        expected: &Option<Option<String>>,
        change: Option<Option<String>>,
    ) -> Result<std::result::Result<(), Option<Option<String>>>> {
        exists(tx, Some(&folder.to_owned()))?;
        let now = folder_defaults::read(tx, folder)?
            .unwrap_or_default()
            .iter()
            .find(|s| s.field == DefaultField::ReviewDirectory)
            .map(|s| s.value.as_deref().map(str::to_owned));
        if now != *expected {
            return Ok(Err(now));
        }
        let (values, inherit) = match change {
            Some(value) => (
                vec![FolderSetting {
                    field: DefaultField::ReviewDirectory,
                    value,
                }],
                vec![],
            ),
            None => (vec![], vec![DefaultField::ReviewDirectory]),
        };
        let q = FolderAsk {
            operation: operation.into(),
            change: FolderChange::FolderDefaults(FolderDefaults {
                tag: FolderDefaultsTag::Defaults,
                id: folder.into(),
                values,
                inherit,
            }),
        };
        let caller = Caller::Person {
            subject: owner.into(),
        };
        self.arrange_in(tx, &caller, &q)?;
        Ok(Ok(()))
    }

    /// The receipt and the change are one write. The same operation with the
    /// same content changes nothing again and answers what is true now.
    pub(crate) fn arrange(&self, caller: &Caller, q: &FolderAsk) -> Result<Folders> {
        ensure!(self.arranges(caller), "not accepted: person required");
        ensure!(!self.db.needs_review(), "review required");
        let change = |tx: &Transaction<'_>| {
            self.arrange_in(tx, caller, q)?;
            let mut result = read(tx, &self.offers)?;
            if matches!(&q.change,FolderChange::FolderTrash(t) if t.only==Some(true)) {
                result.lifted_drafts = Some(folder_trash::lifted(tx, &q.operation, caller)?);
            }
            Ok(result)
        };
        // Removing a shared folder rewrites the drafts filed under it.
        let now = if matches!(
            q.change,
            FolderChange::FolderRemove(_)
                | FolderChange::FolderTrash(_)
                | FolderChange::FolderRestore(_)
        ) {
            self.db.secure_write_with(change)?
        } else {
            self.db.write_with(change)?
        };
        // Names no session: every open page reads its list again.
        self.changed("");
        if matches!(q.change, FolderChange::FolderTrash(_)) {
            self.wake_dispatch();
        }
        Ok(now)
    }
}
