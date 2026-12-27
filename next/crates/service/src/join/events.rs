//! Keep the Machine cursor separate from the sequence used for session decisions.
use super::*;
use transcript::{Event, Stream};

pub(super) struct Position {
    pub input_id: String,
    pub worker: String,
    pub event: Event,
    pub payload: Value,
    pub sequence: u64,
    pub ended: Option<String>,
}

impl Joined {
    pub fn install_events(db: &Journal) -> Result<()> {
        db.write_with(|tx|{
            transcript::install(tx)?;
            machine::install(tx)?;
            obsolete::install(tx)?;
            tx.execute_batch("CREATE TABLE IF NOT EXISTS service_sessions(session TEXT PRIMARY KEY,registration BLOB NOT NULL) STRICT;
            CREATE TABLE IF NOT EXISTS service_runs (
                session TEXT PRIMARY KEY, revision INTEGER NOT NULL, epoch INTEGER NOT NULL, worker TEXT,
                exited INTEGER NOT NULL DEFAULT 0,idle_position INTEGER,restart INTEGER NOT NULL DEFAULT 0
            ) STRICT;
            CREATE TABLE IF NOT EXISTS service_reviews(session TEXT NOT NULL,operation TEXT NOT NULL,input_id TEXT NOT NULL,principal BLOB NOT NULL,PRIMARY KEY(session,operation)) STRICT;
            CREATE TABLE IF NOT EXISTS service_skips(session TEXT NOT NULL,sequence INTEGER NOT NULL,skipped INTEGER NOT NULL,PRIMARY KEY(session,sequence)) STRICT;
            CREATE TABLE IF NOT EXISTS service_ops(session TEXT NOT NULL,id TEXT NOT NULL,principal BLOB NOT NULL,attempt TEXT UNIQUE,PRIMARY KEY(session,id)) STRICT;
            CREATE TABLE IF NOT EXISTS service_cursor (
                session TEXT PRIMARY KEY, seq INTEGER NOT NULL, active TEXT
            ) STRICT;
            CREATE TABLE IF NOT EXISTS service_begin (attempt TEXT PRIMARY KEY, session TEXT NOT NULL, worker TEXT NOT NULL, position INTEGER NOT NULL) STRICT;
            CREATE TABLE IF NOT EXISTS service_end (
                attempt TEXT PRIMARY KEY, session TEXT NOT NULL, worker TEXT NOT NULL, position INTEGER NOT NULL
            ) STRICT;")?;
            Ok(())
        })
    }

    /// Called by the Machine ledger adapter before it acknowledges the source.
    pub fn receive(db: &Journal, source: &machine_link::Source<'_>) -> Result<()> {
        let stream = Stream::new(source.session, source.epoch)?;
        let event = stream.decode(source.raw.into())?;
        ensure!(event.sequence() == source.position, "wrong source position");
        db.write_with(|tx| {
            stream.receive(tx, source.raw.into())?;
            Ok(())
        })
    }

    /// Use only the durable transcript, including on the first call after restart.
    pub async fn follow(&self, session: &str, worker: &str, now: u64) -> Result<()> {
        let stream = Stream::new(session, worker)?;
        let position = self.db.read_with(|tx| Ok(stream.position(tx)?))?;
        // Drain the prefix present at wake-up. A continuously arriving stream
        // cannot extend this sweep or monopolize the executor.
        let mut remaining = position.received - position.through;
        while remaining > 0 {
            let count = remaining.min(64);
            self.follow_limit(session, worker, now, usize::try_from(count)?)
                .await?;
            remaining -= count;
            if remaining > 0 {
                tokio::task::yield_now().await;
            }
        }
        Ok(())
    }
    pub(super) async fn follow_limit(
        &self,
        session: &str,
        worker: &str,
        now: u64,
        limit: usize,
    ) -> Result<()> {
        let stream = Stream::new(session, worker)?;
        for _ in 0..limit {
            let Some(event) = self.db.read_with(|tx| Ok(stream.next(tx)?))? else {
                break;
            };
            // Preserve unknown frames as history only, including after an upgrade.
            if event.is_opaque() {
                self.db.write_with(|tx| Ok(stream.advance(tx, &event)?))?;
                continue;
            }
            let raw: Value = serde_json::from_str(event.raw())?;
            let body = &raw["frame"]["event"];
            let (seq, active) = self.db.read_with(|tx| {
                Ok(tx.query_row(
                    "SELECT coalesce(max(seq),0),max(active) FROM service_cursor WHERE session=?",
                    [session],
                    |row| Ok((row.get::<_, u64>(0)?, row.get::<_, Option<String>>(1)?)),
                )?)
            })?;
            let tag = body["event"].as_str().context("missing event type")?;
            let command = match tag {
                "turn_started" | "command_rejected" | "undelivered_prompt" => {
                    body["command_id"].as_str()
                }
                "turn_ended" => body["turn_id"].as_str(),
                _ => None,
            };
            if let Some(id) = command
                && self.db.read_with(|tx| Ok(tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM service_unbound WHERE session=?1 AND worker=?2 AND position=?3)
                     OR NOT EXISTS(SELECT 1 FROM attempts WHERE destination=?1 AND scope=?4 AND attempt_id=?5)",
                    (session, worker, event.sequence(), &self.scope, id),
                    |r| r.get::<_,bool>(0),
                )?))?
            {
                self.db.write_with(|tx| {
                    machine::flag(tx, session, worker, event.sequence())?;
                    Ok(stream.advance(tx, &event)?)
                })?;
                continue;
            }
            if tag == "turn_started" {
                let id = body["command_id"].as_str().context("missing command")?;
                ensure!(
                    body["turn_id"] == id && active.is_none(),
                    "unexpected running turn"
                );
                let (scope, attempt, result) = self.db.attempt(id)?.context("unbound turn")?;
                ensure!(
                    scope == self.scope
                        && attempt.session == session
                        && !matches!(result, Some(a::Outcome::NotWritten(_))),
                    "missing turn evidence"
                );
                let written = a::Outcome::Written(a::Written {
                    tag: a::WrittenTag::Written,
                });
                self.db.settle_with(&scope,&attempt,&written,|tx,_|{
                    machine::check_source(tx,&attempt,worker)?;
                    // A written start or control command is not a prompt.
                    ensure!(tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM service_ops WHERE session=? AND attempt=?)",
                        (session,id),|row|row.get::<_,bool>(0)
                    )?,"unbound prompt");
                    // Another follower may have committed this exact start
                    // since we read it. Never rewind the cursor on a repeat.
                    if tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM service_begin WHERE attempt=? AND session=? AND worker=? AND position=?)",
                        (id,session,worker,event.sequence()),|row|row.get::<_,bool>(0)
                    )? {
                        return Ok(());
                    }
                    ensure!(tx.execute("UPDATE service_runs SET worker=?1 WHERE session=?2 AND epoch=?3 AND (worker IS NULL OR worker=?1) AND exited=0",
                        (worker,session,attempt.epoch))?==1,"wrong worker epoch");
                    stream.advance(tx,&event)?;
                    tx.execute("INSERT INTO service_begin VALUES(?,?,?,?)",(id,session,worker,event.sequence()))?;
                    tx.execute("INSERT INTO service_cursor VALUES(?1,?2,?3) ON CONFLICT(session) DO UPDATE SET active=?3",(session,seq,id))?;
                    Ok(())
                })?;
                continue;
            }
            if tag == "ready" || (tag == "status" && body["state"] == "running") {
                self.db.write_with(|tx|{
                    ensure!(tx.execute("UPDATE service_runs SET worker=?1 WHERE session=?2 AND (worker IS NULL OR worker=?1) AND exited=0",(worker,session))?==1,"unexpected ready worker");
                    Ok(stream.advance(tx,&event)?)
                })?;
                continue;
            }
            let exit =
                tag == "status" && matches!(body["state"].as_str(), Some("exited" | "crashed"));
            if exit && active.is_none() {
                self.idle_event(session, worker, event, now).await?;
                continue;
            }
            if !exit && !matches!(tag, "permission_request" | "turn_ended") {
                ensure!(
                    matches!(
                        tag,
                        "ready"
                            | "undelivered_prompt"
                            | "command_rejected"
                            | "error"
                            | "schedule_wakeup"
                            | "permission_resolved"
                            | "update"
                            | "status"
                            | "config_options"
                            | "context_usage"
                            | "agent_session_id"
                    ),
                    "unsupported worker event"
                );
                self.db.write_with(|tx|{
                    if tag=="permission_resolved" && let Some(turn)=&active {
                        let request=body["request_id"].as_str().context("missing permission")?;
                        tx.execute("INSERT INTO service_closed_questions SELECT session,attempt,?,?
                          FROM service_begin WHERE session=? AND worker=? AND attempt=?
                          ON CONFLICT(session,turn,request) DO UPDATE SET through=max(through,excluded.through)",
                          (request,seq,session,worker,turn))?;
                    }
                    Ok(stream.advance(tx,&event)?)
                })?;
                continue;
            }
            let Some(id) = active else {
                // No known turn owns this frame. Keep it for a person.
                self.db.write_with(|tx| {
                    machine::flag(tx, session, worker, event.sequence())?;
                    Ok(stream.advance(tx, &event)?)
                })?;
                continue;
            };
            ensure!(self.db.read_with(|tx|Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM service_begin WHERE session=? AND worker=? AND attempt=?)",(session,worker,&id),|r|r.get::<_,bool>(0))?))?,"wrong worker");
            let (_, attempt, _) = self.db.attempt(&id)?.context("missing attempt")?;
            let sequence = self.db.read_with(|tx| Ok(stream.candidate(tx)?))?;
            let (payload, ended) = decision_event(session, id, sequence, attempt.epoch, body)?;
            let input_id = self.db.read_with(|tx| {
                ensure!(
                    stream.position(tx)?.through + 1 == event.sequence()
                        && stream.candidate(tx)? == sequence,
                    "stale worker position"
                );
                event_id(tx, session, sequence)
            })?;
            let pos = Position {
                input_id,
                worker: worker.into(),
                event,
                payload,
                sequence,
                ended,
            };
            ensure!(
                self.run_input(session, now, Some(pos), None).await? == a::Commit::Committed,
                "uncommitted event"
            );
        }
        Ok(())
    }
}

// A dismissed frame consumes a worker position but no session number.
// Keep its inbox key distinct from the next candidate for that number.
pub(super) fn event_id(
    tx: &rusqlite::Transaction<'_>,
    session: &str,
    sequence: u64,
) -> Result<String> {
    let skipped: Option<u64> = tx.query_row(
        "SELECT max(skipped) FROM service_skips WHERE session=? AND sequence=?",
        (session, sequence),
        |r| r.get(0),
    )?;
    Ok(match skipped {
        None => format!("event:{sequence}"),
        Some(n) => format!("event:{sequence}:after:{n}"),
    })
}

pub(super) fn decision_event(
    session: &str,
    id: String,
    sequence: u64,
    epoch: u64,
    body: &Value,
) -> Result<(Value, Option<String>)> {
    let tag = body["event"].as_str().context("missing event type")?;
    let exit = tag == "status" && matches!(body["state"].as_str(), Some("exited" | "crashed"));
    ensure!(
        exit || matches!(tag, "turn_ended" | "permission_request"),
        "unexpected frame"
    );
    let source = json!({"session":session,"attempt_id":id,"sequence":sequence,"epoch":epoch});
    let (payload, ended) = if exit {
        (json!({"tag":"exit","source":source}), Some(id))
    } else if tag == "turn_ended" {
        ensure!(body["turn_id"] == id, "foreign end");
        (json!({"tag":"finished","source":source}), Some(id))
    } else {
        let options = body["options"]
            .as_array()
            .context("missing options")?
            .iter()
            .map(|opt| opt["option_id"].as_str().context("missing option ID"))
            .collect::<Result<Vec<_>>>()?;
        ensure!(!options.is_empty(), "no options");
        (
            json!({"tag":"question","source":source,"request":body["request_id"],"options":options}),
            None,
        )
    };

    Ok((payload, ended))
}
