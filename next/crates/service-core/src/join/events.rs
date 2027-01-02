//! Keep the Machine cursor separate from the sequence used for session decisions.
use super::*;
use body::Body;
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
        content::install(db)?;
        db.write_with(|tx|{
            transcript::install(tx)?;
            usage::install(tx)?;
            tx.execute_batch("CREATE TABLE IF NOT EXISTS service_about_layout(owner TEXT PRIMARY KEY,revision INTEGER NOT NULL,request TEXT NOT NULL,body TEXT NOT NULL) STRICT;")?;
            machine::install(tx)?;
            project::install(tx)?;
            calls::install(tx)?;
            control::install(tx)?;
            agent_defaults::install(tx)?;
            delivery_policy::install(tx)?;
            profiles::install(tx)?;
            skills::install(tx)?;
            steer::install(tx)?;
            obsolete::install(tx)?;
            tx.execute_batch("CREATE TABLE IF NOT EXISTS service_sessions(session TEXT PRIMARY KEY,registration BLOB NOT NULL) STRICT;
            CREATE TABLE IF NOT EXISTS service_runs (
                session TEXT PRIMARY KEY, revision INTEGER NOT NULL, epoch INTEGER NOT NULL, worker TEXT,
                exited INTEGER NOT NULL DEFAULT 0,idle_position INTEGER,restart INTEGER NOT NULL DEFAULT 0
            ) STRICT;
            CREATE TABLE IF NOT EXISTS service_reviews(session TEXT NOT NULL,operation TEXT NOT NULL,input_id TEXT NOT NULL,principal BLOB NOT NULL,PRIMARY KEY(session,operation)) STRICT;
            CREATE TABLE IF NOT EXISTS service_skips(session TEXT NOT NULL,sequence INTEGER NOT NULL,skipped INTEGER NOT NULL,PRIMARY KEY(session,sequence)) STRICT;
            CREATE TABLE IF NOT EXISTS service_ops(session TEXT NOT NULL,id TEXT NOT NULL,principal BLOB NOT NULL,attempt TEXT UNIQUE,PRIMARY KEY(session,id)) STRICT;
            CREATE TABLE IF NOT EXISTS service_replacements(session TEXT NOT NULL,id TEXT NOT NULL,decision TEXT NOT NULL,PRIMARY KEY(session,id)) STRICT;
            CREATE INDEX IF NOT EXISTS service_session_ops ON service_ops(session);
            CREATE INDEX IF NOT EXISTS service_sent_ops ON service_ops(session) WHERE attempt IS NOT NULL;
            CREATE TABLE IF NOT EXISTS service_dropped(session TEXT NOT NULL,id TEXT NOT NULL,decision TEXT NOT NULL,PRIMARY KEY(session,id)) STRICT;
            CREATE TABLE IF NOT EXISTS service_cursor (
                session TEXT PRIMARY KEY, seq INTEGER NOT NULL, active TEXT
            ) STRICT;
            CREATE TABLE IF NOT EXISTS service_begin (attempt TEXT PRIMARY KEY, session TEXT NOT NULL, worker TEXT NOT NULL, position INTEGER NOT NULL) STRICT;
            CREATE TABLE IF NOT EXISTS service_end (
                attempt TEXT PRIMARY KEY, session TEXT NOT NULL, worker TEXT NOT NULL, position INTEGER NOT NULL
            ) STRICT;")?;
tx.execute_batch("CREATE TABLE IF NOT EXISTS service_uploads(digest TEXT PRIMARY KEY,media TEXT NOT NULL,data BLOB NOT NULL) STRICT; CREATE TABLE IF NOT EXISTS service_prompt_more(session TEXT NOT NULL,id TEXT NOT NULL,body BLOB NOT NULL,PRIMARY KEY(session,id)) STRICT;")?;
            tx.execute_batch("CREATE INDEX IF NOT EXISTS service_held_credentials
                ON service_reviews(session) WHERE input_id GLOB 'codex-held:*';
                CREATE INDEX IF NOT EXISTS service_review_input ON service_reviews(session,input_id);")?;
            delivery::install(tx)?;
            options::install(tx)?; modes::install(tx)?; manage::install(tx)?; folders::install(tx)?; fork::install(tx)?; pausing::install(tx)?; drafts::install(tx)?; clearing::install(tx)?; reads::install(tx)?; form::install(tx)?;
            activity::install(tx)?; commands::install(tx)?;
            call_visibility::install(tx)?;
            observations::install(tx)?;
            reload::install(tx)?;
            again::install(tx)?;
            side::install(tx)?;
            pins::install(tx)?;
            // Widget state and operation receipts are passive. A confirmed
            // interaction goes through the ordinary session prompt queue.
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS session_images(
                    session TEXT NOT NULL, name TEXT NOT NULL, position INTEGER NOT NULL,
                    media TEXT NOT NULL, body BLOB NOT NULL, PRIMARY KEY(session,name)) STRICT;
                 CREATE INDEX IF NOT EXISTS session_image_name ON session_images(name);
                 CREATE TABLE IF NOT EXISTS session_widgets(
                    session TEXT NOT NULL, id TEXT NOT NULL, position INTEGER NOT NULL,
                    body BLOB NOT NULL, PRIMARY KEY(session,id)) STRICT;
                 CREATE TABLE IF NOT EXISTS widget_receipts(
                    session TEXT NOT NULL, operation TEXT NOT NULL, digest TEXT NOT NULL,
                    response BLOB NOT NULL, PRIMARY KEY(session,operation)) STRICT;",
            )?;
            purge::install(tx)?;
            library::install(tx)?;
            timers::install(tx)?;
            automations::install(tx)?;
            automations::isolate_previous(tx)?;
            draft_move::install(tx)?;
            draft_order::install(tx)?;
            linked::install(tx)?;
            handoff::install(tx)?;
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
            self.follow_limit(session, worker, now, usize::try_from(count)?, 0)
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
        text_through: u64,
    ) -> Result<()> {
        let stream = Stream::new(session, worker)?;
        let mut notice = None;
        for _ in 0..limit {
            let Some(event) = self.db.read_with(|tx| Ok(stream.next(tx)?))? else {
                break;
            };
            notice.get_or_insert_with(|| reads::Changed(self, session));
            // Preserve unknown frames as history only, including after an upgrade.
            if event.is_opaque() {
                self.db
                    .write_with(|tx| reads::advance(tx, session, worker, &event, now))?;
                continue;
            }
            let Ok(body) = Body::decode(event.raw()) else {
                self.db.write_with(|tx| {
                    machine::flag_invalid(tx, session, worker, event.sequence())?;
                    reads::advance(tx, session, worker, &event, now)
                })?;
                continue;
            };
            if matches!(body, Body::Text(..)) && event.sequence() < text_through {
                let extra = self.db.write_with(|tx| {
                    reads::advance(tx, session, worker, &event, now)?;
                    more_text(tx, session, worker, now, &event, text_through)
                })?;
                for _ in 0..extra {
                    self.changed(session);
                }
                continue;
            }
            // Only a local terminal already sealed by the person can represent
            // an Exit here. A Machine crash status never seals a stream.
            let body = if matches!(body, Body::Crash)
                && self.db.read_with(|tx| {
                    Ok(super::anyway::closed(tx, session, worker)?
                        && machine::view(tx, session)?.is_some_and(|v| {
                            v.exited
                                && v.position == event.sequence()
                                && v.binding.worker.as_deref() == Some(worker)
                        }))
                })? {
                Body::Exit(machine_wire::WorkerState::Crashed)
            } else {
                body
            };
            let (seq, active) = self.db.read_with(|tx| {
                Ok(tx.query_row(
                    "SELECT coalesce(max(seq),0),max(active) FROM service_cursor WHERE session=?",
                    [session],
                    |row| Ok((row.get::<_, u64>(0)?, row.get::<_, Option<String>>(1)?)),
                )?)
            })?;
            if let Some(id) = body.command()
                && self.db.read_with(|tx| Ok(tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM service_unbound WHERE session=?1 AND worker=?2 AND position=?3)
                     OR NOT EXISTS(SELECT 1 FROM attempts WHERE destination=?1 AND scope=?4 AND attempt_id=?5)",
                    (session, worker, event.sequence(), &self.scope, id),
                    |r| r.get::<_,bool>(0),
                )?))?
            {
                self.db.write_with(|tx| {
                    machine::flag(tx, session, worker, event.sequence())?;
                    reads::advance(tx,session,worker,&event,now)
                })?;
                continue;
            }
            if let Body::Started {
                command_id,
                turn_id,
            } = &body
            {
                let id = command_id.as_str();
                ensure!(turn_id == id && active.is_none(), "unexpected running turn");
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
                    reads::advance(tx,session,worker,&event,now)?;
                    tx.execute("INSERT INTO service_begin VALUES(?,?,?,?)",(id,session,worker,event.sequence()))?;
                    tx.execute("INSERT INTO service_cursor VALUES(?1,?2,?3) ON CONFLICT(session) DO UPDATE SET active=?3",(session,seq,id))?;
                    Ok(())
                })?;
                continue;
            }
            if matches!(body, Body::Ready) {
                self.db.write_with(|tx|{
                    ensure!(tx.execute("UPDATE service_runs SET worker=?1 WHERE session=?2 AND (worker IS NULL OR worker=?1) AND exited=0",(worker,session))?==1,"unexpected ready worker");
                    reads::advance(tx,session,worker,&event,now)
                })?;
                continue;
            }
            let exit = matches!(body, Body::Exit(_));
            if exit && active.is_none() {
                self.idle_event(session, worker, event, now).await?;
                continue;
            }
            if !exit && !matches!(body, Body::Ask(_) | Body::Ended(_)) {
                self.db.write_with(|tx|{
                    if let (Body::Resolved(request),Some(turn))=(&body,&active){
                        tx.execute("INSERT INTO service_closed_questions SELECT session,attempt,?,?
                          FROM service_begin WHERE session=? AND worker=? AND attempt=?
                          ON CONFLICT(session,turn,request) DO UPDATE SET through=max(through,excluded.through)",
                          (request,seq,session,worker,turn))?;
                    }
                    reads::advance(tx,session,worker,&event,now)
                })?;
                if matches!(body, Body::Resolved(_)) && active.is_some() {
                    self.notify_watchers(session);
                }
                continue;
            }
            let Some(id) = active else {
                // No known turn owns this frame. Keep it for a person.
                self.db.write_with(|tx| {
                    machine::flag(tx, session, worker, event.sequence())?;
                    reads::advance(tx, session, worker, &event, now)
                })?;
                continue;
            };
            ensure!(self.db.read_with(|tx|Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM service_begin WHERE session=? AND worker=? AND attempt=?)",(session,worker,&id),|r|r.get::<_,bool>(0))?))?,"wrong worker");
            let (_, attempt, _) = self.db.attempt(&id)?.context("missing attempt")?;
            let sequence = self.db.read_with(|tx| Ok(stream.candidate(tx)?))?;
            let (payload, ended) = decision_event(session, id, sequence, attempt.epoch, &body)?;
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

// Only the dispatcher draining an already received prefix may group text.
// No effect or actor input can enter the journal between these advances.
// Stop before any other kind of event and return to the usual inbox check.
fn more_text(
    tx: &rusqlite::Transaction<'_>,
    session: &str,
    worker: &str,
    now: u64,
    first: &Event,
    target: u64,
) -> Result<u64> {
    // Every write arms a future timer. As in Journal::next, only work due
    // at this sweep's fixed time can run before the next frame.
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM deliveries WHERE recipient=? AND consumed IS NULL
         AND (due_at_ms<=? OR parked=1))",
        (key(session), now),
        |row| row.get::<_, bool>(0),
    )? {
        return Ok(0);
    }
    let stream = Stream::new(session, worker)?;
    let mut bytes = first.raw().len();
    let mut extra = 0;
    while extra < 15 && first.sequence() + extra < target && bytes < 65536 {
        let Ok(Some(event)) = stream.next(tx) else {
            break;
        };
        if event.is_opaque() || !matches!(Body::decode(event.raw()), Ok(Body::Text(..))) {
            break;
        }
        reads::advance(tx, session, worker, &event, now)?;
        bytes += event.raw().len();
        extra += 1;
    }
    Ok(extra)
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
    body: &Body,
) -> Result<(Value, Option<String>)> {
    let source = json!({"session":session,"attempt_id":id,"sequence":sequence,"epoch":epoch});
    Ok(match body {
        Body::Exit(_) => (json!({"tag":"exit","source":source}), Some(id)),
        Body::Ended(turn_id) => {
            ensure!(turn_id == &id, "foreign end");
            (json!({"tag":"finished","source":source}), Some(id))
        }
        Body::Ask(q) => {
            let options: Vec<_> = q.options.iter().map(|o| &o.option_id).collect();
            (
                json!({"tag":"question","source":source,"request":q.request_id,"options":options}),
                None,
            )
        }
        _ => anyhow::bail!("unexpected frame"),
    })
}

impl Position {
    pub(super) fn record_push(
        &self,
        tx: &rusqlite::Transaction<'_>,
        session: &str,
        push: &session_push::Push,
    ) -> Result<()> {
        use session_push::Kind;
        let Some(attempt) = self.payload["source"]["attempt_id"].as_str() else {
            return Ok(());
        };
        let (request, kind) = match self.payload["tag"].as_str() {
            // Today's only question is a worker permission request.
            Some("question") => (
                Some(
                    self.payload["request"]
                        .as_str()
                        .context("missing request")?,
                ),
                Kind::Approval,
            ),
            Some("exit") => (None, Kind::Failed),
            Some("finished") => {
                let frame: Value = serde_json::from_str(self.event.raw())?;
                let reason = frame["frame"]["event"]["stop_reason"]
                    .as_str()
                    .unwrap_or_default();
                let failed = Ending::of(reason) == Ending::Failed;
                (None, if failed { Kind::Failed } else { Kind::Finished })
            }
            _ => return Ok(()),
        };
        push.record(
            tx,
            session,
            attempt,
            request,
            kind,
            manage::muted(tx, session)?,
        )
    }
}

/// How a worker says that a turn ended. The installed worker prints the name
/// of the variant (`EndTurn`), the protocol below it uses `end_turn`. Any
/// other word, also a reached limit, proves neither success nor failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ending {
    Finished,
    Stopped,
    Failed,
    Other,
}
impl Ending {
    pub(super) fn of(reason: &str) -> Self {
        match reason {
            "EndTurn" | "end_turn" | "completed" | "stop" => Self::Finished,
            "Cancelled" | "cancelled" | "canceled" | "stopped" => Self::Stopped,
            "Refusal" | "refusal" | "failed" => Self::Failed,
            r if r.starts_with("error") => Self::Failed,
            _ => Self::Other,
        }
    }
    pub(super) fn call(self) -> &'static str {
        match self {
            Self::Finished => "finished",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
            Self::Other => "unclear",
        }
    }
}

// Every turn end in the recording of a real worker, and the other words its
// source can print.
#[test]
fn endings_of_the_installed_worker() {
    let recorded: Vec<_> = include_str!("../../../machine-wire/tests/data/worker-events.jsonl")
        .lines()
        .filter_map(|l| {
            let v: Value = serde_json::from_str(l).unwrap();
            v["frame"]["event"]["stop_reason"].as_str().map(Ending::of)
        })
        .collect();
    assert_eq!(recorded, [Ending::Stopped, Ending::Finished]);
    for (reason, want) in [
        ("EndTurn", Ending::Finished),
        ("end_turn", Ending::Finished),
        ("Cancelled", Ending::Stopped),
        ("cancelled", Ending::Stopped),
        ("Refusal", Ending::Failed),
        ("refusal", Ending::Failed),
        ("error: prompt blocked: x", Ending::Failed),
        ("MaxTokens", Ending::Other),
        ("MaxTurnRequests", Ending::Other),
        ("Unknown", Ending::Other),
        ("ENDTURN", Ending::Other),
    ] {
        assert_eq!(Ending::of(reason), want, "{reason}");
    }
}
