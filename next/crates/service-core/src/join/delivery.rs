//! The ledger decides between a receipt and a tombstone. The in-memory
//! submission guard only saves work, and cannot fence a delayed first copy.
use super::*;
use rusqlite::{OptionalExtension, Transaction};
use sha2::{Digest, Sha256};

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_closed(
        session TEXT NOT NULL, operation TEXT NOT NULL, PRIMARY KEY(session,operation)) STRICT;",
    )?;
    Ok(())
}

// Installed by the journal watcher after every schema change. Every writer
// uses this connection, including Pack commits and internal session controls.
// Only session-scoped public numbers. Profile, library, folder and login
// receipts are owner/account scoped. Execution tickets are internal.
const RECEIPTS: &[(&str, &str, &str)] = &[
    ("service_reviews", "session", "operation"),
    ("draft_timer_ops", "session", "operation"),
    ("draft_moves", "session", "operation"),
    ("call_visibility_receipts", "session", "operation"),
    ("side_questions", "session", "operation"),
    ("work_stops", "session", "operation"),
    ("service_handoff_receipts", "session", "operation"),
    ("agent_calls", "caller", "operation"),
    ("agent_calls", "caller", "cancel_operation"),
];

pub(super) fn fences(sql: &mut String) {
    sql.push_str("CREATE TEMP TRIGGER closed_command BEFORE INSERT ON main.service_ops
        WHEN EXISTS(SELECT 1 FROM service_closed WHERE session=new.session AND operation=substr(new.id,9))
        BEGIN SELECT RAISE(ABORT,'operation closed'); END;");
    for &(table, owner, key) in RECEIPTS {
        let event = if key == "cancel_operation" {
            "UPDATE OF cancel_operation"
        } else {
            "INSERT"
        };
        sql.push_str(&format!("CREATE TEMP TRIGGER closed_{table}_{key} BEFORE {event} ON main.{table}
            WHEN EXISTS(SELECT 1 FROM service_closed WHERE session=new.{owner} AND operation=new.{key})
            BEGIN SELECT RAISE(ABORT,'operation closed'); END;"));
    }
}

pub(super) fn received(tx: &Transaction<'_>, s: &str, op: &str) -> Result<bool> {
    static QUERY: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let mut sql = "SELECT 1 FROM service_ops WHERE session=?1 AND id=?3".to_owned();
        for &(table, owner, key) in RECEIPTS {
            sql.push_str(&format!(
                " UNION ALL SELECT 1 FROM {table} WHERE {owner}=?1 AND {key}=?2"
            ));
        }
        sql
    });
    if tx.prepare_cached(&QUERY)?.exists((s, op, command(op)))? {
        return Ok(true);
    }
    // A pre-receipt handoff retains its accepted operation in the editor
    // until that editor is replaced.
    super::handoff::accepted(tx, s, op)
}

// What the author knew is a commit precondition, not part of the durable command.
pub(super) fn fingerprint(request: &Request) -> Result<String> {
    match request {
        Request::Resume(q) => digest(&Resume {
            pause_mark: None,
            ..q.clone()
        }),
        Request::Prompt(q) => digest(&Prompt {
            held: None,
            pause_mark: None,
            own_holds: None,
            ..q.clone()
        }),
        _ => digest(request),
    }
}

pub(super) fn digest(request: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(request)?)
    ))
}

// Actor inputs omit some intent (e.g. draft revision and creation options).
// Bind that intent in the existing review receipt format, in the same commit.
// '/' cannot occur in an external operation. Old readers can decode this row.
pub(super) fn bind(
    tx: &Transaction<'_>,
    s: &str,
    op: &str,
    hash: &str,
    owner: &Principal,
) -> Result<()> {
    tx.execute(
        "INSERT INTO service_reviews VALUES(?,?,?,?)",
        (s, format!("request/{op}"), hash, serde_json::to_vec(owner)?),
    )?;
    Ok(())
}

pub(super) fn closed(tx: &Transaction<'_>, s: &str, op: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_closed WHERE session=? AND operation=?)",
        (s, op),
        |r| r.get(0),
    )?)
}

fn accepted(s: &str, op: &str, start: Option<Start>) -> Response {
    Response::Accepted(Accepted {
        tag: AcceptedTag::Accepted,
        stopping: None,
        session: s.into(),
        operation: op.into(),
        start,
    })
}

impl Joined {
    pub(super) fn close_number(&self, owner: &Principal, q: &Close) -> Result<CloseResult> {
        ensure!(owner.signed_in(), "person required");
        let (s, op) = (&q.session, &q.operation);
        ensure!(!self.db.needs_review(), "review required");
        self.db.write_with(|tx| {
            if let Some(reg) = Self::registration_in(tx, s)? {
                ensure!(
                    !reg.owner.signed_in() || reg.owner == *owner,
                    "person required"
                );
                ensure!(
                    self.selected
                        .as_ref()
                        .is_none_or(|a| a == reg.account().unwrap_or(&self.original)),
                    "unknown session"
                );
            } else {
                ensure!(
                    self.selected.is_none() && !purge::deleted(tx, s)?,
                    "unknown session"
                );
            }
            if received(tx, s, op)? {
                return Ok(CloseResult::Accepted(Accepted {
                    tag: AcceptedTag::Accepted,
                    stopping: None,
                    session: s.clone(),
                    operation: op.clone(),
                    start: None,
                }));
            }
            ensure!(!op.starts_with("notice:"), "reserved operation");
            tx.execute("INSERT OR IGNORE INTO service_closed VALUES(?,?)", (s, op))?;
            Ok(CloseResult::Closed(Closed {
                tag: ClosedTag::Closed,
                session: s.clone(),
                operation: op.clone(),
            }))
        })
    }

    pub(super) fn prior(&self, owner: &Principal, request: &Request) -> Result<Option<Response>> {
        let (op, s) = match request {
            Request::Lookup(q) => (q.operation.as_str(), q.session.as_str()),
            _ => match request.key() {
                Some(k) => k,
                None => return Ok(None),
            },
        };
        let reg = self.find_registration(s)?;
        if let Some(reg) = &reg {
            // A foreign agent must not learn that the number exists.
            // Its ordinary route supplies the same refusal as for a fresh ID.
            if !owner.signed_in() && &reg.owner != owner {
                return Ok(None);
            }
            if !owner.signed_in()
                && matches!(
                    request,
                    Request::Create(_)
                        | Request::Prompt(_)
                        | Request::Approve(_)
                        | Request::Resume(_)
                        | Request::SendNow(_)
                )
            {
                ensure!(
                    !self
                        .reader(reg)
                        .person_only(&reg.provider, Some(&reg.digest)),
                    "person required"
                );
            }
            ensure!(
                self.selected
                    .as_ref()
                    .is_none_or(|a| a == reg.account().unwrap_or(&self.original)),
                "unknown session"
            );
        } else if !owner.signed_in() {
            return Ok(None);
        }
        if self
            .db
            .read_with(|tx| Ok(closed(tx, s, op)? && !received(tx, s, op)?))?
        {
            bail!("operation closed")
        }
        if matches!(request, Request::Lookup(_)) {
            return Ok(None);
        }
        let Some(reg) = reg else { return Ok(None) };
        let (review, hash) = self.db.read_with(|tx| {
            let read = |name: &str| {
                tx.query_row(
                "SELECT input_id,principal FROM service_reviews WHERE session=? AND operation=?",
                (s,name),|r|Ok((r.get::<_,String>(0)?,r.get::<_,Vec<u8>>(1)?))).optional()
            };
            Ok((read(op)?, read(&format!("request/{op}"))?))
        })?;
        // A marked replay must name the hold at the original commit, even
        // if another tab has paused since. No mark goes into the receipt.
        let expected = match request {
            Request::Pause(q) if !q.paused => q.pause_mark.as_deref(),
            Request::Resume(q) => q.pause_mark.as_deref(),
            _ => None,
        };
        if let Some(mark) = expected
            && (hash.is_some() || review.is_some())
        {
            let bound = format!("request/{op}");
            let receipt = if hash.is_some() { &bound } else { op };
            ensure!(
                self.db
                    .read_with(|tx| pause_mark::through(tx, s, Some(receipt)))?
                    == mark,
                "operation conflict"
            );
        }
        if let Some((hash, by)) = hash {
            ensure!(
                by == serde_json::to_vec(owner)? && hash == fingerprint(request)?,
                "operation conflict"
            );
            if request.is_stored() {
                return Ok(Some(Response::Stored(Stored {
                    tag: StoredTag::Stored,
                    operation: op.into(),
                    session: s.into(),
                    trash_version: None,
                })));
            }
        } else if let Some((id, by)) = review {
            use receipt::Control;
            if request.is_stored() {
                ensure!(
                    by == match request {
                        Request::Pause(q) => serde_json::to_vec(&(
                            &id,
                            owner,
                            Pause {
                                pause_mark: None,
                                ..q.clone()
                            }
                        ))?,
                        _ => serde_json::to_vec(&(&id, owner, request))?,
                    } || (id == "restore"
                        && matches!(request, Request::Restore(_) | Request::RestoreShown(_))
                        && by
                            == serde_json::to_vec(&(
                                "restore",
                                owner,
                                Restore {
                                    tag: RestoreTag::Restore,
                                    session: s.into(),
                                    operation: op.into(),
                                    version: None
                                }
                            ))?),
                    "operation conflict"
                );
                return Ok(Some(Response::Stored(Stored {
                    tag: StoredTag::Stored,
                    operation: op.into(),
                    session: s.into(),
                    trash_version: if matches!(request, Request::Trash(_)) {
                        self.db.read_with(|tx| purge::version_of(tx, s, op))?
                    } else {
                        None
                    },
                })));
            }
            let same = match request {
                Request::EndAnyway(q) => {
                    id == q.end_id && by == Control::EndAnyway.encode(owner)?
                }
                Request::EndWorker(q) => {
                    id == q.attempt_id && by == Control::EndWorker.encode(owner)?
                }
                Request::Dismiss(q) => id == q.input_id && by == Control::Dismiss.encode(owner)?,
                // This receipt authorizes one evaluation. Its outcome can still be pending.
                Request::Reevaluate(q) if id == q.input_id && by == serde_json::to_vec(owner)? => {
                    return Ok(None);
                }
                Request::Resume(_) => by == Control::Resume.encode(owner)?,
                Request::Withdraw(q) => {
                    id == q.prompt && by == Control::WithdrawNotice.encode(owner)?
                }
                Request::Steer(q) if by == Control::Steer.encode(owner)? => {
                    return self.steer(owner, q).map(Some);
                }
                _ => false,
            };
            ensure!(same, "operation conflict");
        } else {
            if self.db.item(&key(s), &command(op))?.is_none() {
                return Ok(None);
            }
            if reg.creation==op && let Some(intent)=self.db.read_with(|tx|Ok(tx.query_row(
                "SELECT intent FROM service_forks WHERE session=?1 UNION ALL SELECT intent FROM service_duplicates WHERE session=?1",
                [s],|r|r.get::<_,Vec<u8>>(0)).optional()?))? {
                ensure!(matches!(request, Request::Fork(_)) && intent==serde_json::to_vec(&("fork",owner,request))?,"operation conflict");
            } else {
                self.legacy_match(owner,request,&reg)?;
            }
        }
        let start = if matches!(request, Request::Create(_) | Request::Fork(_)) {
            Some(self.reader(&reg).summary(s, &reg)?.start)
        } else {
            None
        };
        Ok(Some(accepted(s, op, start)))
    }
}

impl Joined {
    // Older journals have the original Pack input and its companion rows.
    // Compare only caller-supplied fields, never today's gate or worker.
    fn legacy_match(&self, owner: &Principal, r: &Request, reg: &Registration) -> Result<()> {
        let (op, s) = r.key().context("missing command")?;
        let id = command(op);
        ensure!(
            self.command_sender(s, &id, None)? == *owner,
            "operation conflict"
        );
        let old = self.message(s, &id)?;
        let submit = |text: &str, content: Option<Attachments>| -> Result<Value> {
            let text =
                if content.is_some() || text.chars().count() > 8192 || uploads::reference(text) {
                    uploads::More {
                        text: text.into(),
                        content,
                    }
                    .reference()?
                } else {
                    text.into()
                };
            Ok(json!({"id":op,"text":text,"by":owner.sender()}))
        };
        let same = match r {
            Request::Create(q) => {
                old["tag"] == "create"
                    && q.provider == reg.provider
                    && q.project.as_deref() == reg.project()
                    && old["first"]
                        == q.first
                            .as_deref()
                            .map(|t| submit(t, None))
                            .transpose()?
                            .unwrap_or_default()
                    && self.db.read_with(|tx| {
                        Ok(linked::ids(tx, s)? == q.sources.clone().unwrap_or_default()
                            && summary::same_title(tx, s, q.title.as_deref())?
                            && profiles::binding(tx, s)? == q.agent)
                    })?
            }
            Request::Prompt(q) => {
                old["tag"] == "submit"
                    && old["prompt"] == submit(&q.text, q.content.clone())?
                    && (old["front"] == true) == (q.front == Some(true))
                    && old["after_stop"] == json!(q.after_stop)
            }
            Request::Approve(q) => {
                old["tag"] == "approve"
                    && old["epoch"] == q.epoch
                    && old["sequence"] == q.sequence
                    && old["request"] == q.request
                    && old["option"] == q.option
                    && self.db.read_with(|tx| form::stored(tx, s, &id))? == q.answer
            }
            Request::Resume(_) => old["tag"] == "resume" && old["now"].is_null(),
            Request::SendNow(q) => {
                (old["tag"] == "resume" && old["now"] == q.prompt)
                    || (old["tag"] == "send_now" && old["prompt"] == q.prompt)
            }
            Request::Stop(q) => {
                old["tag"] == "stop"
                    && old["prompt"] == q.prompt
                    && (old["turn_only"] == true) == (q.turn_only == Some(true))
            }
            Request::Clear(q) => old["tag"] == "clear" && old["expected"] == json!(q.expected),
            Request::Withdraw(q) => old["tag"] == "withdraw" && old["prompt"] == q.prompt,
            Request::Replace(q) => {
                old["tag"] == "replace" && old["prompt"] == q.prompt && old["text"] == q.text
            }
            Request::Reorder(q) => {
                old["tag"] == "reorder"
                    && old["expected"] == json!(q.expected)
                    && old["prompts"] == json!(q.prompts)
            }
            _ => false,
        };
        ensure!(same, "operation conflict");
        self.check_draft_receipt(r)
    }
}

impl Joined {
    pub(crate) fn restore_mark(&self) -> Result<String> {
        let generation = self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT generation FROM reviews ORDER BY rowid DESC LIMIT 1",
                    [],
                    |r| r.get::<_, Vec<u8>>(0),
                )
                .optional()?)
        })?;
        Ok(format!(
            "{:x}",
            Sha256::digest(generation.as_deref().unwrap_or(b"first"))
        )[..24]
            .to_owned())
    }
}
