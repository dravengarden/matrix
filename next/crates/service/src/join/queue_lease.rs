//! The old page names one row. While it is edited, automatic draining
//! waits in order. A person's Pause and Stop have independent lifetimes.
use super::*;
use axum::{Extension, Json, Router, http::StatusCode, routing::post};
use rusqlite::{OptionalExtension, Transaction};

const TTL: u64 = 15_000;

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS queue_leases(
        session TEXT PRIMARY KEY,id TEXT NOT NULL,token TEXT NOT NULL,owner TEXT NOT NULL,person TEXT NOT NULL,expires INTEGER NOT NULL
    ) STRICT;
    CREATE INDEX IF NOT EXISTS lease_deadlines ON queue_leases(expires);
    CREATE TABLE IF NOT EXISTS queue_edit_wakes(session TEXT PRIMARY KEY,person TEXT NOT NULL) STRICT;")?;
    Ok(())
}

pub(super) fn current(tx: &Transaction<'_>, s: &str, now: u64) -> Result<Option<Editing>> {
    Ok(tx
        .query_row(
            "SELECT id,token FROM queue_leases WHERE session=? AND expires>?",
            (s, now),
            |r| {
                Ok(Editing {
                    id: r.get(0)?,
                    token: r.get(1)?,
                })
            },
        )
        .optional()?)
}

fn update(tx: &Transaction<'_>, q: &QueueLease, person: &str, now: u64) -> Result<()> {
    let s = &q.session;
    let Editing { id, token } = &q.editing;
    let owner = &q.owner;
    let until = now.saturating_add(TTL);
    match q.action {
        LeaseAction::Acquire => {
            shelved::open(tx, s)?;
            ensure!(!id.starts_with("notice:"), CHANGED);
            // The cursor and the projected row must both still name this item.
            let available = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM service_ops o
                WHERE session=?1 AND id=?2 AND attempt IS NULL
                AND NOT EXISTS(SELECT 1 FROM service_dropped WHERE session=?1 AND id=?2))",
                (s, command(id)),
                |r| r.get::<_, bool>(0),
            )?;
            ensure!(available, CHANGED);
            tx.execute(
                "INSERT OR REPLACE INTO queue_leases VALUES(?,?,?,?,?,?)",
                (s, id, token, owner, person, until),
            )?;
        }
        LeaseAction::Renew => {
            let changed = tx.execute("UPDATE queue_leases SET expires=? WHERE session=? AND id=? AND token=? AND owner=? AND person=? AND expires>?",
            (until,s,id,token,owner,person,now))?;
            ensure!(changed == 1, CHANGED);
        }
        LeaseAction::Release => {
            tx.execute("DELETE FROM queue_leases WHERE session=? AND id=? AND token=? AND owner=? AND person=?",(s,id,token,owner,person))?;
        }
    }
    Ok(())
}

impl Joined {
    fn lease(&self, who: Caller, q: QueueLease) -> Result<()> {
        let s = &q.session;
        ensure!(
            !self.db.needs_review() && self.owns_session(who.clone(), s),
            "person required"
        );
        let Caller::Person { subject } = who else {
            bail!("person required")
        };
        let at = if q.action == LeaseAction::Acquire {
            self.db.read_with(|tx| shelved::open(tx, s))?;
            let (rev, state) = self.latest(s)?;
            ensure!(
                state["cursor"]["queue"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().any(|id| id == &q.editing.id)),
                CHANGED
            );
            Some(rev)
        } else {
            None
        };
        self.db.write_with(|tx| {
            if let Some(rev) = at {
                ensure!(
                    tx.query_row(
                        "SELECT max(revision)=? FROM log WHERE actor=?",
                        (rev, key(s)),
                        |r| r.get::<_, bool>(0)
                    )?,
                    CHANGED
                );
            }
            update(tx, &q, &subject, (self.now)())
        })?;
        if q.action != LeaseAction::Renew {
            self.changed(s);
            self.wake_dispatch();
        }
        Ok(())
    }
    pub(crate) fn lease_routes(&self, enabled: bool) -> Router {
        if !enabled {
            return Router::new();
        }
        let service = self.clone();
        Router::new().route(
            "/v1/queue/lease",
            post(
                move |Extension(who): Extension<Caller>, Json(q): Json<QueueLease>| async move {
                    tokio::task::spawn_blocking(move || service.lease(who, q))
                        .await
                        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                        .map(|()| StatusCode::NO_CONTENT)
                        .map_err(shelved::conflict)
                },
            ),
        )
    }

    pub(super) async fn expire_edits(&self) -> Result<()> {
        let now = (self.now)();
        let expired = self.db.read_with(|tx| {
            let mut stmt =
                tx.prepare("SELECT session FROM queue_leases WHERE expires<=? LIMIT 128")?;
            Ok(stmt
                .query_map([now], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        for s in expired {
            if self.db.write_with(|tx| {
                Ok(tx.execute(
                    "DELETE FROM queue_leases WHERE session=? AND expires<=?",
                    (&s, now),
                )? == 1)
            })? {
                self.changed(&s);
            }
        }
        let pending = self.db.read_with(|tx| {
            let mut stmt = tx.prepare("SELECT session,person FROM queue_edit_wakes WHERE session NOT IN (SELECT session FROM queue_leases)
                AND session NOT IN (SELECT session FROM service_paused)")?;
            Ok(stmt.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        for (s, person) in pending {
            if self.owns(&s)? && matches!((self.gate)(&s), StartGate::Open) {
                // A busy session can be checked again. Only a committed Resume
                // removes the marker, in the same write as the next effect.
                let _ = self.release_edit(&s, person).await;
            }
        }
        Ok(())
    }

    async fn release_edit(&self, s: &str, person: String) -> Result<()> {
        let (rev, state) = self.latest(s)?;
        ensure!(wakeable(&state) && !self.blocked(s)?, CHANGED);
        self.check_person(&Principal::Person(person.clone()), s)?;
        let op = format!("edit-release/{rev}");
        self.accept(
            Principal::Person(person),
            &Request::Resume(Resume {
                tag: ResumeTag::Resume,
                pause_mark: None,
                session: s.to_owned(),
                operation: op,
            }),
        )
        .await?;
        Ok(())
    }
}

pub(super) fn remember(tx: &Transaction<'_>, s: &str) -> Result<()> {
    tx.execute("INSERT OR REPLACE INTO queue_edit_wakes SELECT session,person FROM queue_leases WHERE session=?",[s])?;
    Ok(())
}

fn wakeable(state: &Value) -> bool {
    state["cursor"]["stopped"] == true
        && state["paused_by_stop"] != true
        && state["restored"] != true
        && state["cursor"]["phase"] == "ready"
        && state["cursor"]["current"].is_null()
}

pub(super) struct Decision {
    wake: bool,
    keep: bool,
    edited: bool,
}
impl Decision {
    pub(super) fn new(state: &str, editing: Option<&Editing>, held: bool) -> Result<Self> {
        let state: Value = serde_json::from_str(state)?;
        let keep = wakeable(&state);
        let edited = editing.is_some_and(|e| {
            state["cursor"]["queue"]
                .as_array()
                .is_some_and(|q| q.iter().any(|id| id == &e.id))
        });
        Ok(Self {
            wake: held && keep,
            keep,
            edited,
        })
    }
    pub(super) fn commit(
        &self,
        tx: &Transaction<'_>,
        s: &str,
        now: u64,
        editing: Option<&Editing>,
        id: &str,
        revision: u64,
    ) -> Result<()> {
        ensure!(current(tx, s, now)?.as_ref() == editing, CHANGED);
        if let Some(expected) = id.strip_prefix("command:edit-release/") {
            ensure!(
                expected == revision.to_string()
                    && editing.is_none()
                    && pausing::mark(tx, s)?.is_none()
                    && tx.execute("DELETE FROM queue_edit_wakes WHERE session=?", [s])? == 1,
                CHANGED
            );
        }
        if self.wake {
            remember(tx, s)?;
        } else if !self.keep {
            tx.execute("DELETE FROM queue_edit_wakes WHERE session=?", [s])?;
        }
        if editing.is_some() && !self.edited {
            tx.execute("DELETE FROM queue_leases WHERE session=?", [s])?;
        }
        Ok(())
    }
}

#[test]
fn only_the_current_page_can_extend_a_live_lease() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    install(&tx)?;
    tx.execute(
        "INSERT INTO queue_leases VALUES('n-a','row','token','page','person',100)",
        [],
    )?;
    let mut renew: QueueLease = serde_json::from_value(json!({
        "session":"n-a","editing":{"id":"row","token":"token"},
        "owner":"other","action":"renew"
    }))?;
    assert!(update(&tx, &renew, "person", 99).is_err());
    renew.owner = "page".into();
    assert!(update(&tx, &renew, "someone", 99).is_err());
    update(&tx, &renew, "person", 99)?;
    assert_eq!(current(&tx, "n-a", 100)?, Some(renew.editing.clone()));
    assert_eq!(current(&tx, "n-a", 99 + TTL)?, None);
    for now in [99 + TTL, 100 + TTL] {
        assert!(
            update(&tx, &renew, "person", now).is_err(),
            "renewed at {now}"
        );
        assert_eq!(current(&tx, "n-a", now)?, None);
    }
    Ok(())
}

#[test]
fn a_queue_decision_rechecks_the_edit_token_in_the_write() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let read = db.transaction()?;
    install(&read)?;
    read.execute(
        "INSERT INTO queue_leases VALUES('n-a','row','old','page','person',100)",
        [],
    )?;
    let editing = current(&read, "n-a", 10)?.context("missing lease")?;
    // This decision would remove the edited row and clear its lease.
    let decision = Decision::new(r#"{"cursor":{"queue":[]}}"#, Some(&editing), false)?;
    read.commit()?;

    // The same row is now being edited on another page.
    db.execute("UPDATE queue_leases SET token='new',owner='other'", [])?;
    let write = db.transaction()?;
    let error = decision
        .commit(&write, "n-a", 11, Some(&editing), "command:remove", 1)
        .unwrap_err();
    assert_eq!(error.to_string(), CHANGED);
    let replacement = current(&write, "n-a", 11)?.context("replacement lease lost")?;
    assert_eq!(replacement.token, "new");
    let fresh = Decision::new(r#"{"cursor":{"queue":[]}}"#, Some(&replacement), false)?;
    fresh.commit(&write, "n-a", 11, Some(&replacement), "command:remove", 1)?;
    assert_eq!(current(&write, "n-a", 11)?, None);
    write.commit()?;
    Ok(())
}
