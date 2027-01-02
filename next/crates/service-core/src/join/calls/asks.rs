//! Calls that wait for the owner: an agent names a preset that only a person
//! may allow, for this one call. The limits and words are of the old system.
//! Every query here finds its rows by the key of one caller or of one ask, or
//! by an index with the open ones only.
//!
//! An ask stands among the receipts of its caller, under a name with a slash,
//! which no operation has. So the release before starts on the ledger: it
//! passes over these rows, and deletes them with the caller.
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

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Waiting,
    Once,
    Declined,
}

/// From the ask to the end of its start. A call that was accepted has its own
/// row in agent_calls.
#[derive(Serialize, Deserialize)]
struct Ask {
    call: String,
    operation: String,
    digest: String,
    start: Start,
    provider: String,
    purpose: String,
    preset: String,
    summary: String,
    seen: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    decided: Option<u64>,
    revision: u64,
    state: State,
    /// Nothing is left to start.
    settled: bool,
    /// As in `agent_calls`: none, owed, queued or dropped.
    notice: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    notice_text: Option<String>,
}
impl Ask {
    /// Those of one caller, or of one index, in the order of their rows.
    fn all(
        tx: &Transaction<'_>,
        which: &str,
        of: impl rusqlite::Params,
    ) -> Result<Vec<(String, Self)>> {
        let mut query = tx.prepare(&format!(
            "SELECT caller,receipt FROM agent_operations WHERE operation GLOB 'ask/*' AND {which}"
        ))?;
        let rows = query.query_map(of, |r| Ok((r.get(0)?, r.get::<_, String>(1)?)))?;
        rows.map(|row| {
            let (caller, raw) = row?;
            Ok((caller, serde_json::from_str(&raw)?))
        })
        .collect()
    }
    fn find(tx: &Transaction<'_>, caller: &str, id: &str) -> Result<Option<Self>> {
        let found = Self::all(tx, "caller=? AND operation='ask/'||?", (caller, id))?;
        Ok(found.into_iter().next().map(|(_, ask)| ask))
    }
    /// The newest one of this operation.
    fn of(tx: &Transaction<'_>, caller: &str, op: &str) -> Result<Option<Self>> {
        let found = Self::all(
            tx,
            "caller=? AND json_extract(receipt,'$.operation')=? ORDER BY rowid DESC LIMIT 1",
            (caller, op),
        )?;
        Ok(found.into_iter().next().map(|(_, ask)| ask))
    }
    /// The newest one of this operation that still counts.
    fn live(tx: &Transaction<'_>, caller: &str, op: &str, now: u64) -> Result<Option<Self>> {
        Ok(Self::of(tx, caller, op)?.filter(|ask| match ask.state {
            State::Waiting => ask.waits(now),
            // A start that failed has used its answer.
            State::Once => !ask.settled && !ask.late(now),
            State::Declined => !ask.late(now),
        }))
    }
    /// Its answer is too old to start anything.
    fn late(&self, now: u64) -> bool {
        now.saturating_sub(self.decided.unwrap_or(0)) >= DECIDED_MS
    }
    fn waits(&self, now: u64) -> bool {
        self.state == State::Waiting && now.saturating_sub(self.seen) < WAITING_MS
    }
    fn save(&self, tx: &Transaction<'_>, caller: &str) -> Result<()> {
        ensure!(
            tx.execute(
                "UPDATE agent_operations SET receipt=? WHERE caller=? AND operation='ask/'||?",
                (serde_json::to_string(self)?, caller, &self.call),
            )? == 1,
            "unknown ask"
        );
        Ok(())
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
    let now = (root.now)();
    let gate = root.db.write_with(|tx| {
        live(tx, parent, false)?;
        if let Some(mut row) = Ask::live(tx, parent, op, now)? {
            if row.digest != digest || row.preset != preset.id {
                return Ok(Gate::Conflict(row.call));
            }
            return Ok(match row.state {
                State::Once => Gate::Open,
                State::Waiting if start.ask => {
                    row.seen = now;
                    row.save(tx, parent)?;
                    Gate::Pending(Some(row.call))
                }
                State::Waiting => Gate::Unasked,
                State::Declined => Gate::Declined,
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
        let ask = Ask {
            call: id.clone(),
            operation: op.into(),
            digest: digest.clone(),
            start: start.clone(),
            provider,
            purpose: start.purpose.clone(),
            preset: preset.id.into(),
            summary: start.about.clone(),
            seen: now,
            decided: None,
            revision: next(tx, parent)?,
            state: State::Waiting,
            settled: false,
            notice: "none".into(),
            notice_text: None,
        };
        tx.execute(
            "INSERT INTO agent_operations(caller,operation,digest,created_ms,receipt)
             VALUES(?,'ask/'||?,?,?,?)",
            (parent, &id, digest, now, serde_json::to_string(&ask)?),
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
        "SELECT coalesce(max(json_extract(receipt,'$.revision')),0)+1 FROM agent_operations
         WHERE caller=? AND operation GLOB 'ask/*'",
        [caller],
        |r| r.get(0),
    )?)
}

/// At most `MOST_WAITING` still count, because no more are written.
fn waiting(tx: &Transaction<'_>, caller: &str, now: u64) -> Result<Vec<Ask>> {
    let which = "caller=? AND json_extract(receipt,'$.state')='waiting' ORDER BY rowid";
    Ok(Ask::all(tx, which, [caller])?
        .into_iter()
        .map(|(_, ask)| ask)
        .filter(|ask| ask.waits(now))
        .collect())
}

/// What the owner is asked now, for the page.
pub(in crate::join) fn describe(
    tx: &Transaction<'_>,
    session: &str,
    now: u64,
) -> Result<Option<CallAsks>> {
    let mut rows = waiting(tx, session, now)?;
    let Some(last) = rows.iter().map(|ask| ask.seen).max() else {
        return Ok(None);
    };
    let ids = rows.iter().map(|ask| ask.call.clone()).collect();
    rows.truncate(MOST_SHOWN);
    Ok(Some(CallAsks {
        ids,
        items: rows
            .into_iter()
            .map(|ask| CallAsk {
                id: ask.call,
                agent: ask.provider,
                purpose: ask.purpose,
                summary: ask.summary,
                preset: ask.preset,
            })
            .collect(),
        revision: next(tx, session)? - 1,
        until_ms: last + WAITING_MS,
    }))
}

/// The preset that the owner allowed for the call that made this child.
pub(in crate::join) fn allowed(
    tx: &Transaction<'_>,
    child: &str,
) -> Result<Option<call_presets::Preset>> {
    let first: Option<(String, String)> = tx
        .query_row(
            "SELECT caller,operation FROM agent_calls WHERE child=? ORDER BY rowid LIMIT 1",
            [child],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((caller, op)) = first else {
        return Ok(None);
    };
    let ask = Ask::of(tx, &caller, &op)?.filter(|a| a.state == State::Once && a.settled);
    Ok(ask.and_then(|ask| call_presets::restricted(&ask.provider, &ask.preset)))
}

/// In the write that accepts the call. An answer is good for one start.
pub(super) fn spend(
    tx: &Transaction<'_>,
    caller: &str,
    op: &str,
    digest: &str,
    preset: Option<&str>,
    now: u64,
) -> Result<()> {
    let mut ask = Ask::of(tx, caller, op)?.context(PresetDenied)?;
    ensure!(
        ask.state == State::Once
            && !ask.settled
            && !ask.late(now)
            && ask.digest == digest
            && Some(ask.preset.as_str()) == preset,
        PresetDenied
    );
    ask.settled = true;
    ask.save(tx, caller)
}

fn titled(start: &Start) -> &str {
    if start.title.is_empty() || start.title == start.purpose {
        "restricted preset call"
    } else {
        &start.title
    }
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
                let Some(mut ask) = Ask::find(tx, &q.session, id)?.filter(|ask| ask.waits(now))
                else {
                    continue;
                };
                any = true;
                ask.decided = Some(now);
                ask.revision = revision;
                if once {
                    ask.state = State::Once;
                } else {
                    let (op, preset) = (&ask.operation, &ask.preset);
                    let text = format!(
                        "[Matrix] Owner declined {preset} approval for operation {op} ({}). Fall back to automatic routing (omit preset) instead of retrying {preset}.",
                        titled(&ask.start)
                    );
                    ask.state = State::Declined;
                    ask.settled = true;
                    ask.notice = "owed".into();
                    ask.notice_text = Some(text);
                }
                ask.save(tx, &q.session)?;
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
            Ask::all(
                tx,
                "json_extract(receipt,'$.state')='once' AND json_extract(receipt,'$.settled')=0
                 ORDER BY rowid LIMIT ?",
                [TOGETHER],
            )
        })?;
        // What is wrong with one caller keeps no other from its start.
        let mut done = Ok(());
        for (caller, ask) in due {
            let one = self.start_one(caller, ask, limits).await;
            done = done.and(one);
        }
        done
    }

    async fn start_one(&self, caller: String, due: Ask, limits: Limits) -> Result<()> {
        let late = due.late((self.now)());
        let gone = self
            .db
            .read_with(|tx| Ok(manage::trashed(tx, &caller)?.is_some()))?;
        // Its Machine may still be on its way after a restart. A call that
        // starts without it fails at once. A late one ends, also without a place.
        let away = !gone && !late && route(self, &self.registration(&caller)?)?.offline();
        // An answer of long ago starts nothing, also after a way back.
        let result = if gone {
            Ok(Value::Null)
        } else if late {
            Err(anyhow::anyhow!("the answer is too old"))
        } else if away {
            Err(anyhow::anyhow!("its Machine is away"))
        } else {
            managed::launch(
                self,
                &caller,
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
                None if !late => return Ok(()),
                None => Some("unavailable"),
            },
        };
        let text = detail.map(|detail| {
            format!(
                "[Matrix] Owner approved {} for operation {}, but the call could not start ({detail}).",
                due.preset, due.operation
            )
        });
        self.db.write_with(|tx| {
            // The write that accepted the call has settled it already.
            let Some(mut ask) = Ask::find(tx, &caller, &due.call)?.filter(|ask| !ask.settled)
            else {
                return Ok(());
            };
            ask.settled = true;
            if text.is_some() {
                ask.notice = "owed".into();
                ask.notice_text = text;
            }
            ask.save(tx, &caller)
        })?;
        self.changed(&caller);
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
    for (caller, mut ask) in Ask::all(tx, "TRUE", [])? {
        ask.settled = true;
        if ask.state == State::Waiting {
            ask.state = State::Declined;
            ask.decided = Some(ask.seen);
        }
        if ask.notice == "owed" {
            ask.notice = "dropped".into();
        }
        ask.save(tx, &caller)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::BTreeMap,
        sync::{
            Arc,
            atomic::{AtomicU64, Ordering::Relaxed},
        },
    };
    fn add(
        tx: &Transaction<'_>,
        caller: &str,
        (id, op): (&str, &str),
        state: State,
        notice: &str,
        decided: u64,
    ) -> Result<()> {
        let ask = json!({"call":id,"operation":op,"digest":"d","provider":"codex",
            "start":{"image":null,"provider":"codex","account":null,"chosen":"asked","ask":true,
                "about":"","purpose":"review","instruction":"x","child":null,
                "context":{"files":[],"root":null,"task":null,"base":null,"fresh":false},
                "title":"","preset":"astra-6-3-max","risk":null,"reason":null,"notify":true},
            "purpose":"review","preset":"astra-6-3-max","summary":"","seen":1,"decided":decided,
            "revision":1,"state":state,"settled":false,"notice":notice,"notice_text":"told"});
        tx.execute(
            "INSERT INTO agent_operations VALUES(?,'ask/'||?,'d',1,?)",
            (caller, id, ask.to_string()),
        )?;
        Ok(())
    }

    /// The account of the first caller has no place any more.
    #[tasks::test]
    async fn a_caller_without_an_account_keeps_no_other_from_its_start() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = ledger::Journal::create(&dir.path().join("db"), &dir.path().join("stamp"))?;
        Joined::install_events(&db)?;
        let now = Arc::new(AtomicU64::new(DECIDED_MS + 1));
        let clock = now.clone();
        let member = Joined::new(db.clone(), Arc::default(), "of-codex".into());
        let root = Joined::new(db.clone(), Arc::default(), "of-codex".into())
            .directory(BTreeMap::from([(
                "of-codex".into(),
                ("codex".into(), member),
            )]))
            .with_clock(move || clock.load(Relaxed));
        db.write_with(|tx| {
            control::install(tx)?;
            for (s, provider, decided) in [("n-lost", "grok", 2), ("n-late", "codex", 1)] {
                let reg = json!({"owner":{"Person":"me"},"provider":provider,"digest":"d",
                    "creation":"one","scope":format!("account/of-{provider}")});
                tx.execute(
                    "INSERT INTO service_sessions VALUES(?,?)",
                    (s, serde_json::to_vec(&reg)?),
                )?;
                add(
                    tx,
                    s,
                    (&format!("apr-{s}"), "one"),
                    State::Once,
                    "none",
                    decided,
                )?;
            }
            Ok(())
        })?;
        let ended = |s: &str| {
            db.read_with(|tx| {
                let ask = Ask::of(tx, s, "one")?.context("ask")?;
                Ok((ask.settled, ask.notice))
            })
        };
        let limits = Limits::default();
        assert!(root.start_approved(limits).await.is_err());
        assert_eq!(ended("n-lost")?, (false, "none".into()));
        assert_eq!(ended("n-late")?, (true, "owed".into()));
        // Its own answer ends as well.
        now.fetch_add(1, Relaxed);
        root.start_approved(limits).await?;
        assert_eq!(ended("n-lost")?, (true, "owed".into()));
        Ok(())
    }

    #[test]
    fn an_answer_starts_one_call_and_none_after_a_restore() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        tx.execute_batch("CREATE TABLE service_sessions(session TEXT PRIMARY KEY);")?;
        control::install(&tx)?;
        tx.execute_batch("INSERT INTO service_sessions VALUES('p');")?;
        let add =
            |id: &str, op: &str, state, notice: &str| add(&tx, "p", (id, op), state, notice, 1);
        add("apr-1", "one", State::Once, "none")?;
        add("apr-2", "two", State::Once, "none")?;
        add("apr-3", "three", State::Waiting, "owed")?;
        let spend = |op, digest, preset| super::spend(&tx, "p", op, digest, Some(preset), 2);
        assert!(spend("one", "other", "astra-6-3-max").is_err());
        assert!(spend("one", "d", "astra-6-3-ultra").is_err());
        assert!(spend("three", "d", "astra-6-3-max").is_err());
        // The answer counts for half an hour, for the gate and for the write.
        let end = 1 + DECIDED_MS;
        assert!(super::spend(&tx, "p", "one", "d", Some("astra-6-3-max"), end).is_err());
        assert!(Ask::live(&tx, "p", "one", end)?.is_none());
        assert!(Ask::live(&tx, "p", "one", end - 1)?.is_some());
        spend("one", "d", "astra-6-3-max")?;
        assert!(spend("one", "d", "astra-6-3-max").is_err());

        control::park(&tx, 5)?;
        assert!(spend("two", "d", "astra-6-3-max").is_err());
        assert!(waiting(&tx, "p", 2)?.is_empty());
        let owed = format!(
            "SELECT 1 FROM {} WHERE notice='owed'",
            calls_notice::OWING.replace("FROM agent_calls", "FROM (SELECT * FROM agent_watches)")
        );
        assert!(!tx.prepare(&owed)?.exists([])?);
        Ok(())
    }
}
