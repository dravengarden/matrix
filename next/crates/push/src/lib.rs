//! Web Push delivery for committed session events.
#[allow(dead_code)]
mod generated;
use anyhow::{Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
pub use generated::*;
use ledger::Journal;
use rusqlite::{OptionalExtension, Transaction};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
type Leases = HashMap<String, (String, Instant)>;
#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    private_key_file: PathBuf,
    subject: String,
    origins: Vec<String>,
}

mod transport;
use transport::Sender;

#[derive(Clone)]
pub struct Push {
    db: Journal,
    sender: Arc<Sender>,
    leases: Arc<Mutex<Leases>>,
    wake: Arc<tokio::sync::Notify>,
}

struct Delivery {
    endpoint: String,
    generation: String,
    keys: Keys,
    notice: Notice,
}

impl Push {
    pub fn open(db: Journal, config: &Config, owner: &str) -> Result<Self> {
        let sender = Arc::new(Sender::new(config)?);
        ensure!(!db.needs_review(), "ledger needs review");
        db.write_with(|tx|{
            tx.execute_batch(SCHEMA)?;
            // Do not revive subscriptions or unsent work from a restored ledger.
            let review:Option<Vec<u8>>=tx.query_row("SELECT generation FROM reviews ORDER BY rowid DESC LIMIT 1",[],|r|r.get(0)).optional()?;
            let stamp=Sha256::digest(serde_json::to_vec(&(owner,&sender.public,review))?);
            if tx.execute("INSERT INTO push_scope VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET stamp=?1 WHERE stamp!=?1",[&stamp[..]])?!=0{
                tx.execute_batch(CLEAR)?;
            }
            settle(tx)
        })?;
        Ok(Self {
            db,
            sender,
            leases: Arc::default(),
            wake: Arc::default(),
        })
    }

    pub fn key(&self) -> ServerKey {
        ServerKey {
            public_key: self.sender.public.clone(),
        }
    }

    pub fn edit(&self, request: Request) -> Result<Stored> {
        let (operation, endpoint, keys) = match &request {
            Request::Subscribe(q) => (&q.operation, &q.endpoint, Some(&q.keys)),
            Request::Remove(q) => (&q.operation, &q.endpoint, None),
            Request::Choose(q) => (&q.operation, &q.endpoint, None),
            Request::ReadChoices(_) => bail!("expected a change"),
        };
        ensure!(!self.db.needs_review(), "ledger needs review");
        let intent = Sha256::digest(serde_json::to_vec(&request)?);
        self.db.write_with(|tx| {
            if let Some(prior) = tx
                .query_row(
                    "SELECT intent FROM push_operations WHERE operation=?",
                    [operation],
                    |r| r.get::<_, Vec<u8>>(0),
                )
                .optional()?
            {
                ensure!(prior == intent[..], "operation conflict");
                return Ok(());
            }
            if let Some(keys) = keys {
                self.sender.validate(endpoint, keys)?;
            }
            tx.execute(
                "INSERT INTO push_operations VALUES(?,?)",
                (operation, &intent[..]),
            )?;
            if let Request::Choose(q) = &request {
                ensure!(known(tx, endpoint)?, "unknown device");
                tx.execute(
                    "INSERT OR REPLACE INTO push_choices VALUES(?,?,?,?)",
                    (
                        endpoint,
                        q.choices.input,
                        q.choices.error,
                        q.choices.completed,
                    ),
                )?;
            } else if let Some(keys) = keys {
                let bytes = serde_json::to_vec(keys)?;
                if tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM push_devices WHERE endpoint=? AND keys=?)",
                    (endpoint, &bytes),
                    |r| r.get::<_, bool>(0),
                )? {
                    return Ok(());
                }
                remove(tx, endpoint, None)?;
                ensure!(
                    tx.query_row("SELECT count(*) FROM push_devices", [], |r| r
                        .get::<_, u64>(0))?
                        < 16,
                    "subscription limit"
                );
                tx.execute(
                    "INSERT INTO push_devices VALUES(?,?,?)",
                    (endpoint, operation, bytes),
                )?;
            } else {
                remove(tx, endpoint, None)?;
                forget_choices(tx)?;
            }
            Ok(())
        })?;
        Ok(Stored {
            tag: StoredTag::Stored,
            operation: operation.clone(),
        })
    }

    /// A device gets every kind until it chose. An unknown one has no choices.
    pub fn choices(&self, endpoint: &str) -> Result<Chosen> {
        self.db.read_with(|tx| {
            ensure!(known(tx, endpoint)?, "unknown device");
            let choices = tx
                .query_row(
                    "SELECT input,error,completed FROM push_choices WHERE endpoint=?",
                    [endpoint],
                    |r| {
                        Ok(Choices {
                            input: r.get(0)?,
                            error: r.get(1)?,
                            completed: r.get(2)?,
                        })
                    },
                )
                .optional()?
                .unwrap_or(Choices {
                    input: true,
                    error: true,
                    completed: true,
                });
            Ok(Chosen {
                tag: ChosenTag::Chosen,
                choices,
            })
        })
    }

    /// Called inside the commit that advances the session cursor. A replay of
    /// the question at a later position has the same turn and request ID. What
    /// a muted session did is seen and stays quiet for good.
    pub fn record(
        &self,
        tx: &Transaction<'_>,
        session: &str,
        attempt: &str,
        request: Option<&str>,
        kind: Kind,
        muted: bool,
    ) -> Result<()> {
        let event = Sha256::digest(serde_json::to_vec(&(session, attempt, request))?);
        if tx.execute("INSERT OR IGNORE INTO push_seen VALUES(?)", [&event[..]])? == 1 && !muted {
            let limit = kind == Kind::Limit;
            let choice = match kind {
                Kind::Approval | Kind::Question | Kind::Limit => "input",
                Kind::Failed => "error",
                Kind::Finished => "completed",
            };
            let body = serde_json::to_vec(&Notice {
                session: session.into(),
                kind,
            })?;
            let devices = format!(
                "FROM push_devices LEFT JOIN push_choices USING(endpoint) WHERE coalesce({choice},1)"
            );
            if limit {
                let key: String = event.iter().map(|b| format!("{b:02x}")).collect();
                tx.execute(
                    &format!(
                        "INSERT INTO service_about_layout(owner,revision,request,body)
                         SELECT 'push-limit:'||?||':'||generation,?,generation,CAST(? AS TEXT) {devices}"
                    ),
                    (key, now_ms()?, body),
                )?;
            } else {
                tx.execute(
                    &format!(
                        "INSERT INTO push_queue(generation,body) SELECT generation,? {devices}"
                    ),
                    [body],
                )?;
            }
            self.wake.notify_one();
        }
        Ok(())
    }

    // Like server/notifications.rs, leases are per device, scoped to the
    // sender's sole owner. A restart releases them, never the queued notices.
    pub fn presence(&self, device: String, session: Option<String>) -> Result<()> {
        ensure!(
            !device.is_empty()
                && device.len() <= 160
                && device
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')),
            "bad device"
        );
        let mut leases = self
            .leases
            .lock()
            .map_err(|_| anyhow::anyhow!("presence unavailable"))?;
        let now = Instant::now();
        leases.retain(|_, (_, until)| *until > now);
        let old = leases.remove(&device);
        if old.as_ref().map(|(s, _)| s) != session.as_ref() && old.is_some() {
            self.wake.notify_one();
        }
        if let Some(session) = session {
            leases.insert(device, (session, now + Duration::from_secs(30)));
        }
        Ok(())
    }

    // A crash after this commit can lose one notification. Never retry an
    // ambiguous send. No journal guard lives across a network await.
    fn take(&self) -> Result<Option<Delivery>> {
        if self.db.needs_review()
            || !self.db.read_with(|tx| {
                // Only what has a device. Anything else can never be sent, and
                // each look would end in an empty commit.
                Ok(
                    tx.query_row(
                        &format!("SELECT EXISTS(SELECT 1 FROM push_queue) OR EXISTS(SELECT 1 FROM push_devices
                          WHERE generation IN (SELECT request FROM service_about_layout WHERE {LIMITS}))"),
                        [],
                        |r| r.get::<_, bool>(0),
                    )?,
                )
            })?
        {
            return Ok(None);
        }
        self.db.write_with(|tx| {
            let leases = self.leases.lock().map_err(|_| anyhow::anyhow!("presence unavailable"))?;
            let now = Instant::now();
            let held: Vec<_> = leases.values().filter(|(_,until)| *until > now).map(|(s,_)|s).collect();
            // Look past deferred completions. Input must never wait behind one.
            let row = tx.query_row(
                "SELECT id,endpoint,generation,keys,body FROM push_queue JOIN push_devices USING(generation)
                 WHERE CASE WHEN ?1='[]' THEN 1 ELSE
                  json_extract(CAST(body AS TEXT),'$.kind') IN ('approval','question')
                  OR json_extract(CAST(body AS TEXT),'$.session') NOT IN (SELECT value FROM json_each(?1)) END
                 ORDER BY id LIMIT 1", [serde_json::to_string(&held)?],
                |r|Ok((r.get::<_,i64>(0)?,r.get(1)?,r.get(2)?,r.get::<_,Vec<u8>>(3)?,r.get::<_,Vec<u8>>(4)?))).optional()?;
            let Some((id,endpoint,generation,keys,body))=row else{return limit(tx,&held)};
            tx.execute("DELETE FROM push_queue WHERE id=?",[id])?;
            Ok(Some(Delivery{endpoint,generation,keys:serde_json::from_slice(&keys)?,notice:serde_json::from_slice(&body)?}))
        })
    }

    async fn once<F: Future<Output = Result<u16>>>(
        &self,
        send: impl FnOnce(reqwest::Request) -> F,
    ) -> Result<bool> {
        let Some(item) = self.take()? else {
            return Ok(false);
        };
        let status = send(self.build(&item)?).await?;
        if matches!(status, 404 | 410) {
            self.db.write_with(|tx| {
                remove(tx, &item.endpoint, Some(&item.generation))?;
                forget_choices(tx)
            })?;
        }
        Ok(true)
    }

    pub async fn run(self, mut stop: tokio::sync::watch::Receiver<bool>) {
        while !*stop.borrow() {
            tokio::select! {
                _=stop.changed()=>break,
                result=self.once(|r|async {Ok(self.sender.client.execute(r).await?.status().as_u16())})=>{
                    if matches!(result,Ok(true)){continue;}
                }
            }
            tokio::select! {
                _=stop.changed()=>break,
                _=self.wake.notified()=>{},
                _=tokio::time::sleep(Duration::from_secs(1))=>{},
            }
        }
    }
}

/// Where a notice of a used-up limit waits. The release before cannot read its
/// kind: in the queue one such row would hold up every later notice there. That
/// release leaves these rows alone.
const LIMITS: &str = "owner>='push-limit:' AND owner<'push-limit;'";

/// Nothing waits for a device any more.
pub const CLEAR: &str =
    "DELETE FROM push_queue; DELETE FROM push_devices; DELETE FROM push_choices;
    DELETE FROM service_about_layout WHERE owner>='push-limit:' AND owner<'push-limit;';";

/// How long the old service keeps a notice that asks a person for something.
const KEPT_MS: u64 = 60 * 60 * 1000;

fn now_ms() -> Result<u64> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    Ok(u64::try_from(now.as_millis())?)
}

/// The release before neither sends these notices nor ends them with their
/// device or session. When it ran meanwhile, those that lost either one and
/// those that became too old end here, once.
fn settle(tx: &Transaction<'_>) -> Result<()> {
    tx.execute(
        &format!(
            "DELETE FROM service_about_layout WHERE {LIMITS}
             AND (revision<=? OR request NOT IN (SELECT generation FROM push_devices))"
        ),
        [now_ms()?.saturating_sub(KEPT_MS)],
    )?;
    if tx.table_exists(None, "service_sessions")? {
        tx.execute(
            &format!(
                "DELETE FROM service_about_layout WHERE {LIMITS}
                 AND NOT EXISTS(SELECT 1 FROM service_sessions WHERE session=json_extract(body,'$.session'))"
            ),
            [],
        )?;
    }
    Ok(())
}

/// The first one whose session is open on no screen.
fn limit(tx: &Transaction<'_>, held: &[&String]) -> Result<Option<Delivery>> {
    let row = tx
        .query_row(
            &format!(
                "SELECT owner,endpoint,generation,keys,body
                 FROM service_about_layout JOIN push_devices ON generation=request
                 WHERE {LIMITS} AND json_extract(body,'$.session') NOT IN (SELECT value FROM json_each(?))
                 ORDER BY owner LIMIT 1"
            ),
            [serde_json::to_string(held)?],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((owner, endpoint, generation, keys, body)) = row else {
        return Ok(None);
    };
    tx.execute("DELETE FROM service_about_layout WHERE owner=?", [owner])?;
    Ok(Some(Delivery {
        endpoint,
        generation,
        keys: serde_json::from_slice(&keys)?,
        notice: serde_json::from_str(&body)?,
    }))
}

fn known(tx: &Transaction<'_>, endpoint: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM push_devices WHERE endpoint=?)",
        [endpoint],
        |r| r.get(0),
    )?)
}

fn forget_choices(tx: &Transaction<'_>) -> Result<()> {
    tx.execute(
        "DELETE FROM push_choices WHERE endpoint NOT IN (SELECT endpoint FROM push_devices)",
        [],
    )?;
    Ok(())
}

fn remove(tx: &Transaction<'_>, endpoint: &str, generation: Option<&str>) -> Result<()> {
    if let Some(id)=tx.query_row("DELETE FROM push_devices WHERE endpoint=?1 AND (?2 IS NULL OR generation=?2) RETURNING generation",(endpoint,generation),|r|r.get::<_,String>(0)).optional()?{
        tx.execute("DELETE FROM push_queue WHERE generation=?",[&id])?;
        tx.execute(&format!("DELETE FROM service_about_layout WHERE {LIMITS} AND request=?"),[id])?;
    }
    Ok(())
}

pub const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS service_about_layout(owner TEXT PRIMARY KEY,revision INTEGER NOT NULL,request TEXT NOT NULL,body TEXT NOT NULL) STRICT;
            CREATE TABLE IF NOT EXISTS push_scope(id INTEGER PRIMARY KEY, stamp BLOB NOT NULL) STRICT;
            CREATE TABLE IF NOT EXISTS push_operations(operation TEXT PRIMARY KEY, intent BLOB NOT NULL) STRICT;
            CREATE TABLE IF NOT EXISTS push_devices(endpoint TEXT PRIMARY KEY,generation TEXT NOT NULL UNIQUE,keys BLOB NOT NULL) STRICT;
            CREATE TABLE IF NOT EXISTS push_seen(event BLOB PRIMARY KEY) STRICT;
            CREATE TABLE IF NOT EXISTS push_queue(id INTEGER PRIMARY KEY,generation TEXT NOT NULL,body BLOB NOT NULL) STRICT;
            CREATE TABLE IF NOT EXISTS push_choices(endpoint TEXT PRIMARY KEY,input INTEGER NOT NULL,error INTEGER NOT NULL,completed INTEGER NOT NULL) STRICT;
            CREATE INDEX IF NOT EXISTS push_device_queue ON push_queue(generation);";
