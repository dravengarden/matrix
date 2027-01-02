//! What one session asks of another through control.apply: the receipt of the
//! operation, and the watch that tells the sender how its message ended.
use super::*;
use acts::{ELSEWHERE, PERSON_ONLY};
use rusqlite::{OptionalExtension, Transaction};
use std::collections::BTreeSet;

pub mod acts;
pub mod content;
pub mod copies;
pub mod create;
pub(super) mod delegated;
pub mod edits;
mod goal;
pub mod gone;
pub mod inline;
pub mod installs;
pub mod plugins;
pub(crate) mod routes;
pub mod served;
mod wave;
pub(super) use goal::Progress;
pub mod past;
mod rows;
pub mod troubles;

/// A watch older than this stops silently; the sender can still read state.
const MAX_WATCH_MS: u64 = 24 * 60 * 60 * 1000;
const MAX_WATCHES: usize = 256;
const EXCERPT_CHARS: usize = 1200;
/// A busy turn with no activity for this long is reported once.
const IDLE_REMINDER_AFTER_MS: u64 = 30 * 60 * 1000;
/// Do not start a planner turn merely to report a stalled peer after this
/// much parent inactivity.
const IDLE_PARENT_ALERT_AFTER_MS: u64 = 5 * 60 * 1000;
/// Prompts under this prefix come from a session, never from a person.
const PREFIX: &str = "agent-";
pub(crate) const WIDER: &str =
    "not accepted: the target session has a wider access mode than the calling session";

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS agent_operations(
          caller TEXT NOT NULL REFERENCES service_sessions(session),
          operation TEXT NOT NULL, digest TEXT NOT NULL, created_ms INTEGER NOT NULL,
          receipt TEXT NOT NULL, PRIMARY KEY(caller,operation)) STRICT;
         CREATE TABLE IF NOT EXISTS agent_watches(
          call TEXT PRIMARY KEY,
          caller TEXT NOT NULL REFERENCES service_sessions(session),
          child TEXT NOT NULL REFERENCES service_sessions(session),
          prompt TEXT NOT NULL, created_ms INTEGER NOT NULL,
          state TEXT NOT NULL DEFAULT 'open' CHECK(state IN ('open','ended')),
          notice_text TEXT,
          notice TEXT NOT NULL DEFAULT 'none' CHECK(notice IN ('none','owed','queued','dropped')),
          CHECK(caller<>child), CHECK((state='open')=(notice='none')),
          CHECK(notice NOT IN ('owed','queued') OR notice_text IS NOT NULL)) STRICT;
         CREATE INDEX IF NOT EXISTS agent_watch_open ON agent_watches(created_ms) WHERE state='open';
         CREATE INDEX IF NOT EXISTS agent_watch_caller ON agent_watches(caller,child);
         CREATE INDEX IF NOT EXISTS agent_watch_child ON agent_watches(child);
         CREATE INDEX IF NOT EXISTS agent_task ON agent_operations(caller,json_extract(receipt,'$.result.session_id'))
          WHERE json_extract(receipt,'$.task_id') IS NOT NULL;
         CREATE INDEX IF NOT EXISTS agent_shown ON agent_operations(json_extract(receipt,'$.shown.session')) WHERE json_extract(receipt,'$.shown.session') IS NOT NULL;
         CREATE INDEX IF NOT EXISTS agent_past ON agent_operations(caller) WHERE json_extract(receipt,'$.past') IS NOT NULL;
         CREATE INDEX IF NOT EXISTS agent_watch_due ON agent_watches(notice) WHERE notice='owed';",
    )?;
    tx.execute_batch(include_str!("calls/rounds.sql"))?;
    tx.execute_batch(include_str!("calls/asks.sql"))?;
    Ok(())
}

/// In a copy of a lost service. Nobody is told by itself, as for calls.
pub(super) fn park(tx: &Transaction<'_>, _: u64) -> Result<()> {
    tx.execute(
        "UPDATE agent_watches SET state='ended',notice='dropped' WHERE state='open' OR notice='owed'",
        [],
    )?;
    tx.execute(
        "UPDATE agent_operations SET receipt=json_remove(receipt,'$.past') WHERE json_extract(receipt,'$.past') IS NOT NULL",
        [],
    )?;
    calls::asks::park(tx)?;
    installs::park(tx)
}

/// The number under which the target knows this operation of the caller.
pub fn domain_operation(caller: &str, operation: &str) -> Result<String> {
    use sha2::{Digest, Sha256};
    let raw = serde_json::to_vec(&(caller, operation))?;
    Ok(format!("{PREFIX}{:x}", Sha256::digest(raw)))
}

pub(super) fn is_message(id: &str) -> bool {
    id.strip_prefix("command:")
        .is_some_and(|id| id.starts_with(PREFIX))
}

/// A session asked for this command, and its owner stands for it. The record
/// names the session. It starts a worker like any program, never like a person.
pub(super) fn by_session(id: &str, sender: &Principal) -> bool {
    matches!(sender, Principal::Agent(_))
        && (is_message(id)
            || id.starts_with("command:reload/agent-")
            || id.starts_with("command:now-agent-")
            || id.starts_with("command:stop-agent-"))
}

/// The session that sent this message, for the page.
pub(super) fn from_session(tx: &Transaction<'_>, session: &str, id: &str) -> Result<Option<Id>> {
    if !is_message(id) {
        return Ok(None);
    }
    let by: Option<Vec<u8>> = tx
        .query_row(
            "SELECT principal FROM service_ops WHERE session=? AND id=?",
            (session, id),
            |r| r.get(0),
        )
        .optional()?;
    Ok(
        match by.as_deref().map(serde_json::from_slice).transpose()? {
            Some(Principal::Agent(from)) => Some(from),
            _ => None,
        },
    )
}

/// One accepted operation. Its receipt is part of the transaction that also
/// stores the effect, so there is never one without the other.
#[derive(Clone)]
pub struct Order {
    pub caller: String,
    pub operation: String,
    pub digest: String,
    pub receipt: Value,
    /// The watch to open on the message.
    pub watch: Option<String>,
    /// The turn that has to run still when the message is stored.
    pub turn: Option<DeliveryTarget>,
    /// It gives no work to the target, so the access modes do not matter.
    pub plain: bool,
    /// The revision at which the session slept with nothing waiting. A pause
    /// or a message since then is not touched.
    pub asleep: Option<u64>,
    /// Where the session goes that this order creates.
    pub place: Option<create::Place>,
    pub route: Option<routes::Pin>,
    /// It only helps a message forward that is stored with its own receipt.
    pub helps: bool,
    /// Refused while nobody knows whether a prompt there was sent.
    pub certain: bool,
    /// It repeats what was read in this state of the session.
    pub seen: Option<rows::Seen>,
}

/// Whether a session, or the root of a child of a call, is one of `owner`.
fn works_for(tx: &Transaction<'_>, reg: &Registration, owner: &Principal) -> Result<bool> {
    Ok(match &reg.owner {
        Principal::Agent(parent) => {
            Joined::registration_in(tx, parent)?.is_some_and(|parent| parent.owner == *owner)
        }
        Principal::Automation { approver, .. } => *owner == Principal::Person(approver.clone()),
        Principal::Person(_) => reg.owner == *owner,
    })
}

impl Order {
    /// Whom the record of the effect names.
    pub(super) fn by(&self) -> Principal {
        Principal::Agent(self.caller.clone())
    }

    /// For a step that only completes what `caller` asked for before.
    pub(super) fn helping(caller: String, operation: &str) -> Self {
        Self {
            helps: true,
            plain: true,
            caller,
            operation: operation.into(),
            digest: String::new(),
            receipt: Value::Null,
            watch: None,
            turn: None,
            asleep: None,
            certain: false,
            seen: None,
            place: None,
            route: None,
        }
    }

    /// The caller still acts, for a person.
    fn sender(&self, tx: &Transaction<'_>, service: &Joined) -> Result<Registration> {
        calls::live(tx, &self.caller, service.recovered.is_some())?;
        let sender = Joined::registration_in(tx, &self.caller)?.context("unknown session")?;
        ensure!(sender.owner.signed_in(), "not the owner");
        Ok(sender)
    }

    /// Both sessions still belong to that person.
    fn check(&self, tx: &Transaction<'_>, service: &Joined, target: &str) -> Result<Registration> {
        let sender = self.sender(tx, service)?;
        let reg = Joined::registration_in(tx, target)?.context("unknown session")?;
        ensure!(sender.owner == reg.owner, "not the owner");
        if self.certain
            && let Some(doubt) = service.doubt(tx, target, &past::state(tx, target)?)?
        {
            bail!(doubt);
        }
        Ok(sender)
    }

    /// A wake decides on the state it was asked for, before its Resume can
    /// lift anything.
    pub(super) fn still_asleep(
        &self,
        tx: &Transaction<'_>,
        session: &str,
        restart: Option<&resume::Restart>,
    ) -> Result<()> {
        if let Some(revision) = self.asleep {
            ensure!(
                restart.is_some_and(|r| r.revision() == revision)
                    && pausing::mark(tx, session)?.is_none(),
                CHANGED
            );
        }
        Ok(())
    }

    fn receipt(&self, tx: &Transaction<'_>, now: u64) -> Result<()> {
        ensure!(
            tx.execute(
                "INSERT INTO agent_operations VALUES(?,?,?,?,?) ON CONFLICT DO NOTHING",
                (
                    &self.caller,
                    &self.operation,
                    &self.digest,
                    now,
                    self.receipt.to_string()
                ),
            )? == 1,
            "operation conflict"
        );
        Ok(())
    }

    /// The receipt of a change that the page has too, in the same write.
    pub(super) fn also(
        order: Option<&Self>,
        tx: &Transaction<'_>,
        service: &Joined,
        target: &str,
    ) -> Result<()> {
        let Some(order) = order else { return Ok(()) };
        order.check(tx, service, target)?;
        order.receipt(tx, (service.now)())
    }

    /// Whether the target takes this now. Asked again in the commit.
    fn admits(&self, tx: &Transaction<'_>, service: &Joined, target: &str) -> Result<()> {
        let sender = self.check(tx, service, target)?;
        ensure!(
            self.plain || !service.wider_mode(tx, target, &self.caller, &sender)?,
            WIDER
        );
        if let Some(turn) = &self.turn {
            ensure!(
                past::running(tx, target)?.is_some_and(|(_, now)| now == *turn),
                past::TURN_CHANGED
            );
        }
        Ok(())
    }

    pub(super) fn save(
        &self,
        tx: &Transaction<'_>,
        service: &Joined,
        target: &str,
        prompt: &str,
        now: u64,
    ) -> Result<()> {
        self.admits(tx, service, target)?;
        if self.helps {
            return Ok(());
        }
        if let Some(seen) = &self.seen {
            seen.holds(tx, target, prompt)?;
        }
        self.receipt(tx, now)?;
        if let Some(pin) = &self.route {
            pin.check(tx)?;
        }
        if let Some(create::Place::Delegate(_, Some((owner, revision)))) = &self.place {
            ensure!(skills::read(tx, owner)?.0 == *revision, "agent_conflict");
        }
        match &self.place {
            Some(create::Place::Beside | create::Place::Delegate(..)) => {
                folders::spawned(tx, &self.caller, target, None)?
            }
            Some(create::Place::In(folder)) => {
                folders::spawned(tx, &self.caller, target, Some(folder))?;
            }
            None => {}
        }
        if let Some(id) = &self.watch {
            ensure!(!full(tx)?, "too many watches");
            tx.execute(
                "INSERT INTO agent_watches(call,caller,child,prompt,created_ms) VALUES(?,?,?,?,?)",
                (id, &self.caller, target, prompt, now),
            )?;
        }
        Ok(())
    }
}

/// The state of the addition that a person made of a waiting message, and the
/// prompt of the turn it went into.
fn steered_into(
    tx: &Transaction<'_>,
    session: &str,
    prompt: &str,
) -> Result<Option<(String, String)>> {
    Ok(tx
        .query_row(
            "SELECT t.state,t.prompt FROM steer_sources x JOIN service_steers t USING(session,operation)
             WHERE x.session=? AND x.queued=?",
            (session, prompt),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

fn full(tx: &Transaction<'_>) -> Result<bool> {
    let open: usize = tx.query_row(
        "SELECT count(*) FROM agent_watches WHERE state='open'",
        [],
        |r| r.get(0),
    )?;
    Ok(open >= MAX_WATCHES)
}

/// How the text joins the target session.
#[derive(Clone)]
pub enum Way {
    Queue {
        front: bool,
    },
    /// First, and instead of the turn that runs. With a target only instead of
    /// that turn, without one also past a pause of the queue.
    Past(Option<DeliveryTarget>),
    /// Into the turn that runs, at the next checkpoint if the flag is set.
    Turn(Option<DeliveryTarget>, bool),
}

/// The Machine of the checkout of a session.
fn placed(tx: &Transaction<'_>, session: &str) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT machine FROM service_projects WHERE session=?",
            [session],
            |r| r.get(0),
        )
        .optional()?)
}

/// The rule of the old Matrix: a session on a named Machine reaches all,
/// another one only its own Machine, and one without a known Machine none.
fn reaches(all: &BTreeSet<String>, own: Option<&str>, target: Option<&str>) -> bool {
    own.is_some_and(|own| all.contains(own) || target == Some(own))
}

#[test]
fn only_a_named_machine_reaches_the_others() {
    let hawk = BTreeSet::from(["hawk".to_owned()]);
    for (all, own, target, may) in [
        (&hawk, Some("hawk"), Some("falcon"), true),
        (&hawk, Some("falcon"), Some("hawk"), false),
        (&hawk, Some("falcon"), Some("falcon"), true),
        (&hawk, Some("new"), Some("hawk"), false),
        (&hawk, Some("new"), Some("new"), true),
        (&hawk, None, Some("hawk"), false),
        (&hawk, None, None, false),
        (&BTreeSet::new(), Some("hawk"), Some("falcon"), false),
    ] {
        assert_eq!(reaches(all, own, target), may, "{own:?} {target:?}");
    }
}

pub enum Target {
    Missing,
    Trashed,
    /// A child of a call, or a run of an automation.
    Protected,
    PersonOnly,
    /// The calling session works on another Machine.
    Elsewhere,
    Open(DeliveryMode),
}

struct Watch {
    id: String,
    caller: String,
    child: String,
    prompt: String,
    created: u64,
}

enum Outcome {
    Finished(String, Reply),
    Stopped(&'static str),
    Ended,
    Withdrawn,
    Drafted,
}

fn read_hint(target: &str) -> String {
    format!(
        "Read it with matrix_read: return await matrix.sessions.history(\"{target}\",{{limit:6,chars:2000}})."
    )
}

fn notice_text(target: &str, title: &str, prompt: &str, outcome: &Outcome) -> String {
    let read = read_hint(target);
    match outcome {
        Outcome::Finished(reason, reply) => {
            let status = reply.urgent.map_or(String::new(), |s| format!(" {s}."));
            let reply = &reply.text;
            let excerpt = if reply.is_empty() {
                " ".to_owned()
            } else {
                format!(" Its last reply ends:\n\n{reply}\n\n")
            };
            format!(
                "[Matrix] Session {target}{title} finished the turn for your message {prompt}: \
                 {reason}.{status}{excerpt}{read}"
            )
        }
        Outcome::Stopped(status) => format!(
            "[Matrix] Session {target}{title} stopped before finishing your message {prompt}: \
             {status}. {read}"
        ),
        Outcome::Ended => format!(
            "[Matrix] Session {target}{title} ended the turn for your message {prompt}; its \
             result is no longer in memory. {read}"
        ),
        Outcome::Withdrawn => format!(
            "[Matrix] Your message {prompt} to session {target}{title} left its queue without \
             running (removed or moved to drafts). {read}"
        ),
        Outcome::Drafted => format!(
            "[Matrix] Your message {prompt} to session {target}{title} did not run. It is held as \
             a draft there, after a restore from the Trash or because somebody moved it there. Only a \
             person can send it: do not send it again. {read}"
        ),
    }
}

fn reminder_text(target: &str, title: &str, prompt: &str) -> String {
    format!(
        "[Matrix] Reminder: session {target}{title}, running your message {prompt}, has shown no \
         activity for 30 minutes while busy. It may be stuck; Matrix does not stop it. \
         This is not the end of its turn: your completion notice still follows. Inspect it \
         with matrix_read: matrix.sessions.history(\"{target}\",{{limit:6,chars:2000}})."
    )
}

#[derive(Clone)]
struct Reply {
    text: String,
    urgent: Option<&'static str>,
    clipped: bool,
}

impl Reply {
    fn inline(&self) -> String {
        if let (true, Some(status)) = (self.clipped, self.urgent) {
            let skip = status.len() + 1;
            return format!(
                "{status}\n…{}",
                self.text.chars().skip(1 + skip).collect::<String>()
            );
        }
        self.text.clone()
    }
}

fn tail(text: &str) -> Reply {
    let urgent = wave::urgent(text);
    let text = text.trim();
    let cut = text.char_indices().rev().nth(EXCERPT_CHARS);
    let excerpt = match cut {
        Some((index, ch)) => format!("…{}", &text[index + ch.len_utf8()..]),
        None => text.to_owned(),
    };
    Reply {
        clipped: cut.is_some(),
        text: excerpt,
        urgent,
    }
}

impl Joined {
    /// Only sessions of a person use control.apply, never a child of a call.
    pub fn controls(&self, caller: &str) -> Result<bool> {
        Ok(self.registration(caller)?.owner.signed_in())
    }

    /// The signed-in person whose session this is.
    pub fn person(&self, caller: &str) -> Result<String> {
        match self.registration(caller)?.owner {
            Principal::Person(subject) => Ok(subject),
            _ => bail!("person required"),
        }
    }

    pub fn machine_at(&self, session: &str) -> Result<Option<String>> {
        self.db.read_with(|tx| placed(tx, session))
    }

    pub fn message_target(&self, caller: &str, target: &str) -> Result<Target> {
        let owner = self.registration(caller)?.owner;
        self.db.read_with(|tx| {
            let Some(reg) = Self::registration_in(tx, target)? else {
                return Ok(Target::Missing);
            };
            if reg.owner != owner {
                return Ok(if works_for(tx, &reg, &owner)? {
                    Target::Protected
                } else {
                    Target::Missing
                });
            }
            if self.person_only(&reg.provider, Some(&reg.digest)) {
                return Ok(Target::PersonOnly);
            }
            if caller != target
                && !reaches(
                    &self.offers.reach,
                    placed(tx, caller)?.as_deref(),
                    placed(tx, target)?.as_deref(),
                )
            {
                return Ok(Target::Elsewhere);
            }
            if manage::trashed(tx, target)?.is_some() {
                return Ok(Target::Trashed);
            }
            Ok(Target::Open(delivery_policy::read(tx, target)?.mode))
        })
    }

    pub fn writes_to_sessions(&self) -> bool {
        self.offers.agent_messages
    }

    pub(crate) fn publishes_widgets(&self) -> bool {
        self.offers.agent_widgets
    }

    pub fn acts_on_sessions(&self) -> bool {
        self.offers.agent_sessions
    }

    /// Whether a long rest renews a context here. Only then its numbers exist.
    pub fn renews_contexts(&self) -> bool {
        self.offers.renewal
    }

    /// Whether this session works on a Machine whose sessions reach all.
    pub fn reaches_all(&self, caller: &str) -> Result<bool> {
        let own = self.db.read_with(|tx| placed(tx, caller))?;
        Ok(own.is_some_and(|own| self.offers.reach.contains(&own)))
    }

    /// Whether this session may act on that Machine.
    pub fn reaches(&self, caller: &str, machine: &str) -> Result<bool> {
        let own = self.db.read_with(|tx| placed(tx, caller))?;
        Ok(reaches(&self.offers.reach, own.as_deref(), Some(machine)))
    }

    /// The project and the Machine of a session.
    pub fn place_of(&self, session: &str) -> Result<(Option<String>, String)> {
        let reg = self.registration(session)?;
        let machine = self.db.read_with(|tx| placed(tx, session))?;
        Ok((
            reg.project().map(str::to_owned),
            machine.unwrap_or_default(),
        ))
    }

    pub fn is_antigravity(&self, session: &str) -> bool {
        self.registration(session)
            .is_ok_and(|reg| reg.provider == "antigravity")
    }

    pub fn watches_full(&self) -> Result<bool> {
        self.db.read_with(full)
    }

    /// The digest of the input and the receipt of an operation of this session.
    pub fn operation(&self, caller: &str, op: &str) -> Result<Option<(String, Value)>> {
        // Only control operations belong here. Other receipt domains use a slash.
        if op.contains('/') {
            return Ok(None);
        }
        let mut known = self.db.read_with(|tx| {
            let found: Option<(String, String, u64)> = tx
                .query_row(
                    "SELECT digest,receipt,created_ms FROM agent_operations WHERE caller=? AND operation=?",
                    (caller, op),
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((digest, raw, created)) = found else {
                return Ok(None);
            };
            let mut receipt: Value = serde_json::from_str(&raw)?;
            if installs::shown(&mut receipt, created, (self.now)()) {
                return Ok(Some((digest, receipt)));
            }
            if let Some(receipt) = receipt.as_object_mut() {
                receipt.remove("past");
            }
            let message = receipt["delivery"].as_str();
            if receipt["status"] == "pending" && message.is_some_and(|way| way != "interrupt") {
                // An addition to a turn is settled by the worker, later. An open
                // receipt of anything else stays pending, as in the old Matrix.
                let state: Option<String> = tx
                    .query_row(
                        "SELECT state FROM service_steers WHERE session=? AND operation=?",
                        (
                            receipt["target"].as_str().unwrap_or_default(),
                            receipt["domain_operation"].as_str().unwrap_or_default(),
                        ),
                        |r| r.get(0),
                    )
                    .optional()?;
                let status = match state.as_deref() {
                    Some("waiting" | "sending") => "pending",
                    Some("taken") => "injected",
                    Some("not_delivered") => "not_delivered",
                    _ => "unknown",
                };
                receipt["status"] = json!(status);
                if status != "pending" && status != "unknown" {
                    receipt
                        .as_object_mut()
                        .context("receipt")?
                        .remove("outcome");
                }
            }
            Ok(Some((digest, receipt)))
        })?;
        if let Some((_, receipt)) = &mut known
            && receipt["status"] == "pending"
            && receipt["delivery"] == "interrupt"
        {
            self.past_outcome(receipt)?;
        }
        Ok(known)
    }

    /// Stores the receipt of an operation that changes nothing else. The same
    /// operation cannot run later.
    pub fn keep(&self, order: &Order) -> Result<()> {
        self.db.write_with(|tx| order.receipt(tx, (self.now)()))
    }

    /// Stores the message and its receipt in one transaction. After an error
    /// the receipt alone says whether that happened.
    pub async fn send_message(
        &self,
        session: &str,
        prompt: &str,
        message: &content::Message,
        way: Way,
        mut order: Order,
    ) -> Result<()> {
        ensure!(!(self.full)(), present::NoRoom);
        let by = Principal::Agent(order.caller.clone());
        let text = &*message.text;
        if let Way::Turn(target, checkpoint) = way {
            let probe = Request::Info(Info {
                tag: InfoTag::Info,
                session: session.into(),
            });
            let service = self.select_account(&probe)?;
            let reg = service.registration(session)?;
            let running = service.steer_target(session, &reg)?.context(NO_TURN)?;
            ensure!(
                running.target.is_some() && (!checkpoint || running.checkpoint == Some(true)),
                NO_TURN
            );
            let q = Steer {
                tag: SteerTag::Steer,
                consume_source: None,
                operation: prompt.into(),
                session: session.into(),
                prompt: running.prompt,
                text: text.into(),
                checkpoint: checkpoint.then_some(true),
                target: target.or(running.target),
            };
            let request = Request::Steer(q.clone());
            ensure!(request.validate().is_ok(), INVALID);
            let _guard = service
                .entering(&by, &request)
                .map_err(|_| anyhow::anyhow!(BUSY))?;
            service.steer_with(&by, &q, Some(&order))?;
            return Ok(());
        }
        let (front, past) = match way {
            Way::Past(turn) => {
                let before = self.lane(session)?.before(session, prompt, turn.as_ref())?;
                order.receipt["past"] = serde_json::to_value(&before)?;
                order.turn = turn;
                (true, Some(before))
            }
            Way::Queue { front } => (front, None),
            Way::Turn(..) => bail!("no way"),
        };
        if !message.only_text() {
            // What is refused anyway stores no file.
            let service = self.lane(session)?;
            self.db
                .read_with(|tx| order.admits(tx, &service, session))?;
        }
        let (content, added) = self.attach(session, message)?;
        let service = match self
            .deliver(session, prompt, (text, content), front, None, &order)
            .await
        {
            Ok(service) => service,
            Err(error) => {
                let _ = self.detach(session, &order, added);
                return Err(error);
            }
        };
        if let Some(past) = past {
            service.push(&order.caller, &order.operation, &past).await;
        }
        Ok(())
    }

    /// Stores the message in the queue, and gives the service that did it.
    async fn deliver(
        &self,
        session: &str,
        prompt: &str,
        (text, content): (&str, Option<Attachments>),
        front: bool,
        draft: Option<DraftMark>,
        order: &Order,
    ) -> Result<Self> {
        let by = Principal::Agent(order.caller.clone());
        let request = Request::Prompt(Prompt {
            wrap: None,
            held: None,
            pause_mark: None,
            own_holds: None,
            content,
            tag: PromptTag::Prompt,
            operation: prompt.into(),
            session: session.into(),
            text: text.into(),
            after_stop: None,
            front: front.then_some(true),
            draft,
        });
        ensure!(request.validate().is_ok(), INVALID);
        let service = self.select_account(&request)?;
        let guard = service
            .entering(&by, &request)
            .map_err(|_| anyhow::anyhow!(BUSY))?;
        let admit =
            || service.accept_all(by.clone(), &request, None, None, None, Some(order.clone()));
        if service.recovered.is_some() {
            service.admit(session, admit).await?;
        } else {
            admit().await?;
        }
        drop(guard);
        Ok(service)
    }

    // Only open watches depend on the child's input count. Do not do
    // ledger reads (or wake every sender) for ordinary text notifications.
    pub(super) fn notify_watchers(&self, child: &str) {
        let senders = self.db.read_with(|tx| {
            let mut q = tx.prepare_cached(
                "SELECT DISTINCT caller FROM agent_watches WHERE state='open' AND child=?",
            )?;
            Ok(q.query_map([child], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        });
        match senders {
            Ok(rows) => {
                for id in rows {
                    self.changed(&id);
                }
            }
            // A failed lookup must not change the outcome of a committed action.
            Err(_) => self.changed(""),
        }
    }

    /// Finds the watched messages that came to an end, and turns without
    /// any activity. The notice lane of the calls then tells the senders.
    pub(super) fn settle_watches(&self, now: u64) -> Result<()> {
        let open = self.db.read_with(|tx| {
            let mut stmt = tx.prepare(
                "SELECT call,caller,child,prompt,created_ms FROM agent_watches WHERE state='open' ORDER BY created_ms",
            )?;
            Ok(stmt
                .query_map([], |r| {
                    Ok(Watch {
                        id: r.get(0)?,
                        caller: r.get(1)?,
                        child: r.get(2)?,
                        prompt: r.get(3)?,
                        created: r.get(4)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        let ids: BTreeSet<_> = open.iter().map(|w| &w.id).collect();
        self.runtime
            .lock()
            .unwrap()
            .goals
            .retain(|id, _| ids.contains(id));
        for watch in open {
            // What cannot be read now is read again in the next sweep.
            if self.mine(&watch.child, "notices") && self.settle_watch(&watch, now).unwrap_or(false)
            {
                self.changed(&watch.child);
                // This watch may no longer be open. A grouped notice can wait.
                self.changed(&watch.caller);
            }
        }
        Ok(())
    }

    /// The title of a session for a notice, with a space before it.
    fn title_of(&self, session: &str) -> Result<String> {
        self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT title FROM service_activity WHERE session=?",
                    [session],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                .filter(|title| !title.is_empty())
                .map(|title| format!(" ({})", title.replace(['\n', '\r'], " ")))
                .unwrap_or_default())
        })
    }

    fn settle_watch(&self, w: &Watch, now: u64) -> Result<bool> {
        let title = self.title_of(&w.child)?;
        let reminder = format!("{}-idle", w.id);
        let (notice, text) = match self.outcome_of(w)? {
            Some(outcome) => (
                "owed",
                Some(notice_text(&w.child, &title, &w.prompt, &outcome)),
            ),
            None if now.saturating_sub(w.created) >= MAX_WATCH_MS => ("dropped", None),
            None => {
                if !self.stalled(w, &reminder, now)? {
                    return Ok(false);
                }
                let text = reminder_text(&w.child, &title, &w.prompt);
                return self.db.write_with(|tx| {
                    Ok(tx.execute(
                        "INSERT OR IGNORE INTO agent_watches(call,caller,child,prompt,created_ms,state,notice_text,notice)
                         SELECT ?,caller,child,prompt,?,'ended',?,'owed' FROM agent_watches WHERE call=? AND state='open'",
                        (&reminder, now, text, &w.id),
                    )? == 1)
                });
            }
        };
        self.db.write_with(|tx| {
            tx.execute(
                "UPDATE agent_watches SET notice='dropped' WHERE call=? AND notice='owed'",
                [&reminder],
            )?;
            Ok(tx.execute(
                "UPDATE agent_watches SET state='ended',notice=?,notice_text=?,created_ms=? WHERE call=? AND state='open'",
                (notice, text, now, &w.id),
            )? == 1)
        })
    }

    fn outcome_of(&self, w: &Watch) -> Result<Option<Outcome>> {
        let s = &w.child;
        // A person may have put it into the running turn. Then that turn is
        // its own, once the worker took it. Until then nobody knows.
        // All from one state: it can also be put there just now.
        let found = self.db.read_with(|tx| {
            let id = match steered_into(tx, s, &w.prompt)? {
                Some((state, turn)) if state == "taken" => command(&turn),
                Some(_) => return Ok(None),
                None => command(&w.prompt),
            };
            let attempt: Option<String> = tx.query_row(
                "SELECT attempt FROM service_ops WHERE session=? AND id=?",
                (s, &id),
                |r| r.get(0),
            )?;
            let exists = |sql: &str, id: &str| {
                tx.query_row(sql, (s, id), |r| r.get::<_, bool>(0))
            };
            let dropped = exists(
                "SELECT EXISTS(SELECT 1 FROM service_dropped WHERE session=? AND id=?)",
                &id,
            )?;
            let drafted = exists(
                "SELECT EXISTS(SELECT 1 FROM service_drafts WHERE session=? AND id=? AND body IS NOT NULL)",
                &w.prompt,
            )?;
            let end: Option<String> = tx
                .query_row(
                    "SELECT frame FROM service_end e JOIN transcript_events t
                     ON t.session=e.session AND t.epoch=e.worker AND t.seq=e.position
                     WHERE e.session=? AND e.attempt=?",
                    (s, &attempt),
                    |r| r.get(0),
                )
                .optional()?;
            Ok(Some((id, attempt, dropped, drafted, end)))
        })?;
        let Some((id, attempt, dropped, drafted, end)) = found else {
            return Ok(None);
        };
        if dropped {
            return Ok(Some(if drafted {
                Outcome::Drafted
            } else {
                Outcome::Withdrawn
            }));
        }
        let Some(attempt) = attempt else {
            let reg = self.registration(s)?;
            let start = self.summary(s, &reg)?.start;
            // It stays queued there for a person.
            return Ok(matches!(start, Start::Refused(_)).then_some(Outcome::Stopped("crashed")));
        };
        if let Some(raw) = end {
            let raw: Value = serde_json::from_str(&raw)?;
            let event = &raw["frame"]["event"];
            let reg = self.registration(s)?;
            if reg.creation == w.prompt
                && reg.delegation.is_some_and(|d| d.goal.is_some())
                && event["stop_reason"].is_string()
            {
                if let Some(result) = self.goal_result(w, &attempt)? {
                    return Ok(Some(result));
                }
                // Still active. Check for a lost worker below.
            } else {
                return Ok(Some(match event["stop_reason"].as_str() {
                    Some(reason) => Outcome::Finished(reason.into(), self.last_words(s, &attempt)?),
                    None if event["event"] == "exit" => Outcome::Stopped("exited"),
                    None => Outcome::Ended,
                }));
            }
        }
        let status = self.prompt_status(s, &id)?;
        let ledger::Status::Recorded(at, outcome) = status else {
            return Ok(None);
        };
        if matches!(outcome, a::Outcome::NotWritten(_)) {
            return Ok(Some(Outcome::Stopped("not_sent")));
        }
        let gone = self.db.read_with(|tx| {
            if machine::view(tx, s)?.is_some_and(|v| v.crashed && v.binding.epoch == at.epoch) {
                return Ok(Some("crashed"));
            }
            Ok(tx
                .query_row(
                    "SELECT EXISTS(
                     SELECT 1 FROM service_runs WHERE session=?1 AND (epoch>?2 OR (epoch=?2 AND exited=1))
                     UNION ALL SELECT 1 FROM service_exits WHERE session=?1 AND epoch=?2)",
                    (s, at.epoch),
                    |r| r.get::<_, bool>(0),
                )?
                .then_some("interrupted"))
        })?;
        Ok(gone.map(Outcome::Stopped))
    }

    fn last_words(&self, session: &str, attempt: &str) -> Result<Reply> {
        let (mut text, mut offset) = (String::new(), 0);
        while let Some(page) = self.final_answer(session, attempt, offset, u64::MAX)? {
            text.push_str(&page.text);
            if page.next == 0 {
                break;
            }
            offset = page.next;
        }
        Ok(tail(&text))
    }

    /// Whether to remind this sender now, for the first time.
    fn stalled(&self, w: &Watch, reminder: &str, now: u64) -> Result<bool> {
        self.db.read_with(|tx| {
            let since = |sql: &str, id: &str| {
                tx.query_row(sql, [id], |r| r.get::<_, u64>(0)).optional()
            };
            let last = "SELECT changed FROM service_frames WHERE session=? ORDER BY position DESC LIMIT 1";
            let running = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM service_ops o JOIN service_begin b ON b.attempt=o.attempt
                 WHERE o.session=? AND o.id=?) AND NOT EXISTS(SELECT 1 FROM agent_watches WHERE call=?)",
                (&w.child, command(&w.prompt), reminder),
                |r| r.get::<_, bool>(0),
            )?;
            if !running || since(last, &w.child)?.is_none_or(|t| now.saturating_sub(t) < IDLE_REMINDER_AFTER_MS)
            {
                return Ok(false);
            }
            // It waits for a person, or nobody can see whether it works.
            if machine::view(tx, &w.child)?.is_none_or(|v| {
                !v.permissions.is_empty() || v.held || v.unreachable || v.turn().is_none()
            }) {
                return Ok(false);
            }
            Ok(machine::view(tx, &w.caller)?.is_some_and(|v| v.turn().is_some())
                || since(last, &w.caller)?
                    .is_some_and(|t| now.saturating_sub(t) < IDLE_PARENT_ALERT_AFTER_MS))
        })
    }
}

pub(crate) const NO_TURN: &str = "not accepted: no turn takes this text now";
pub const INVALID: &str = "invalid message";

/// Nothing was stored, and the same operation may be tried again.
pub fn again(error: &str) -> bool {
    !error.starts_with("not accepted: ") || busy(error)
}

/// Something else was at work on the session.
pub fn busy(error: &str) -> bool {
    error == BUSY || error == CHANGED
}
