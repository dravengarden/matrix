//! Whether the previous release can take over the sessions of the actors. It does not
//! know that a delivered prompt whose turn is over may still wait for its echo. Its next
//! prompt then replaces that one, and the text is in no list any more. This reads the
//! ledger file alone, so that it also answers while the Controller is down.
use crate::{
    actor_ledger::{Connection, LocalCas},
    matrix_session_rules::{
        session::{Session, Stage, State},
        snapshot,
    },
    session_rows,
};
use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::OpenOptions,
    io::Write as _,
    os::unix::fs::OpenOptionsExt as _,
    path::{Path, PathBuf},
    time::Duration,
};

/// The row in the settings of the main Store that names the sessions which are held
/// after a restore, also those with an actor.
const RESTORED_WORK: &str = "session_ledger:restored_work";

#[derive(serde::Deserialize)]
struct HomeConfig {
    state_dir: PathBuf,
}

struct Found {
    /// What a person sees, without any text.
    shown: Vec<Value>,
    /// The same with the texts.
    full: Vec<Value>,
    /// Sessions and texts that cannot be read, with the reason.
    unreadable: Vec<Value>,
    /// The sessions that are held after a restore.
    held: BTreeSet<String>,
}

/// The file of the main Store.
pub(super) fn main_store(url: Option<&str>, data_dir: &Path) -> Result<PathBuf> {
    let found = match url {
        Some(url) => url.to_owned(),
        None => crate::config::compat::existing_sqlite_url(data_dir)?
            .context("there is no main Store in the data directory")?,
    };
    let path = found
        .strip_prefix("sqlite:")
        .context("not a SQLite Store")?;
    let path = path.strip_prefix("//").unwrap_or(path);
    Ok(path.split('?').next().unwrap_or(path).into())
}

pub(super) fn run(config: &Path, main: Result<PathBuf>, save: Option<&Path>) -> Result<()> {
    let bytes = std::fs::read(config)
        .with_context(|| format!("reading the Home configuration {}", config.display()))?;
    let config: HomeConfig =
        serde_json::from_slice(&bytes).context("decoding the Home configuration")?;
    let mut found = find(&config.state_dir)?;
    match main.and_then(|main| held_in_main(&main)) {
        Ok(held) => found.held.extend(held),
        Err(error) => {
            let reason = format!("the main Store: {error:#}");
            found.unreadable.push(json!({"reason": reason}));
        }
    }
    if let Some(path) = save {
        write_private(path, &found)?;
    }
    println!("{}", serde_json::to_string_pretty(&report(&found, save))?);
    if !found.unreadable.is_empty() {
        bail!("not everything could be read, so nobody knows whether going back is safe");
    }
    if !found.shown.is_empty() && save.is_none() {
        bail!("going back to the previous release now can lose these prompts");
    }
    Ok(())
}

fn report(found: &Found, saved: Option<&Path>) -> Value {
    let safe = found.shown.is_empty() && found.unreadable.is_empty();
    let next = if safe {
        "No prompt waits to be confirmed. This says nothing about other reasons against \
         going back. While the Controller runs, check again after it has stopped"
    } else {
        "Stay on this release, or first run `matrix operator session-moves --to main` for \
         these sessions, which makes a draft of each such prompt. If you must go back now, \
         run this again with --save and a new file"
    };
    let held = found.held.len();
    let after = format!(
        "sessions held after a restore: {held}. Going back loses nothing of them, but they \
         stay held there, and the previous release cannot release one without a running worker"
    );
    json!({
        "safe_to_go_back": safe,
        "held_after_a_restore": found.held,
        "held": (held > 0).then_some(after),
        "prompts": found.shown,
        "unreadable": found.unreadable,
        "saved_to": saved,
        "next": next,
    })
}

fn find(home: &Path) -> Result<Found> {
    let path = home.join("home.sqlite3");
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let mut db = Connection::open_with_flags(&path, flags)
        .with_context(|| format!("opening the ledger {}", path.display()))?;
    db.busy_timeout(Duration::from_secs(5))?;
    let cas = LocalCas::reader(home);
    // One view of all sessions, while the Controller may go on.
    let db = db.transaction()?;
    let mut found = Found {
        shown: Vec::new(),
        full: Vec::new(),
        unreadable: Vec::new(),
        held: BTreeSet::new(),
    };
    let has_sessions: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='core_session_owners')",
        [],
        |row| row.get(0),
    )?;
    if !has_sessions {
        return Ok(found);
    }
    for (session, _) in session_rows::owned(&db)? {
        let state = match state(&db, &session) {
            Ok(state) => state,
            Err(error) => {
                let reason = format!("{error:#}");
                (found.unreadable).push(json!({"session": session, "reason": reason}));
                continue;
            }
        };
        let Some(sent) = state.sent else {
            continue;
        };
        let what = match sent.stage {
            Stage::Leaving => "it is leaving now",
            Stage::Unconfirmed => "nobody knows whether it arrived",
            Stage::Delivered if sent.over => "its turn is over, but the agent never showed it",
            Stage::Delivered => "it arrived and its turn runs",
        };
        let row = json!({
            "session": session,
            "prompt": sent.item.id,
            "message_id": sent.item.cmid,
            "kind": sent.item.kind,
            "state": what,
        });
        let text = session_rows::item(&db, &cas, &session, &sent.item.id)
            .and_then(|text| text.context("it has no text"))
            .and_then(|text| Ok(serde_json::from_str::<Value>(&text)?));
        match text {
            Ok(text) => {
                let mut full = row.clone();
                full["text"] = text;
                found.full.push(full);
            }
            Err(error) => {
                let reason = format!("the text of prompt {}: {error:#}", sent.item.id);
                (found.unreadable).push(json!({"session": session, "reason": reason}));
            }
        }
        found.shown.push(row);
    }
    Ok(found)
}

fn held_in_main(path: &Path) -> Result<Vec<String>> {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let db = Connection::open_with_flags(path, flags)
        .with_context(|| format!("opening {}", path.display()))?;
    db.busy_timeout(Duration::from_secs(5))?;
    let mut query = db.prepare(
        "SELECT held.key FROM settings, json_each(settings.value, '$.held') AS held
         WHERE settings.key = ?1",
    )?;
    let held = query.query_map([RESTORED_WORK], |row| row.get(0))?;
    Ok(held.collect::<rusqlite::Result<_>>()?)
}

fn state(db: &Connection, session: &str) -> Result<State> {
    let bytes: Vec<u8> = db
        .query_row(
            "SELECT state FROM actors WHERE actor='session:' || ?1",
            [session],
            |row| row.get(0),
        )
        .context("reading its actor")?;
    let mut stored: Value = serde_json::from_slice(&bytes)?;
    let state = stored.get_mut("state").map(Value::take);
    let state = state.context("the actor has no state")?;
    Ok(snapshot::decode::<Session>(&serde_json::to_vec(&state)?)?)
}

/// Never replaces a file, so that a second try cannot lose what the first one saved.
fn write_private(path: &Path, found: &Found) -> Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("creating {}", path.display()))?;
    let all = json!({"prompts": found.full, "unreadable": found.unreadable});
    file.write_all(&serde_json::to_vec_pretty(&all)?)?;
    file.sync_all()?;
    let directory = path.parent().filter(|path| !path.as_os_str().is_empty());
    std::fs::File::open(directory.unwrap_or_else(|| Path::new(".")))?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests;
