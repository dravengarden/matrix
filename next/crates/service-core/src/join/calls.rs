//! Native call receipts for the gateway and authenticated review requests.
use super::*;
pub mod asks;
pub mod images;
pub mod managed;
pub mod rounds;
pub mod selection;

#[derive(Clone)]
enum Plan {
    Native(Option<Box<selection::Plan>>),
    Managed(Box<managed::Start>, String),
}

impl Plan {
    fn digest(&self, action: &str, args: &Value) -> Result<String> {
        match self {
            Self::Native(Some(plan)) => Ok(plan.digest.clone()),
            Self::Native(None) => digest((action, args)),
            Self::Managed(_, hash) => Ok(hash.clone()),
        }
    }
}
use rusqlite::{OptionalExtension, Transaction};
use sha2::{Digest, Sha256};

#[derive(Debug)]
pub struct PresetDenied;
impl std::fmt::Display for PresetDenied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("task preset outside owner settings")
    }
}
impl std::error::Error for PresetDenied {}

/// The account, the session or the prompt moved between the look and the write. Nothing was
/// accepted, so the same operation may look again. Outside this module it also
/// says that the operation has no receipt: `invoke_as` looked after the move.
#[derive(Debug)]
pub struct Moved(&'static str);
impl std::fmt::Display for Moved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Moved {}

/// The proof of a prompt that had its turn and was taken back before the
/// account let it leave.
pub(super) const TAKEN_BACK: &str = "call-taken-back";

/// Why a prompt waits behind a stop, and what ends it. The old system's words.
const INTERRUPTED: &str = "this session was interrupted; send the queued message to go on";

/// Only a policy refusal inside the admission transaction produces this
/// error. The caller rechecks the receipt before propagating it.
#[derive(Debug)]
pub struct ToolLimit(pub &'static str);

impl std::fmt::Display for ToolLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for ToolLimit {}

#[derive(Clone, Copy, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    pub open: u32,
    pub children: u32,
    pub hourly: u32,
    pub total_hourly: u32,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            open: 3,
            children: u32::MAX,
            hourly: u32::MAX,
            total_hourly: u32::MAX,
        }
    }
}

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(include_str!("calls.sql"))?;
    selection::install(tx)?;
    Ok(())
}

fn digest(input: impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(&input)?)))
}
pub(super) fn call_id(caller: &str, op: &str) -> Result<String> {
    Ok(format!("c-{}", digest((caller, op))?))
}

// Never take the authority lock inside a ledger transaction. Fence the
// admission snapshot against intervening authority and login writes.
#[derive(Clone, PartialEq)]
pub(super) struct Fence(String, Option<Vec<u8>>, Option<(u64, String)>);
impl Fence {
    /// `scope` is the name under which the account is kept.
    pub(super) fn read(tx: &Transaction<'_>, scope: &str) -> Result<Self> {
        let state = tx
            .query_row("SELECT state FROM snapshots WHERE scope=?", [scope], |r| {
                r.get(0)
            })
            .optional()?;
        let login = if tx.table_exists(None, "native_logins")? {
            tx.query_row("SELECT generation,state FROM native_logins WHERE scope IN (?1,'one:'||?1) ORDER BY generation DESC LIMIT 1",[scope],|r|Ok((r.get(0)?,r.get(1)?))).optional()?
        } else {
            None
        };
        Ok(Self(scope.into(), state, login))
    }
    fn signed_in(&self) -> Option<u64> {
        self.2.as_ref().map(|(generation, _)| *generation)
    }
    pub(super) fn holds(&self, tx: &Transaction<'_>) -> Result<bool> {
        Ok(*self == Self::read(tx, &self.0)?)
    }
}

#[derive(Clone)]
pub(super) struct Record {
    image: Option<images::Pin>,
    review: Option<route_review::Selection>,
    policy: call_presets::Policy,
    chosen: Option<managed::Chosen>,
    requested_preset: Option<String>,
    pub(super) preset: Option<call_presets::Preset>,
    defaults: Option<(String, String, String)>,
    caller: String,
    operation: String,
    input_digest: String,
    purpose: String,
    text_digest: String,
    title: Option<String>,
    limits: Limits,
    fence: Option<Fence>,
    authority: Authority,
    cancel: Option<String>,
    selected: Option<selection::Plan>,
    mode: Option<&'static str>,
    reads: Option<managed::Reads>,
}
#[derive(Clone)]
enum Authority {
    Agent {
        hosted: bool,
        fence: Fence,
    },
    /// The owner allowed this one start. It does not need the caller any more.
    PersonAnswer(Principal),
    PersonStop(Principal),
}

impl Authority {
    fn check(&self, tx: &Transaction<'_>, parent: &str) -> Result<()> {
        ensure!(self.current(tx, parent)?, Moved("caller changed"));
        Ok(())
    }

    // False means only that the account snapshot moved during admission.
    fn current(&self, tx: &Transaction<'_>, parent: &str) -> Result<bool> {
        match self {
            Self::Agent { hosted, fence } => {
                if !fence.holds(tx)? {
                    return Ok(false);
                }
                live(tx, parent, *hosted)?;
                Ok(true)
            }
            Self::PersonAnswer(person) => {
                let reg = Joined::registration_in(tx, parent)?.context("unknown parent")?;
                ensure!(person.signed_in() && reg.owner == *person, "not the owner");
                live(tx, parent, false)?;
                Ok(true)
            }
            Self::PersonStop(person) => {
                let reg = Joined::registration_in(tx, parent)?.context("unknown parent")?;
                ensure!(person.signed_in() && reg.owner == *person, "not the owner");
                Ok(true)
            }
        }
    }
}

impl Record {
    /// Only a round the Machine prepared carries a pin.
    pub(super) fn draws(&self) -> bool {
        self.image.is_some()
    }

    pub(super) fn answered(&self) -> agent_use::Answered {
        match self.chosen {
            Some(managed::Chosen::Asked) => agent_use::Answered::Preset,
            _ => agent_use::Answered::Tick,
        }
    }

    // Only a validated managed call owns this record. Long text and literal
    // digest-shaped text use the native prompt sidecar, never upload rights.
    pub(super) fn long_text(&self, request: &Request) -> Option<uploads::More> {
        self.mode?;
        let text = match request {
            Request::Create(q) => q.first.as_ref()?,
            Request::Prompt(q) if q.content.is_none() => &q.text,
            _ => return None,
        };
        (text.chars().count() > 8192 || uploads::reference(text)).then(|| uploads::More {
            text: text.clone(),
            content: None,
        })
    }

    pub(super) fn save(
        &self,
        tx: &Transaction<'_>,
        scope: &str,
        child: &str,
        now: u64,
        create: bool,
    ) -> Result<()> {
        let caller = &self.caller;
        self.authority.check(tx, caller)?;
        let l = self.limits;
        ensure!(!tx.query_row("SELECT EXISTS(SELECT 1 FROM agent_calls WHERE caller=?1 AND (operation=?2 OR cancel_operation=?2))",(caller,&self.operation), |r|r.get::<_,bool>(0))?,"operation conflict");
        if let Some(id) = &self.cancel {
            // A hold can publish a notice while the original turn still runs.
            // The child actor separately verifies the stored prompt against its current turn.
            let person = matches!(&self.authority, Authority::PersonStop(_));
            ensure!(
                tx.execute(
                    "UPDATE agent_calls SET cancel_operation=?,cancel_digest=?
                 WHERE caller=? AND call=? AND child=? AND cancel_operation IS NULL
                 AND (state IN ('open','needs_person') OR (? AND state='unclear'))",
                    (
                        &self.operation,
                        &self.input_digest,
                        caller,
                        id,
                        child,
                        person
                    )
                )? == 1,
                "call is not running"
            );
            return Ok(());
        }
        ensure!(
            self.defaults.is_some() || !session_tools::restricted(tx, caller)?,
            ToolLimit("session tools require owner defaults")
        );
        if let Some(r) = &self.review {
            r.check(tx)?;
        }
        let preset = self.policy.named.map(|p| p.id);
        match &self.chosen {
            Some(managed::Chosen::Asked) => {
                asks::spend(tx, caller, &self.operation, &self.input_digest, preset, now)?;
            }
            Some(managed::Chosen::Agent(agent)) => {
                let owner = self.defaults.as_ref().map(|(owner, ..)| owner.as_str());
                let now = profiles::find(tx, owner.unwrap_or_default(), &agent.id)?;
                ensure!(
                    now.is_some_and(|p| p.key() == *agent),
                    control::create::No("agent_conflict", None)
                );
            }
            None => {}
        }
        if let Some((owner, provider, target)) = &self.defaults {
            agent_defaults::admit(tx, owner, provider, caller, target, l.open.min(3))?;
            if create {
                ensure!(
                    self.preset
                        == self.policy.requested(
                            tx,
                            caller,
                            owner,
                            provider,
                            target,
                            self.requested_preset.as_deref()
                        )?,
                    PresetDenied
                );
            }
        }
        ensure!(
            self.fence.as_ref().context("no account")?.holds(tx)?,
            Moved("account changed")
        );
        ensure!(
            !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_calls WHERE child=?)",
                [caller],
                |r| r.get::<_, bool>(0)
            )?,
            "children cannot call"
        );
        if self.purpose == "review" && self.reads.is_none() {
            same_repository(tx, caller, child)?;
        }
        if let Some(reads) = &self.reads {
            reads.check(tx, caller, child)?;
        }
        let count = |sql: &str| tx.query_row(sql, [caller], |r| r.get::<_, u32>(0));
        ensure!(
            count("SELECT count(*) FROM agent_calls WHERE caller=? AND state='open'")?
                < l.open.min(3),
            ToolLimit("open call limit")
        );
        // "children" stays readable in old configurations, but settled
        // children never consume a lifetime allowance.
        if !create {
            let last:String=tx.query_row("SELECT state FROM agent_calls WHERE caller=? AND child=? AND account=? ORDER BY rowid DESC LIMIT 1",(caller,child,scope),|r|r.get(0))?;
            ensure!(
                matches!(last.as_str(), "finished" | "failed" | "stopped"),
                "child not settled"
            );
        }
        let after = i64::try_from(now)? - 3_600_000;
        ensure!(
            l.hourly == u32::MAX
                || tx.query_row(
                    "SELECT count(*) FROM agent_calls WHERE caller=? AND created_ms>?",
                    (caller, after),
                    |r| r.get::<_, u32>(0)
                )? < l.hourly,
            ToolLimit("hourly call limit")
        );
        ensure!(
            l.total_hourly == u32::MAX
                || tx.query_row(
                    "SELECT count(*) FROM agent_calls WHERE created_ms>?",
                    [after],
                    |r| r.get::<_, u32>(0)
                )? < l.total_hourly,
            ToolLimit("service call limit")
        );
        ensure!(!tx.query_row("SELECT EXISTS(SELECT 1 FROM agent_calls WHERE account=? AND text_digest=? AND state='open')",(scope,&self.text_digest),|r|r.get::<_,bool>(0))?,"same request still open");
        let id = call_id(caller, &self.operation)?;
        tx.execute("INSERT INTO agent_calls(call,caller,operation,input_digest,purpose,account,child,prompt,text_digest,created_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?1,?8,?9)",
            (&id,caller,&self.operation,&self.input_digest,&self.purpose,scope,child,&self.text_digest,now))?;
        // The caller's transcript shows the call where it was accepted.
        // A reader that does not know this frame shows nothing.
        tx.execute(
            "INSERT INTO service_frames SELECT ?1,coalesce(max(position),0)+1,'call:'||?2,1,?3,'presentation'
             FROM service_frames WHERE session=?1",
            (caller, &id, now),
        )?;
        if let Some(pin) = &self.image {
            images::save(tx, pin, scope, caller, child, &id, create)?;
        } else if !create {
            ensure!(
                !image_child(tx, child)?,
                "image child cannot change profiles"
            );
        }
        if create {
            tx.execute(
                "INSERT INTO agent_call_models(session,preset) VALUES(?,?)",
                (child, self.preset.map(|p| p.id)),
            )?;
            options::launch_options(tx, child)?;
        }
        if let Some(reads) = &self.reads {
            reads.save(tx, (caller, child), &id, create)?;
        }
        if let Some(mode) = self.mode {
            tx.execute("INSERT INTO service_modes(session,name,desired,revision) VALUES(?,'mode',?,1)
                ON CONFLICT(session,name) DO UPDATE SET desired=excluded.desired, revision=revision+1
                WHERE desired<>excluded.desired",(child,json!(mode).to_string()))?;
        }
        if let Some(plan) = &self.selected {
            plan.save(tx, caller, child, &id)?;
        }
        if let Some(title) = &self.title {
            tx.execute(
                "UPDATE service_activity SET title=? WHERE session=?",
                (title, child),
            )?;
        }
        Ok(())
    }
}

/// The event at the position where a session started this call. The page reads
/// its state from the list of calls.
pub(super) fn anchor(tx: &Transaction<'_>, caller: &str, id: &str) -> Result<String> {
    let found: Option<(String, String)> = tx
        .query_row(
            "SELECT operation,purpose FROM agent_calls WHERE call=? AND caller=?",
            (id, caller),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let event = match found {
        Some((operation, purpose)) => {
            let action = if purpose == "review" {
                "review.start"
            } else {
                "calls.start"
            };
            json!({"event":"update","update":{"sessionUpdate":"cowboy_call_anchor","callId":id,
                "requestId":id,"origin":{"kind":"mcp","action":action,"operation":operation}}})
        }
        None => json!({"event":"presentation"}),
    };
    Ok(
        json!({"type":"runtime","frame":{"type":"worker_event","session_id":caller,"event":event}})
            .to_string(),
    )
}

struct Row {
    position: u64,
    id: String,
    digest: String,
    child: String,
    prompt: String,
    purpose: String,
    state: String,
    account: String,
}
impl Row {
    fn read(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            position: r.get(0)?,
            id: r.get(2)?,
            digest: r.get(3)?,
            child: r.get(4)?,
            prompt: r.get(5)?,
            purpose: r.get(6)?,
            state: r.get(7)?,
            account: r.get(8)?,
        })
    }
    fn view(&self, service: &Joined) -> Result<Value> {
        let mut approval = false;
        let mut waits = None;
        if self.state == "open" {
            let reg = service.registration(&self.child)?;
            let target = service.reader(&reg);
            waits = self.start_reason(service)?;
            if let Some(id) = self.attempt(service)?
                && let Some(turn) = service.db.read(&key(&self.child), None)?
            {
                let state: Value = serde_json::from_str(&turn.proposal.state)?;
                for q in state["decisions"].as_array().into_iter().flatten() {
                    if target.open_question(&self.child, &id, q)? {
                        approval = true;
                        break;
                    }
                }
            }
        }
        if waits.is_none()
            && matches!(self.state.as_str(), "open" | "needs_person")
            && service.interrupted(&self.child, &self.prompt)?
        {
            waits = Some(INTERRUPTED.into());
        }
        let mut value = json!({"call":self.id,"child":self.child,"purpose":self.purpose,"state":self.state,"approval_waiting":approval});
        if let Some(reason) = waits {
            value["reason"] = json!(reason);
        }
        if self.state == "failed"
            && let Some(cause) = service.db.read_with(|tx| unstarted(tx, &self.id))?
        {
            value["error"] = json!(cause.code);
        }
        serde_json::from_value::<Call>(value.clone())?;
        Ok(value)
    }

    /// Why the prompt of the child was not sent yet: nothing runs. The
    /// caller can then stop this call and choose another provider.
    fn start_reason(&self, service: &Joined) -> Result<Option<String>> {
        let reg = service.registration(&self.child)?;
        let target = service.reader(&reg);
        Ok(
            match target.summary(&self.child, &reg).map(|row| row.start) {
                Ok(Start::Pending(start)) => Some(start.reason),
                Ok(Start::Held(start)) => Some(start.reason),
                Ok(Start::Starting(start))
                    if target.offline() && service.db.attempt(&start.attempt_id)?.is_none() =>
                {
                    Some("Machine disconnected".into())
                }
                Ok(Start::Ready(_))
                    if matches!(
                        Point::of(service, &self.child, &self.prompt)?,
                        Point::Bound(_)
                    ) =>
                {
                    Some(if target.offline() {
                        "Machine disconnected".into()
                    } else {
                        "Waiting to send its prompt.".into()
                    })
                }
                _ => None,
            },
        )
    }

    fn times(&self, s: &Joined) -> Result<(u64, Option<u64>)> {
        s.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT created_ms,ended_ms FROM agent_calls WHERE call=?",
                [&self.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
    }
    fn attempt(&self, s: &Joined) -> Result<Option<String>> {
        s.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT attempt FROM service_ops WHERE session=? AND id=?",
                (&self.child, command(&self.prompt)),
                |r| r.get(0),
            )?)
        })
    }
}
const SELECT: &str = "SELECT rowid,caller,call,input_digest,child,prompt,purpose,state,account FROM agent_calls WHERE caller=? ";
fn lookup(s: &Joined, parent: &str, id: &str) -> Result<Option<Row>> {
    s.db.read_with(|tx| {
        Ok(tx
            .kept_row(&format!("{SELECT}AND call=?"), (parent, id), Row::read)
            .optional()?)
    })
}
// Purpose is immutable. A continuation names the call, never its purpose.
pub fn purpose(root: &Joined, caller: &Caller, id: &str) -> Result<CallPurpose> {
    let Caller::AgentSession { session } = caller else {
        bail!("session required")
    };
    match lookup(root, session, id)?
        .context("unknown call")?
        .purpose
        .as_str()
    {
        "review" => Ok(CallPurpose::Review),
        "task" => Ok(CallPurpose::Task),
        _ => bail!("unknown purpose"),
    }
}

fn list(s: &Joined, parent: &str, after: u64) -> Result<Value> {
    let mut rows = s.db.read_with(|tx| {
        let mut q = tx.prepare(&format!("{SELECT}AND rowid>? ORDER BY rowid LIMIT 33"))?;
        Ok(q.query_map((parent, after), Row::read)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    })?;
    let next = if rows.len() > 32 {
        rows.truncate(32);
        rows[31].position
    } else {
        0
    };
    Ok(json!({"calls":rows.iter().map(|r|r.view(s)).collect::<Result<Vec<_>>>()?,"next":next}))
}
fn receipt(s: &Joined, parent: &str, op: &str) -> Result<Option<Row>> {
    s.db.read_with(|tx| {
        Ok(tx
            .query_row(
                "SELECT rowid,caller,call,
            CASE WHEN cancel_operation=?2 THEN cancel_digest ELSE input_digest END,
            child,prompt,purpose,state,account FROM agent_calls
            WHERE caller=?1 AND (operation=?2 OR cancel_operation=?2)",
                (parent, op),
                Row::read,
            )
            .optional()?)
    })
}
pub(super) fn describe(tx: &Transaction<'_>, row: &mut Summary) -> Result<()> {
    let count: u64 = tx.kept_row(
        "SELECT count(*) FROM agent_calls WHERE caller=? AND state='open'",
        [&row.session],
        |r| r.get(0),
    )?;
    if count > 0 {
        row.calls_open = Some(count);
    }
    if let Some((parent,id,purpose,state,notice))=tx.kept_row("SELECT caller,call,purpose,state,notice FROM agent_calls WHERE child=? ORDER BY rowid DESC LIMIT 1",[&row.session],|r|Ok((r.get(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?))).optional()?{
        let selection=selection::read(tx,&id)?;
        row.parent=Some(parent);
        let mut call:CallView=serde_json::from_value(json!({"id":id,"purpose":purpose,"state":state,"notice":notice}))?;
        call.selection=selection;
        if call.purpose == CallPurpose::Review {
            call.preset = tx.kept_row("SELECT preset FROM agent_call_models WHERE session=?", [&row.session], |r| r.get::<_,Option<String>>(0)).optional()?.flatten();
        }
        if call.state == CallState::Failed {
            call.error = unstarted(tx, &call.id)?.map(|cause| cause.code.into());
        }
        row.call=Some(call);
    }
    Ok(())
}

fn route<'a>(root: &'a Joined, reg: &Registration) -> Result<&'a Joined> {
    if !root.directory_root && root.members.is_empty() {
        return Ok(root);
    }
    root.member(reg).context("unavailable account")
}

pub(super) fn live(tx: &Transaction<'_>, parent: &str, hosted: bool) -> Result<()> {
    if hosted {
        let v = machine::view(tx, parent)?.context("worker unavailable")?;
        ensure!(
            v.binding.worker.is_some()
                && !v.exited
                && !v.held
                && !v.crashed
                && !v.worker_fault
                && !v.unreachable
                && !v.uncertain_effect,
            "worker unavailable"
        );
        ensure!(
            !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM service_ends WHERE session=? AND epoch=?)",
                (parent, v.binding.epoch),
                |r| r.get::<_, bool>(0)
            )?,
            "ending worker"
        );
    }
    ensure!(!manage::resting(tx,parent)? && !tx.query_row("SELECT EXISTS(SELECT 1 FROM deliveries WHERE recipient=? AND parked AND consumed IS NULL)",[key(parent)],|r|r.get::<_,bool>(0))?,"session held");
    Ok(())
}

fn allowed(s: &Joined, session: &str) -> Result<()> {
    ensure!(
        !s.dedicated_relay() && matches!((s.gate)(session), StartGate::Open),
        "account unavailable"
    );
    Ok(())
}

pub async fn invoke(
    root: &Joined,
    caller: Caller,
    action: &str,
    args: Value,
    operation: Option<String>,
    limits: Limits,
) -> Result<Value> {
    invoke_with(root, caller, action, args, operation, limits, None).await
}

async fn invoke_with(
    root: &Joined,
    caller: Caller,
    action: &str,
    args: Value,
    operation: Option<String>,
    limits: Limits,
    selected: Option<selection::Plan>,
) -> Result<Value> {
    let Caller::AgentSession { session: parent } = caller else {
        bail!("session required")
    };
    invoke_as(
        root,
        (Principal::Agent(parent.clone()), parent),
        action,
        args,
        operation,
        limits,
        Plan::Native(selected.map(Box::new)),
    )
    .await
}

/// The person's right to stop this call survives sleep or exit of its parent.
/// Keep the same receipt and exact child prompt as an agent cancellation.
pub(crate) async fn person_stop(
    root: &Joined,
    who: Caller,
    q: PersonStop,
    limits: Limits,
) -> Result<Value> {
    let Caller::Person { subject } = who else {
        bail!("person required")
    };
    invoke_as(
        root,
        (Principal::Person(subject), q.session),
        "calls.cancel",
        json!({"call": q.call}),
        Some(q.operation),
        limits,
        Plan::Native(None),
    )
    .await
}

/// Why a call failed before its start, with the codes of the old system. The
/// stop that took its prompt back bears the name, so nothing else is stored.
/// No agent can use these names: `calls.cancel` refuses them as an operation.
#[derive(Debug)]
pub struct Unstarted {
    stop: &'static str,
    pub code: &'static str,
    pub text: &'static str,
}
pub(super) const LATE: Unstarted = Unstarted {
    stop: "launch-timeout:",
    code: "launch_timeout",
    text: "it could not start within 10 minutes",
};
pub(super) const OFFLINE: Unstarted = Unstarted {
    stop: "machine-unavailable:",
    code: "machine_unavailable",
    text: "its Machine is not connected",
};
pub(super) const SIGNED_OUT: Unstarted = Unstarted {
    stop: "authentication-required:",
    code: "authentication_required",
    text: "its account is signed out",
};
pub(super) const NO_COPY: Unstarted = Unstarted {
    stop: "preparation-failed:",
    code: "preparation_failed",
    text: "the worktree of its caller could not be copied",
};
pub(super) const INPUT_CHANGED: Unstarted = Unstarted {
    stop: "input-changed:",
    code: "input_changed",
    text: "the files of its caller changed while they were copied",
};
pub(super) const UNSUPPORTED_INPUT: Unstarted = Unstarted {
    stop: "unsupported-input:",
    code: "unsupported_input",
    text: "the worktree of its caller has something that cannot be copied",
};
pub(super) const CONTEXT_UNREADABLE: Unstarted = Unstarted {
    stop: "context-unreadable:",
    code: "context_unreadable",
    text: "a file it names does not exist or cannot be read",
};
pub(super) const NO_SNAPSHOT: Unstarted = Unstarted {
    stop: "snapshot-unavailable:",
    code: "snapshot_unavailable",
    text: "the worktree of its caller could not be copied",
};
pub(super) const NO_HISTORY: Unstarted = Unstarted {
    stop: "history-unavailable:",
    code: "history_unavailable",
    text: "the history of a session it names cannot be read",
};
/// Its result is that of an earlier call, so this is no failure of its own.
pub(super) const REUSED: Unstarted = Unstarted {
    stop: "reused-result:",
    code: "review_source_not_reusable",
    text: "the earlier review of the same input has no complete result",
};
fn cause(operation: &str) -> Option<&'static Unstarted> {
    [
        &LATE,
        &OFFLINE,
        &SIGNED_OUT,
        &NO_COPY,
        &INPUT_CHANGED,
        &UNSUPPORTED_INPUT,
        &CONTEXT_UNREADABLE,
        &NO_SNAPSHOT,
        &NO_HISTORY,
        &REUSED,
    ]
    .into_iter()
    .find(|cause| operation.starts_with(cause.stop))
}
/// Also of a call that is not settled yet.
pub(super) fn unstarted(tx: &Transaction<'_>, id: &str) -> Result<Option<&'static Unstarted>> {
    let stop: Option<String> = tx
        .query_row(
            "SELECT cancel_operation FROM agent_calls WHERE call=?",
            [id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    Ok(stop.as_deref().and_then(cause))
}

/// What the Machine said when it could not copy the tree of the caller.
pub(super) fn copy_reason(tx: &Transaction<'_>, id: &str) -> Result<Option<String>> {
    let said: Option<String> = tx
        .query_row(
            "SELECT failure FROM agent_calls JOIN service_projects ON session=child WHERE call=?",
            [id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    Ok(said
        .as_deref()
        .and_then(|said| said.strip_prefix(project::FAILED))
        .map(without_places))
}

/// Names inside the tree are the caller's own. Absolute paths can name the
/// project, another session or the Machine, so they are left out.
fn without_places(text: &str) -> String {
    let mut words = vec![];
    let mut quote = None;
    for word in text.split_whitespace() {
        if let Some(q) = quote {
            if word.contains(q) {
                quote = None;
            }
            continue;
        }
        let Some((before, after)) = word.split_once('/').filter(|(before, _)| {
            !before.ends_with(|c: char| c.is_alphanumeric() || "._-".contains(c))
        }) else {
            words.push(word);
            continue;
        };
        words.push("[path hidden]");
        quote = before
            .chars()
            .last()
            .filter(|q| matches!(q, '\'' | '"' | '`') && !after.contains(*q));
    }
    words.join(" ")
}

/// A result that will never come, with the code of its cause.
#[derive(Debug)]
pub struct Failed(pub &'static Unstarted);
impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.code)
    }
}
impl std::error::Error for Failed {}

impl Joined {
    /// Takes the waiting prompt of a call back, as its owner would. Only the
    /// account of the child does this, and only before the prompt leaves.
    pub(super) async fn expire_call(&self, id: &str, cause: &Unstarted) -> Result<()> {
        let (caller, child, prompt, purpose): (String, String, String, String) =
            self.db.read_with(|tx| {
                Ok(tx.query_row(
                    "SELECT caller,child,prompt,purpose FROM agent_calls WHERE call=?",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )?)
            })?;
        let by = self.registration(&caller)?.owner;
        let operation = format!("{}{id}", cause.stop);
        let point = Point::of(self, &child, &prompt)?;
        ensure!(point.unsent(), "already sent");
        let request = point.request(call_id(&caller, &operation)?, &child, &prompt)?;
        let record = Record {
            image: None,
            review: None,
            policy: call_presets::Policy {
                review: None,
                named: None,
                tiers: false,
                options: false,
            },
            chosen: None,
            requested_preset: None,
            preset: None,
            defaults: None,
            caller,
            input_digest: digest(&operation)?,
            operation,
            purpose,
            text_digest: digest("")?,
            title: None,
            limits: Limits::default(),
            fence: None,
            authority: Authority::PersonStop(by.clone()),
            cancel: Some(id.into()),
            selected: None,
            mode: None,
            reads: None,
        };
        self.stop_call(by.clone(), &by, &request, record, point)
            .await
    }

    /// One stop is enough wherever the prompt of the call is. Nothing leaves
    /// after an accepted one: the ledger decides each step in one transaction.
    async fn stop_call(
        &self,
        by: Principal,
        owner: &Principal,
        request: &Request,
        record: Record,
        point: Point,
    ) -> Result<()> {
        let (Request::Withdraw(Withdraw {
            session, prompt, ..
        })
        | Request::Stop(Stop {
            session, prompt, ..
        })) = request
        else {
            bail!("not a stop")
        };
        // Only a person may edit a queue. The record still holds the authority
        // of the caller and names this one prompt.
        let by = if point == Point::Queued {
            owner.clone()
        } else {
            by
        };
        let _guard = self
            .entering(&by, request)
            .map_err(|_| anyhow::anyhow!("operation in progress"))?;
        let result = match &point {
            Point::Bound(attempt) => self.take_back(session, prompt, attempt, &record),
            Point::Leaving => Err(anyhow::anyhow!("the prompt is leaving")),
            Point::Queued | Point::Sent => self
                .accept_with(by, request, Some(record.clone()), None, None)
                .await
                .map(drop),
        };
        let Err(error) = result else { return Ok(()) };
        if Point::of(self, session, prompt)? != point || point == Point::Leaving {
            return Err(Moved("the prompt moved").into());
        }
        // The worker has the prompt but did not begin its turn, or its session
        // is not ready for a stop. The call keeps the wish, `stop_wished` acts.
        if point != Point::Sent || error.is::<Moved>() || self.unreachable_epoch(session)?.is_some()
        {
            return Err(error);
        }
        self.db
            .write_with(|tx| record.save(tx, &self.scope, session, (self.now)(), false))?;
        self.wake_dispatch();
        Ok(())
    }

    /// Takes the claim that the writer needs before its first byte, in one
    /// transaction with the stop. Whoever has it first decides.
    fn take_back(&self, child: &str, prompt: &str, attempt: &str, record: &Record) -> Result<()> {
        let cursor = &self.latest(child)?.1["cursor"];
        ensure!(
            cursor["current"] == prompt && cursor["attempt_id"] == attempt,
            Moved("the prompt moved")
        );
        let reference = a::AttemptRef {
            session: child.into(),
            epoch: cursor["epoch"].as_u64().context("missing epoch")?,
            attempt_id: attempt.into(),
        };
        self.db
            .claim_with(&self.scope, &key(child), None, &reference, |tx, _| {
                record.save(tx, &self.scope, child, (self.now)(), false)?;
                tx.execute(
                    "INSERT INTO service_retired VALUES(?,?,?,?,1)",
                    (attempt, child, command(prompt), TAKEN_BACK),
                )?;
                Ok(())
            })?;
        // The stop counts already. The next sweep finishes what fails here.
        let _ = self.finish_one(child, attempt, TAKEN_BACK.into());
        self.changed(child);
        self.wake_dispatch();
        Ok(())
    }

    /// Stops the turns whose stop was accepted before they could take it. At
    /// most 32 in one look. A refusal leaves the wish for the next one.
    pub(super) async fn stop_wished(&self) -> Result<()> {
        let wishes = self.db.read_with(|tx| {
            let mut stmt = tx.prepare(
                "SELECT c.caller,c.child,c.prompt,c.cancel_operation FROM agent_calls c
                 JOIN service_ops o ON o.session=c.child AND o.id='command:'||c.prompt
                 JOIN service_begin b ON b.attempt=o.attempt
                 WHERE c.account=? AND c.cancel_operation IS NOT NULL
                 AND c.state IN ('open','unclear','needs_person')
                 AND NOT EXISTS(SELECT 1 FROM service_end e WHERE e.attempt=o.attempt) LIMIT 32",
            )?;
            Ok(stmt
                .query_map([&self.scope], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<rusqlite::Result<Vec<(String, String, String, String)>>>()?)
        })?;
        for (caller, child, prompt, op) in wishes {
            if !self.mine(&child, "stop") {
                continue;
            }
            let id = call_id(&caller, &op)?;
            if self.db.item(&key(&child), &command(&id))?.is_some() {
                continue;
            }
            let request = Point::Sent.request(id, &child, &prompt)?;
            let by = Principal::Agent(caller);
            let Ok(_guard) = self.entering(&by, &request) else {
                continue;
            };
            let _ = self
                .accept_with(by.clone(), &request, None, None, None)
                .await;
        }
        Ok(())
    }
}

/// Whether this agent sent the prompt with a call of its own. Only then may it
/// end that turn without a hold on the queue. By the key of caller and child.
pub(super) fn asked(
    tx: &Transaction<'_>,
    by: &Principal,
    child: &str,
    prompt: &str,
) -> Result<bool> {
    let Principal::Agent(caller) = by else {
        return Ok(false);
    };
    Ok(tx
        .prepare_cached("SELECT 1 FROM agent_calls WHERE caller=? AND child=? AND prompt=?")?
        .exists((caller, child, prompt))?)
}

/// Whether this agent alone ended the last turn of the child: the stop of its
/// own call is the only command after the prompt. A Stop that a person sent for
/// the same turn stays, whichever came first. The call is `stopped` only once
/// its turn has a known end.
pub(super) fn stopped_by(tx: &Transaction<'_>, by: &Principal, child: &str) -> Result<bool> {
    let Principal::Agent(caller) = by else {
        return Ok(false);
    };
    let last = tx
        .query_row(
            "SELECT caller,state,cancel_operation,prompt FROM agent_calls WHERE child=? ORDER BY rowid DESC LIMIT 1",
            [child],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((parent, state, Some(stop), prompt)) = last else {
        return Ok(false);
    };
    if parent != *caller || state != "stopped" {
        return Ok(false);
    }
    let after = tx
        .prepare(
            "SELECT id,principal FROM service_ops WHERE session=?1 AND id GLOB 'command:*'
             AND rowid>(SELECT rowid FROM service_ops WHERE session=?1 AND id=?2)
             ORDER BY rowid LIMIT 2",
        )?
        .query_map((child, command(&prompt)), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let [(id, principal)] = after.as_slice() else {
        return Ok(false);
    };
    Ok(*id == command(&call_id(caller, &stop)?)
        && apart::read_principal(principal).is_ok_and(|p| p == *by))
}

/// How far the prompt of a call is.
#[derive(PartialEq)]
enum Point {
    /// In the queue of its child, also while the worker starts.
    Queued,
    /// It has its turn, and no writer has claimed it: the account or the
    /// worker does not let it leave.
    Bound(String),
    /// Claimed. Its bytes may be on their way just now.
    Leaving,
    /// The write is over, or nobody knows how it ended.
    Sent,
}
impl Point {
    fn of(s: &Joined, child: &str, prompt: &str) -> Result<Self> {
        let attempt: Option<String> = s.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT attempt FROM service_ops WHERE session=? AND id=?",
                (child, command(prompt)),
                |r| r.get(0),
            )?)
        })?;
        let Some(attempt) = attempt else {
            return Ok(Self::Queued);
        };
        Ok(match s.db.attempt(&attempt)? {
            None => Self::Bound(attempt),
            Some((_, _, None)) => Self::Leaving,
            Some(_) => Self::Sent,
        })
    }
    fn unsent(&self) -> bool {
        matches!(self, Self::Queued | Self::Bound(_))
    }
    fn request(&self, operation: String, child: &str, prompt: &str) -> Result<Request> {
        let mut request = json!({"operation":operation,"session":child,"prompt":prompt});
        if *self == Self::Queued {
            request["tag"] = json!("withdraw");
        } else {
            // As in the old system a stop ends this one turn. The queue of the
            // child is not held: what the caller sends after it is a new prompt.
            request["tag"] = json!("stop");
            request["turn_only"] = json!(true);
        }
        Ok(serde_json::from_value(request)?)
    }
}

async fn invoke_as(
    root: &Joined,
    who: (Principal, String),
    action: &str,
    args: Value,
    operation: Option<String>,
    limits: Limits,
    plan: Plan,
) -> Result<Value> {
    // The prompt moves from the queue to its turn under a stop, and the end of a
    // worker keeps its session busy for a moment. Each refusal changed nothing,
    // so the same stop looks again. Its receipt is read first each time. A start
    // never looks again by itself: its caller may have been stopped meanwhile.
    let repeats = action == "calls.cancel";
    let mut pauses = [20, 40, 80, 160, 320, 320, 320, 320, 320]
        .into_iter()
        .filter(|_| repeats);
    let result = loop {
        let result = invoke_once(
            root,
            who.clone(),
            action,
            args.clone(),
            operation.clone(),
            limits,
            plan.clone(),
        )
        .await;
        if !matches!(&result, Err(e) if e.is::<Moved>() || control::busy(&e.to_string())) {
            break result;
        }
        let Some(pause) = pauses.next() else {
            break result;
        };
        clock::sleep(std::time::Duration::from_millis(pause)).await;
    };
    // The account can also move before the receipt of an operation that was
    // accepted earlier was looked for. Only without one nothing happened.
    if let (Err(error), Some(op)) = (&result, &operation)
        && (error.is::<Moved>() || control::busy(&error.to_string()))
    {
        if let Some(row) = receipt(root, &who.1, op)? {
            ensure!(
                row.digest == plan.digest(action, &args)?,
                "operation conflict"
            );
            return row.view(root);
        }
        if !error.is::<Moved>() {
            return Err(Moved("session busy").into());
        }
    }
    result
}

async fn invoke_once(
    root: &Joined,
    (by, parent): (Principal, String),
    action: &str,
    args: Value,
    operation: Option<String>,
    limits: Limits,
    plan: Plan,
) -> Result<Value> {
    ensure!(
        parent.starts_with("n-") && crate::id("session", &parent).is_ok(),
        "session unavailable"
    );
    // Both inspect and wait poll calls.get. A sibling can advance the same
    // account between transactions. Reauthorize the read from scratch, bounded
    // even under continuous changes. `invoke_as` repeats operations.
    let mut retries = if action == "calls.get" { 2 } else { 0 };
    let (reg, authority) = loop {
        ensure!(!root.db.needs_review(), "session unavailable");
        let reg = root.registration(&parent)?;
        ensure!(reg.owner.signed_in(), "children cannot call");
        // Only the live agent speaks through the source account. A person
        // stops the recorded child even if the parent has no live placement.
        let authority = match &by {
            Principal::Agent(session)
                if session == &parent
                    && matches!(&plan, Plan::Managed(q, _) if q.chosen == Some(managed::Chosen::Asked)) =>
            {
                Authority::PersonAnswer(reg.owner.clone())
            }
            Principal::Agent(session) if session == &parent => {
                let source = route(root, &reg)?;
                source.check_provider(&reg)?;
                let fence = root
                    .db
                    .read_with(|tx| Fence::read(tx, &source.account_scope()))?;
                allowed(source, &parent)?;
                Authority::Agent {
                    hosted: source.recovered.is_some(),
                    fence,
                }
            }
            Principal::Person(_) if action == "calls.cancel" => Authority::PersonStop(by.clone()),
            _ => bail!("invalid call authority"),
        };
        if root.db.read_with(|tx| authority.current(tx, &parent))? {
            break (reg, authority);
        }
        ensure!(retries > 0, Moved("caller changed"));
        retries -= 1;
    };
    let get = |id: &str| lookup(root, &parent, id)?.context("unknown call");
    match action {
        "managed.list" => {
            return managed::page(
                root,
                &parent,
                args["before"].as_str(),
                args["limit"]
                    .as_u64()
                    .filter(|n| (1..=100).contains(n))
                    .context("invalid limit")? as usize,
            );
        }
        "managed.result" => {
            return managed::answer(
                root,
                &get(args["call_id"].as_str().context("missing call")?)?,
                args["offset"].as_u64().context("missing offset")?,
            );
        }
        "calls.list" => {
            return list(
                root,
                &parent,
                serde_json::from_value::<CallList>(args)?.after.unwrap_or(0),
            );
        }
        "receipts.get" => {
            let query: CallReceipt = serde_json::from_value(args)?;
            return receipt(root, &parent, &query.operation)?
                .map_or(Ok(Value::Null), |r| r.view(root));
        }
        "calls.get" => return get(&serde_json::from_value::<CallGet>(args)?.call)?.view(root),
        "calls.result" => {
            let query: CallResult = serde_json::from_value(args)?;
            let row = get(&query.call)?;
            if row.state == "failed"
                && let Some(cause) = root.db.read_with(|tx| unstarted(tx, &row.id))?
            {
                bail!(Failed(cause));
            }
            let id = row.attempt(root)?.context("result not available")?;
            return Ok(json!(
                result(root, &row, &id, &query)?.context("result not available")?
            ));
        }
        _ => {}
    }
    let op = operation.context("operation required")?;
    ensure!(
        crate::id("operation", &op).is_ok() && cause(&op).is_none(),
        "invalid operation"
    );
    let id = call_id(&parent, &op)?;
    let input_digest = plan.digest(action, &args)?;
    let (selected, managed) = match plan {
        Plan::Native(plan) => (plan.map(|plan| *plan), None),
        Plan::Managed(q, _) => (None, Some(q)),
    };
    if let Some(row) = receipt(root, &parent, &op)? {
        ensure!(row.digest == input_digest, "operation conflict");
        return row.view(root);
    }
    let named = managed.as_ref().map_or(Ok(None), |start| start.named())?;
    let mut requested_preset = None;
    let mut review = None;
    let fresh = action == "calls.start";
    let mut reads = managed
        .as_ref()
        .map(|start| managed::Reads::of(root, &parent, start))
        .transpose()?;
    let mut stopped = None;
    let (request, account, title, purpose, text, cancel) = match action {
        "calls.cancel" => {
            let row = get(&serde_json::from_value::<CallCancel>(args)?.call)?;
            let point = Point::of(root, &row.child, &row.prompt)?;
            let req = point.request(id.clone(), &row.child, &row.prompt)?;
            stopped = Some(point);
            (
                req,
                Some(row.account),
                None,
                row.purpose,
                String::new(),
                Some(row.id),
            )
        }
        "calls.start" => {
            let mut q: CallStart = match managed.as_ref().zip(reads.as_ref()) {
                Some((input, reads)) => input.request(root, &parent, &reg.provider, reads)?,
                None => serde_json::from_value(args)?,
            };
            if named.is_some() {
                // The owner chose it, so no tier and no setting decides.
                requested_preset = q.preset.take();
                (q.risk, q.reason) = (None, None);
            } else if q.purpose == CallPurpose::Task && q.preset.is_some() {
                ensure!(
                    root.settings_agents
                        && root.session_tiers
                        && !root.person_only_account(&q.provider),
                    PresetDenied
                );
                requested_preset = q.preset.take();
            }
            if named.is_none() {
                review = route_review::select(root, &reg, &mut q)?;
            }
            if review.is_some() {
                requested_preset = q.preset.take();
            }
            let (purpose, mut text) = if managed.is_some() && q.purpose == CallPurpose::Review {
                ("review", q.text.clone())
            } else {
                instruction(&q, reg.project())?
            };
            if let Some(plan) = &selected {
                text = plan.prompt(&q.text)?;
            }
            let child = format!("n-{id}");
            let project = q.project.or_else(|| reg.project().map(str::to_owned));
            ensure!(
                !root.directory_root || project.is_some(),
                "project required"
            );
            // An automatic review cannot name an account. For the caller's own
            // project only, resolve its provider locally, including offline and
            // held accounts in the count. Never choose between two local logins.
            if q.account.is_none()
                && let Some(name) = project.as_deref()
                && reg.project() == Some(name)
                && root.member(&reg).is_some_and(|s| s.has_project(name))
            {
                let all = root
                    .members
                    .values()
                    .filter(|(p, s)| p == &q.provider && s.has_project(name))
                    .map(|(_, s)| s);
                let mut local = Joined::nearest(all.collect()).into_iter();
                if let Some(service) = local.next() {
                    ensure!(local.next().is_none(), "ambiguous account");
                    q.account = Some(service.scope.clone());
                }
            }
            reads = reads.map(|reads| reads.settle(&q.provider)).transpose()?;
            if let Some(reads) = &reads {
                let one = root.members.is_empty() && !root.directory_root;
                reads.local(one || q.account.is_some())?;
            }
            let req = Request::Create(Create {
                title: None,
                sources: None,
                agent: None,
                tag: CreateTag::Create,
                operation: id.clone(),
                session: child,
                project,
                provider: q.provider,
                model: None,
                effort: None,
                mode: None,
                first: Some(text.clone()),
            });
            (
                req,
                q.account,
                Some(q.title),
                purpose.to_owned(),
                text,
                None,
            )
        }
        "calls.continue" => {
            let mut q: CallContinue = match managed.as_ref().zip(reads.as_ref()) {
                Some((input, reads)) => Row::continuation(root, &parent, input, reads)?,
                None => serde_json::from_value(args)?,
            };
            let row = get(&q.call)?;
            ensure!(
                row.digest.contains(':') == managed.is_some(),
                "different call contract"
            );
            if managed.is_none() && row.purpose == "review" {
                ensure!(
                    root.db
                        .read_with(|tx| Ok(selection::read(tx, &row.id)?.is_none()))?,
                    "selection needs a fresh task"
                );
                let original = root.registration(&row.child)?;
                let input = root.message(&row.child, &command(&original.creation))?;
                let first = input["first"]["text"].as_str().context("missing review")?;
                let (header, _) = first
                    .split_once("\nNotes:\n")
                    .context("missing review range")?;
                ensure!(!q.text.trim().is_empty(), "empty review notes");
                q.text = format!("{header}\nNotes:\n{}", q.text);
            }
            let req = Request::Prompt(Prompt {
                wrap: None,
                held: None,
                pause_mark: None,
                own_holds: None,
                content: None,
                tag: PromptTag::Prompt,
                operation: id.clone(),
                session: row.child,
                text: q.text.clone(),
                after_stop: None,
                front: None,
                draft: None,
            });
            (req, Some(row.account), None, row.purpose, q.text, None)
        }
        _ => bail!("unsupported call action"),
    };
    ensure!(request.validate().is_ok(), "invalid call");
    let child = request.key().context("missing child")?.1;
    let policy = call_presets::Policy {
        review: review.as_ref().map(|r| r.fallback),
        named,
        tiers: root.session_tiers,
        options: root.session_options,
    };
    let preset = if let Request::Create(c) = &request {
        let Principal::Person(owner) = &reg.owner else {
            bail!("person required")
        };
        root.db.read_with(|tx| {
            policy.requested(
                tx,
                &parent,
                owner,
                &reg.provider,
                &c.provider,
                requested_preset.as_deref(),
            )
        })?
    } else {
        None
    };
    let target = account
        .as_ref()
        .map_or_else(|| root.clone(), |scope| root.selected(scope))
        .select_account(&request)?;
    ensure!(account.is_none_or(|a| a == target.scope), "wrong account");
    if matches!(request, Request::Create(_)) {
        target.may_start(&Principal::Agent(parent.clone()))?;
    }
    let fence = if cancel.is_none() {
        Some(
            root.db
                .read_with(|tx| Fence::read(tx, &target.account_scope()))?,
        )
    } else {
        None
    };
    if matches!(authority, Authority::Agent { .. }) {
        // What was not sent can be stopped during a hold as well.
        if !stopped.as_ref().is_some_and(Point::unsent) {
            allowed(&target, child)?;
        }
        allowed(route(root, &reg)?, &parent)?;
    }
    if matches!(authority, Authority::PersonAnswer(_)) {
        allowed(&target, child)?;
    }
    let mode = if managed.is_some() {
        let provider = match &request {
            Request::Create(q) => q.provider.clone(),
            _ => root.registration(child)?.provider,
        };
        Some(match provider.as_str() {
            "codex" => "read-only",
            "antigravity" => "plan",
            _ => bail!("provider refused"),
        })
    } else {
        None
    };
    let record = Record {
        image: managed.as_ref().and_then(|q| q.image.clone()),
        mode,
        reads,
        policy,
        chosen: managed.as_ref().and_then(|q| q.chosen.clone()),
        requested_preset,
        review,
        preset,
        defaults: if cancel.is_none() {
            let Principal::Person(owner) = &reg.owner else {
                bail!("person required")
            };
            let provider = match &request {
                Request::Create(c) => c.provider.clone(),
                _ => root.registration(child)?.provider,
            };
            Some((owner.clone(), reg.provider.clone(), provider))
        } else {
            None
        },
        selected,
        authority,
        cancel,
        caller: parent.clone(),
        operation: op.clone(),
        input_digest: input_digest.clone(),
        purpose,
        title,
        text_digest: digest(&text)?,
        limits,
        fence,
    };
    let result = match stopped {
        Some(point) => {
            target
                .stop_call(by, &reg.owner, &request, record, point)
                .await
        }
        None => {
            let _guard = target
                .entering(&by, &request)
                .map_err(|_| anyhow::anyhow!("operation in progress"))?;
            target
                .accept_with(by, &request, Some(record), None, None)
                .await
                .map(drop)
        }
    };
    if fresh && result.is_ok() && target.offline() {
        // As in the old system: nothing waits for a Machine that was away from
        // the beginning. If this does not succeed, the limit still counts.
        let _ = target.expire_call(&id, &OFFLINE).await;
    }
    if let Some(row) = receipt(root, &parent, &op)? {
        ensure!(row.digest == input_digest, "operation conflict");
        root.changed(&parent);
        return row.view(root);
    }
    result?;
    bail!("call receipt unavailable")
}

pub(crate) fn full_range(base: &str, commit: &str) -> bool {
    matches!(base.len(), 40 | 64)
        && base.len() == commit.len()
        && !base.eq_ignore_ascii_case(commit)
        && [base, commit]
            .iter()
            .all(|id| id.bytes().all(|b| b.is_ascii_hexdigit()) && id.bytes().any(|b| b != b'0'))
}

fn instruction(q: &CallStart, project: Option<&str>) -> Result<(&'static str, String)> {
    if q.purpose == CallPurpose::Task {
        ensure!(
            q.commit.is_none() && q.base.is_none(),
            "unexpected review range"
        );
        return Ok(("task", q.text.clone()));
    }
    let project = project.context("review requires a project")?;
    ensure!(
        q.project.as_deref().unwrap_or(project) == project,
        "review requires the same project"
    );
    let base = q.base.as_deref().context("missing base")?;
    let commit = q.commit.as_deref().context("missing commit")?;
    ensure!(full_range(base, commit), "expected full commit IDs");
    ensure!(!q.text.trim().is_empty(), "empty review notes");
    Ok((
        "review",
        format!(
            "{}Range: {base}..{commit}\nNotes:\n{}",
            include_str!("review.txt"),
            q.text
        ),
    ))
}

pub(super) fn same_repository(tx: &Transaction<'_>, parent: &str, child: &str) -> Result<()> {
    ensure!(
        tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_projects p JOIN service_projects c
        ON c.machine=p.machine AND c.root=p.root WHERE p.session=? AND c.session=?)",
            (parent, child),
            |r| r.get::<_, bool>(0)
        )?,
        "review requires the same Machine and repository"
    );
    Ok(())
}

/// The largest `chars` a reader may ask for. One page can hold less, then
/// `next` says where to go on.
pub(crate) const MOST_CHARS: u64 = 12000;

fn result(s: &Joined, row: &Row, attempt: &str, query: &CallResult) -> Result<Option<CallText>> {
    let chars = query.chars.unwrap_or(reply::PAGE);
    ensure!((1..=MOST_CHARS).contains(&chars), "invalid chars");
    let answer = s.final_answer(&row.child, attempt, query.offset.unwrap_or(0), chars)?;
    if answer.is_none() && row.state == "open" {
        return Ok(None);
    }
    // A stopped or failed turn may have said something too, and an ended one
    // nothing. The state tells them from a whole answer.
    let (text, next, earlier) = answer.map_or_else(
        || (String::new(), 0, 0),
        |answer| (answer.text, answer.next, answer.earlier),
    );
    Ok(Some(CallText {
        text,
        next: Some(next),
        state: Some(serde_json::from_value(json!(row.state))?),
        earlier: Some(earlier),
    }))
}

// A person can still read the result after the source worker has exited.
// Scope by parent and by the exact attempt, even after a continuation.
/// The reviews of a session. With `rounds` every call it made, each with its
/// times: a continued call is a round of its own, and a summary names only the last.
pub(crate) fn reviews(root: &Joined, query: ReviewRead, rounds: bool) -> Result<Value> {
    let parent = &query.session;
    if let Some(result) = query.result {
        let row = lookup(root, parent, &result.call)?.context("missing review")?;
        ensure!(rounds || row.purpose == "review", "wrong purpose");
        let id = row.attempt(root)?.context("no review attempt")?;
        return Ok(json!(
            self::result(root, &row, &id, &result)?.context("no answer")?
        ));
    }
    let most = if rounds { 64 } else { 16 };
    let mut rows = root.db.read_with(|tx| {
        let mut q = tx.prepare(&format!(
            "{SELECT}AND (? OR purpose='review') AND rowid<? ORDER BY rowid DESC LIMIT ?"
        ))?;
        let before = query.before.unwrap_or(i64::MAX as u64);
        Ok(q.query_map((parent, rounds, before, most + 1), Row::read)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    })?;
    let next = (rows.len() > most).then(|| rows[most - 1].position);
    rows.truncate(most);
    let mut calls = Vec::new();
    for row in &rows {
        let mut call = row.view(root)?;
        if rounds {
            let (created, ended) = row.times(root)?;
            call["created_ms"] = json!(created);
            if let Some(ended) = ended {
                call["ended_ms"] = json!(ended);
            }
        }
        calls.push(call);
    }
    let mut value = json!({"calls":calls});
    if let Some(n) = next {
        value["next"] = json!(n);
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review() -> CallStart {
        serde_json::from_value(json!({
            "provider":"fixture","title":"Check","purpose":"review",
            "text":"Check ordering","base":"a".repeat(40),"commit":"b".repeat(40)
        }))
        .unwrap()
    }

    #[test]
    fn review_requires_full_range_and_same_project() -> Result<()> {
        let mut q = review();
        let (_, text) = instruction(&q, Some("example"))?;
        assert!(text.ends_with("Check ordering"));
        assert!(text.contains("missing commit"));
        assert!(text.contains(&format!("{}..{}", "a".repeat(40), "b".repeat(40))));
        assert!(text.contains("Change nothing") && text.contains("one verdict line"));
        assert!(instruction(&q, None).is_err());
        let mut equal = review();
        equal.commit = Some("A".repeat(40));
        assert!(instruction(&equal, Some("example")).is_err());
        q.project = Some("another".into());
        assert!(instruction(&q, Some("example")).is_err());
        for bad in [
            None,
            Some("abc1234".into()),
            Some("g".repeat(40)),
            Some("0".repeat(40)),
            Some("a".repeat(64)),
        ] {
            let mut q = review();
            q.commit = bad.clone();
            assert!(instruction(&q, Some("example")).is_err());
            q = review();
            q.base = bad;
            assert!(instruction(&q, Some("example")).is_err());
        }
        Ok(())
    }

    #[test]
    fn review_requires_both_pins_in_same_repository() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        tx.execute_batch(
            "CREATE TABLE service_projects(session TEXT PRIMARY KEY,machine TEXT,root TEXT);
          INSERT INTO service_projects VALUES('p','one','/source'),('c','two','/source');",
        )?;
        assert!(same_repository(&tx, "p", "c").is_err());
        tx.execute(
            "UPDATE service_projects SET machine='one',root='/other' WHERE session='c'",
            [],
        )?;
        assert!(same_repository(&tx, "p", "c").is_err());
        tx.execute(
            "UPDATE service_projects SET root='/source' WHERE session='c'",
            [],
        )?;
        same_repository(&tx, "p", "c")?;
        assert!(same_repository(&tx, "p", "absent").is_err());
        Ok(())
    }
}

/// A child that draws, never one that reads a copy.
pub(super) fn image_child(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    Ok(tx
        .prepare(
            "SELECT 1 FROM agent_calls c JOIN agent_image_rounds i USING(call) WHERE c.child=?
             AND NOT EXISTS(SELECT 1 FROM agent_operations r
                WHERE r.caller=c.caller AND r.operation='round/'||c.call)",
        )?
        .exists([session])?)
}

#[test]
fn image_rollback_reads_binding_without_allowing_ordinary_launch() -> Result<()> {
    use machine_wire::execution::LaunchBinding;
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    tx.execute_batch("CREATE TABLE service_sessions(session TEXT PRIMARY KEY); INSERT INTO service_sessions VALUES('parent'),('child');")?;
    install(&tx)?;
    let raw = json!({"schema":1,"phase":"managed_child","session_id":"child","parent_session_id":"parent","machine_id":"fixture","workspace_id":"demo","cwd":"/managed/child/workspace","profile":"image_v1"});
    tx.execute("INSERT INTO agent_calls(call,caller,operation,input_digest,purpose,account,child,prompt,text_digest,created_ms) VALUES('c','parent','op','d','task','one','child','c','text',0)",[])?;
    tx.execute(
        "INSERT INTO agent_image_rounds(call,binding,artifacts) VALUES('c',?,?)",
        (serde_json::to_vec(&raw)?, b"[]".as_slice()),
    )?;
    install(&tx)?;
    control::install(&tx)?;
    let bytes: Vec<u8> = tx.query_row(
        "SELECT binding FROM agent_image_rounds WHERE call='c'",
        [],
        |r| r.get(0),
    )?;
    let LaunchBinding::Image(b) = serde_json::from_slice(&bytes)? else {
        bail!("wrong binding")
    };
    assert!(b.accepts("child", "fixture", "/managed/child/workspace"));
    assert!(!b.accepts("parent", "fixture", "/managed/child/workspace"));
    assert!(image_child(&tx, "child")?);
    assert!(!image_child(&tx, "parent")?);
    Ok(())
}
