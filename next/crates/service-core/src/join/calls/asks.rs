//! Calls that wait for the owner: an agent names a preset that only a person
//! may allow, for this one call. The limits and words are of the old system.
//! Every query here finds its rows by the key of one caller or of one ask, or
//! by an index with the open ones only.
use super::{managed::Start, *};

/// An ask that the agent did not repeat and nobody answered.
const WAITING_MS: u64 = 15 * 60_000;
/// An answer counts this long, also for a call that cannot start yet.
const DECIDED_MS: u64 = 30 * 60_000;
const MOST_WAITING: usize = 32;
const MOST_SHOWN: usize = 8;
/// Starts that one look tries.
const TOGETHER: u32 = 32;

/// What a call with a preset for the owner may do now.
#[derive(Debug, PartialEq)]
pub enum Gate {
    /// It needs no answer, or has it.
    Open,
    /// It names such a preset and does not ask.
    Unasked,
    /// Without an ID too many wait already.
    Pending(Option<String>),
    Declined,
    /// The answer is, or will be, for other words.
    Conflict(String),
}

struct Ask {
    id: String,
    digest: String,
    preset: String,
    state: String,
    settled: bool,
    seen: u64,
    decided: Option<u64>,
}
impl Ask {
    /// The newest one of this operation that still counts.
    fn live(tx: &Transaction<'_>, caller: &str, op: &str, now: u64) -> Result<Option<Self>> {
        let row = tx
            .query_row(
                "SELECT call,digest,preset,state,settled,seen_ms,decided_ms FROM agent_call_asks
                 WHERE caller=? AND operation=? ORDER BY rowid DESC LIMIT 1",
                (caller, op),
                |r| {
                    Ok(Self {
                        id: r.get(0)?,
                        digest: r.get(1)?,
                        preset: r.get(2)?,
                        state: r.get(3)?,
                        settled: r.get(4)?,
                        seen: r.get(5)?,
                        decided: r.get(6)?,
                    })
                },
            )
            .optional()?;
        Ok(row.filter(|row| match row.state.as_str() {
            "waiting" => now.saturating_sub(row.seen) < WAITING_MS,
            // A start that failed has used its answer.
            "once" => !row.settled,
            _ => now.saturating_sub(row.decided.unwrap_or(0)) < DECIDED_MS,
        }))
    }
}

/// Before anything else of a managed start. The same operation finds its ask
/// again, and an accepted call its receipt.
pub fn gate(
    root: &Joined,
    parent: &str,
    op: &str,
    start: &mut Start,
    (action, args): (&str, &mut Value),
) -> Result<Gate> {
    let Some(preset) = start
        .preset
        .as_deref()
        .and_then(|id| call_presets::restricted(&start.provider, id))
    else {
        return Ok(Gate::Open);
    };
    // The caller hears of the end in any case, and may ask again without it.
    start.notify = true;
    start.chosen = Some(managed::Chosen::Asked);
    if let Some(map) = args.as_object_mut() {
        map.remove("notify");
        map.remove("ask");
    }
    if receipt(root, parent, op)?.is_some() {
        return Ok(Gate::Open);
    }
    let digest = start.digest(action, args)?;
    let provider = start.provider.clone();
    let stored = serde_json::to_vec(start)?;
    let now = (root.now)();
    let gate = root.db.write_with(|tx| {
        live(tx, parent, false)?;
        if let Some(row) = Ask::live(tx, parent, op, now)? {
            if row.digest != digest || row.preset != preset.id {
                return Ok(Gate::Conflict(row.id));
            }
            return Ok(match row.state.as_str() {
                "once" => Gate::Open,
                "waiting" if start.ask => {
                    tx.execute(
                        "UPDATE agent_call_asks SET seen_ms=? WHERE call=?",
                        (now, &row.id),
                    )?;
                    Gate::Pending(Some(row.id))
                }
                "waiting" => Gate::Unasked,
                _ => Gate::Declined,
            });
        }
        if !start.ask {
            return Ok(Gate::Unasked);
        }
        if waiting(tx, parent, now)?.len() >= MOST_WAITING {
            return Ok(Gate::Pending(None));
        }
        let id = format!(
            "apr-{}",
            &super::digest((parent, op, preset.id, now))?[..24]
        );
        // Its caller is told, so it is in the place of a child as well.
        tx.execute(
            "INSERT INTO agent_call_asks(call,caller,child,operation,digest,start,provider,
             purpose,preset,summary,created_ms,seen_ms,revision)
             VALUES(?1,?2,?2,?3,?4,?5,?6,?7,?8,?9,?10,?10,?11)",
            rusqlite::params![
                id,
                parent,
                op,
                digest,
                stored,
                provider,
                start.purpose,
                preset.id,
                start.about,
                now,
                next(tx, parent)?
            ],
        )?;
        Ok(Gate::Pending(Some(id)))
    })?;
    if matches!(gate, Gate::Pending(_)) {
        root.changed(parent);
    }
    Ok(gate)
}

/// Every change of what waits has the next number, so that the page can tell
/// its question from a newer one.
fn next(tx: &Transaction<'_>, caller: &str) -> Result<u64> {
    Ok(tx.query_row(
        "SELECT coalesce(max(revision),0)+1 FROM agent_call_asks WHERE caller=?",
        [caller],
        |r| r.get(0),
    )?)
}

/// At most `MOST_WAITING`, because no more are written.
fn waiting(tx: &Transaction<'_>, caller: &str, now: u64) -> Result<Vec<(CallAsk, u64)>> {
    let mut query = tx.prepare(
        "SELECT call,provider,purpose,summary,preset,seen_ms FROM agent_call_asks
         WHERE caller=? AND state='waiting' AND seen_ms>? ORDER BY rowid",
    )?;
    Ok(query
        .query_map((caller, now.saturating_sub(WAITING_MS)), |r| {
            Ok((
                CallAsk {
                    id: r.get(0)?,
                    agent: r.get(1)?,
                    purpose: r.get(2)?,
                    summary: r.get(3)?,
                    preset: r.get(4)?,
                },
                r.get(5)?,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?)
}

/// What the owner is asked now, for the page.
pub(in crate::join) fn describe(
    tx: &Transaction<'_>,
    session: &str,
    now: u64,
) -> Result<Option<CallAsks>> {
    let mut rows = waiting(tx, session, now)?;
    let Some(last) = rows.iter().map(|(_, seen)| *seen).max() else {
        return Ok(None);
    };
    let ids = rows.iter().map(|(ask, _)| ask.id.clone()).collect();
    rows.truncate(MOST_SHOWN);
    Ok(Some(CallAsks {
        ids,
        items: rows.into_iter().map(|(ask, _)| ask).collect(),
        revision: next(tx, session)? - 1,
        until_ms: last + WAITING_MS,
    }))
}

/// In the write that accepts the call. An answer is good for one start.
pub(super) fn spend(
    tx: &Transaction<'_>,
    caller: &str,
    op: &str,
    digest: &str,
    preset: Option<&str>,
) -> Result<()> {
    ensure!(
        tx.execute(
            "UPDATE agent_call_asks SET settled=1 WHERE caller=? AND operation=? AND digest=?
             AND preset=? AND state='once' AND settled=0",
            (caller, op, digest, preset),
        )? == 1,
        PresetDenied
    );
    Ok(())
}

fn titled(start: &Start) -> &str {
    if start.title.is_empty() || start.title == start.purpose {
        "restricted preset call"
    } else {
        &start.title
    }
}

/// An approved call whose start is still to come.
struct Due {
    id: String,
    caller: String,
    operation: String,
    digest: String,
    start: Start,
    decided: u64,
}

impl Joined {
    /// The answer of the owner, for exactly the asks that the page showed.
    /// False if none of them still waits.
    pub(crate) fn decide_asks(&self, who: Caller, q: &PersonDecision) -> Result<bool> {
        ensure!(
            self.owns_session(who, &q.session) && !self.db.needs_review(),
            "missing session"
        );
        let now = (self.now)();
        let once = q.decision == AskDecision::Once;
        let any = self.db.write_with(|tx| {
            shelved::open(tx, &q.session)?;
            let revision = next(tx, &q.session)?;
            let mut any = false;
            for id in &q.presented {
                let found: Option<(String, String, Vec<u8>)> = tx
                    .query_row(
                        "SELECT operation,preset,start FROM agent_call_asks
                         WHERE call=? AND caller=? AND state='waiting' AND seen_ms>?",
                        (id, &q.session, now.saturating_sub(WAITING_MS)),
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((op, preset, start)) = found else {
                    continue;
                };
                any = true;
                if once {
                    tx.execute(
                        "UPDATE agent_call_asks SET state='once',decided_ms=?,revision=? WHERE call=?",
                        (now, revision, id),
                    )?;
                    continue;
                }
                let start: Start = serde_json::from_slice(&start)?;
                let text = format!(
                    "[Matrix] Owner declined {preset} approval for operation {op} ({}). Fall back to automatic routing (omit preset) instead of retrying {preset}.",
                    titled(&start)
                );
                tx.execute(
                    "UPDATE agent_call_asks SET state='declined',decided_ms=?,revision=?,settled=1,
                     notice='owed',notice_text=? WHERE call=?",
                    (now, revision, text, id),
                )?;
            }
            Ok(any)
        })?;
        if any {
            self.changed(&q.session);
            self.wake_dispatch();
        }
        Ok(any)
    }

    /// Starts what the owner allowed, as if its agent had asked again. Only
    /// one task of the service does this. What it leaves is for the next look,
    /// also after a restart.
    pub(crate) async fn start_approved(&self, limits: Limits) -> Result<()> {
        if self.db.needs_review() {
            return Ok(());
        }
        let due = self.db.read_with(|tx| {
            let mut query = tx.prepare(
                "SELECT call,caller,operation,digest,start,decided_ms FROM agent_call_asks
                 WHERE state='once' AND settled=0 ORDER BY rowid LIMIT ?",
            )?;
            let rows = query.query_map([TOGETHER], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get::<_, Vec<u8>>(4)?,
                    r.get(5)?,
                ))
            })?;
            rows.map(|row| {
                let (id, caller, operation, digest, start, decided) = row?;
                Ok(Due {
                    id,
                    caller,
                    operation,
                    digest,
                    start: serde_json::from_slice(&start)?,
                    decided,
                })
            })
            .collect::<Result<Vec<_>>>()
        })?;
        for due in due {
            self.start_one(due, limits).await?;
        }
        Ok(())
    }

    async fn start_one(&self, due: Due, limits: Limits) -> Result<()> {
        let (id, preset) = (due.id, due.start.preset.clone().unwrap_or_default());
        let gone = self
            .db
            .read_with(|tx| Ok(manage::trashed(tx, &due.caller)?.is_some()))?;
        // Its Machine may still be on its way after a restart. A call that
        // starts without it fails at once.
        let away = !gone && route(self, &self.registration(&due.caller)?)?.offline();
        let result = if gone {
            Ok(Value::Null)
        } else if away {
            Err(anyhow::anyhow!("its Machine is away"))
        } else {
            managed::launch(
                self,
                &due.caller,
                due.start,
                due.digest,
                due.operation.clone(),
                limits,
            )
            .await
        };
        let detail = match &result {
            // The write that accepted it has settled it. An earlier receipt
            // or a caller in the Trash ends it here.
            Ok(_) => None,
            Err(error) => match refusal(error) {
                Some(code) => Some(code),
                None if (self.now)().saturating_sub(due.decided) < DECIDED_MS => return Ok(()),
                None => Some("unavailable"),
            },
        };
        let text = detail.map(|detail| {
            format!(
                "[Matrix] Owner approved {preset} for operation {}, but the call could not start ({detail}).",
                due.operation
            )
        });
        self.db.write_with(|tx| {
            tx.execute(
                "UPDATE agent_call_asks SET settled=1,notice_text=?2,
                 notice=CASE WHEN ?2 IS NULL THEN 'none' ELSE 'owed' END
                 WHERE call=?1 AND settled=0",
                (&id, &text),
            )?;
            Ok(())
        })?;
        self.changed(&due.caller);
        self.wake_dispatch();
        Ok(())
    }
}

/// The code of a refusal that the same call gets again.
fn refusal(error: &anyhow::Error) -> Option<&'static str> {
    if let Some(no) = error.downcast_ref::<managed::NoSource>() {
        return (*no != managed::BUSY).then_some(no.0);
    }
    if let Some(control::create::No(code, _)) = error.downcast_ref() {
        return Some(code);
    }
    if error.is::<managed::TurnLimit>() {
        return Some("call_limit");
    }
    (error.is::<PresetDenied>()).then_some("preset_refused")
}

/// In a copy of a lost service nothing starts by itself.
pub(in crate::join) fn park(tx: &Transaction<'_>) -> Result<()> {
    tx.execute(
        "UPDATE agent_call_asks SET settled=1,state=CASE state WHEN 'waiting' THEN 'declined' ELSE state END,
         decided_ms=coalesce(decided_ms,seen_ms),notice=CASE notice WHEN 'owed' THEN 'dropped' ELSE notice END",
        [],
    )?;
    Ok(())
}
