//! control.apply {name, input}: the old catalogue of control operations.
//! Each group of names is one part with its own file.
mod accounts;
mod cache;
mod configured;
mod copies;
mod create;
mod delegate;
mod diagnostics;
mod edits;
mod errors;
mod evals;
mod inline;
mod installs;
mod logins;
mod looks;
mod more;
mod page;
mod plugins;
mod purge;
mod queue;
mod reads;
mod select;
mod sessions;
mod sync;
mod troubles;
mod wide;

use super::{
    Ask, Door, Family, Mode, Reply,
    answer::ok,
    help::{Topic, declared, missing},
};
use crate::join::control::{Order, busy, domain_operation, past::ON_ITS_WAY};
use aside::Mutex;
use errors::Error;
pub(super) use inline::{LIMIT_MS as WAIT_LIMIT_MS, handed_over};
pub(super) use logins::{ACCOUNTS, LOGINS, PROMOTIONS, TOPIC as ACCOUNT_TOPIC};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, sync::PoisonError, time::Duration};

/// One name of the old catalogue, with its old input text.
struct Operation {
    name: &'static str,
    write: bool,
    input: &'static str,
}

struct Part {
    /// Whether a setting offers this part. Closed, it is as if missing.
    open: fn(&Door) -> bool,
    operations: &'static [Operation],
    answer: fn(Write) -> Reply,
}

const PARTS: &[Part] = &[
    queue::PART,
    edits::QUEUE,
    edits::DRAFTS,
    sessions::PART,
    more::PART,
    wide::PART,
    sync::PART,
    copies::PART,
    create::PART,
    delegate::PART,
    accounts::PART,
    purge::PART,
    configured::PART,
    cache::PART,
    plugins::PART,
    installs::PART,
];

pub(super) const FAMILY: Family = Family {
    operations: &[
        "control.list",
        "control.describe",
        "control.read",
        "control.apply",
    ],
    receipts: Some("control"),
    open: |door| door.policy.mode != Mode::List,
    answer: |door, ask| Box::pin(answer(door, ask)),
};

/// A checked `control.apply`. It has no receipt yet.
struct Write {
    door: Door,
    name: String,
    input: Value,
    operation: String,
    digest: String,
    /// The number of this operation at whatever it acts on.
    domain: String,
    /// Until then the answer waits for the result of the message.
    until: Option<clock::Instant>,
}

impl Write {
    fn caller(&self) -> &str {
        &self.door.binding.launch.session_id
    }

    /// Opens the watch of an order for the end of its message.
    fn watch(&self, order: &mut Order, waits: bool) {
        let id = format!("m-{}", self.domain);
        order.receipt["notify"] = json!(true);
        order.receipt["watch"] = json!(id);
        if waits {
            let left = self
                .until
                .map(|until| until.saturating_duration_since(clock::Instant::now()));
            order.receipt["waited_ms"] = json!(left.map_or(0, |left| left.as_millis() as u64));
            order.receipt["wait_limit_ms"] = json!(WAIT_LIMIT_MS);
        }
        order.watch = Some(id);
    }

    fn order(&self, mut receipt: Value) -> Order {
        receipt["domain_operation"] = json!(self.domain);
        Order {
            caller: self.caller().to_owned(),
            operation: self.operation.clone(),
            digest: self.digest.clone(),
            receipt,
            watch: None,
            turn: None,
            plain: false,
            asleep: None,
            seen: None,
            certain: false,
            place: None,
            route: None,
            helps: false,
        }
    }

    /// Nothing happened, and the same number may be used again.
    fn refused(&self, error: Error) -> Value {
        errors::write(error)
    }

    /// Nothing happened, and nothing can happen under this number any more.
    fn rejected(&self, receipt: Value) -> Value {
        let stored = self.door.root.keep(&self.order(receipt));
        self.settled(stored.err())
    }

    /// The ledger alone says what became of it.
    fn settled(&self, error: Option<anyhow::Error>) -> Value {
        match self.door.root.operation(self.caller(), &self.operation) {
            Ok(Some((digest, receipt))) if digest == self.digest => ok(view(receipt)),
            Ok(Some(_)) => self.refused("operation_conflict".into()),
            Ok(None) if error.is_some() => self.refused("unavailable".into()),
            _ => errors::uncertain(),
        }
    }
}

/// What the sender of a watched message is told to do.
const NEXT_NOTICE: &str =
    "End your turn; Matrix posts a notice into this session when that turn ends.";

/// The `notify` of a creation. `Err` is a definite refusal receipt.
fn notice(write: &Write, first: bool) -> Result<bool, Value> {
    if !queue::asks_notice(&write.input)? {
        return Ok(false);
    }
    if !first {
        return Err(queue::rejected(
            "notify_requires_initial_prompt",
            "Give body.initial_prompt to be notified when its turn ends.",
        ));
    }
    queue::room_for_notice(write)?;
    Ok(true)
}

/// A child of a call belongs to that call.
fn protected() -> Value {
    json!({"status":"rejected","error":"subagent_or_managed_child_protected"})
}

/// The state of a session can change while an operation is decided. Then
/// nothing is stored, and it is tried again.
async fn patient<F: Future<Output = anyhow::Result<()>>>(
    mut attempt: impl FnMut() -> F,
) -> anyhow::Result<()> {
    for pause in [100, 300, 800] {
        match attempt().await {
            Err(error) if busy(&error.to_string()) || error.to_string() == ON_ITS_WAY => {}
            done => return done,
        }
        clock::sleep(Duration::from_millis(pause)).await;
    }
    attempt().await
}

async fn answer(door: Door, ask: Ask) -> Value {
    match ask.action.as_str() {
        "control.apply" => apply(door, ask).await,
        "receipts.get" => receipt(&door, &ask),
        op => read(&door, op, &ask.arguments)
            .await
            .map_or_else(|error| errors::read(op, &ask.arguments, error), ok),
    }
}

/// The operations at work now. A repeat meanwhile cannot know their outcome.
static RUNNING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

struct Running(String);

impl Running {
    fn enter(domain: &str) -> Option<Self> {
        let mut all = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        all.insert(domain.to_owned())
            .then(|| Self(domain.to_owned()))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut all = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        all.remove(&self.0);
    }
}

async fn apply(door: Door, ask: Ask) -> Value {
    let (write, part) = match parse(door, ask) {
        Ok(parsed) => parsed,
        Err(refusal) => return refusal,
    };
    let Some(running) = Running::enter(&write.domain) else {
        return errors::uncertain();
    };
    match write.door.root.operation(write.caller(), &write.operation) {
        Ok(None) => {}
        Ok(Some(_)) => return write.settled(None),
        // It may have a receipt that cannot be read now.
        Err(_) => return errors::uncertain(),
    }
    let (door, operation, until) = (write.door.clone(), write.operation.clone(), write.until);
    // A caller that goes away must not cut an effect from its receipt.
    let work = (part.answer)(write);
    let answer = tasks::spawn(async move {
        let _running = running;
        work.await
    })
    .await
    .unwrap_or_else(|_| errors::uncertain());
    let value = &answer["value"];
    if let Some(until) = until
        && value["status"] == "accepted"
        && let Some(watch) = value["watch"].as_str()
        && let Some(answer) = inline::wait(&door, &operation, watch, until).await
    {
        return answer;
    }
    answer
}

fn parse(door: Door, ask: Ask) -> Result<(Write, &'static Part), Value> {
    let args = &ask.arguments;
    let refused = |error: Error| errors::write(error);
    let object = args.as_object().ok_or_else(|| {
        refused(errors::argument(
            "check required fields, argument types and accepted enum options",
        ))
    })?;
    if object.keys().any(|key| key != "name" && key != "input") {
        // Without the options, as the old one said it here.
        let error = errors::only_keys(args, &["name", "input"]);
        error.map_err(|mut error| {
            if let Some(detail) = &mut error.detail {
                detail.truncate(detail.find(';').unwrap_or(detail.len()));
            }
            refused(error)
        })?;
    }
    for key in ["name", "input"] {
        if !object.contains_key(key) {
            return Err(refused(errors::argument(format!("{key} is required"))));
        }
    }
    let name = args["name"].as_str().unwrap_or_default().to_owned();
    if matches!(
        name.as_str(),
        "agents.create"
            | "agents.update"
            | "agents.patch"
            | "agents.duplicate"
            | "agents.archive"
            | "queue.release_hold"
            | "accounts.browser_reset"
    ) {
        return Err(refused("owner_only_preference".into()));
    }
    let Some(op) = offered(&door, &name) else {
        return Err(if known_domain(&name) {
            missing(&name)
        } else {
            refused("unknown_operation".into())
        });
    };
    let part = PARTS
        .iter()
        .find(|part| op.write && part.operations.iter().any(|op| op.name == name))
        .ok_or_else(|| refused("read_only".into()))?;
    let operation = ask
        .operation
        .filter(|op| crate::id("operation", op).is_ok())
        .ok_or_else(|| refused("invalid_operation".into()))?;
    let caller = &door.binding.launch.session_id;
    if !door.root.controls(caller).unwrap_or(false) {
        return Err(refused("permission_denied".into()));
    }
    let domain = domain_operation(caller, &operation).map_err(|_| refused("unavailable".into()))?;
    let write = Write {
        digest: digest(args.clone()),
        until: inline::until(&args["input"], notifies(args), door.wait_ms),
        input: args["input"].clone(),
        name,
        operation,
        domain,
        door,
    };
    Ok((write, part))
}

/// A delegation always tells its caller.
fn notifies(args: &Value) -> bool {
    args["name"] == delegate::NAME || args["input"]["notify"] == true
}

/// How long the caller wants to wait for the answer changes no effect.
fn digest(mut args: Value) -> String {
    if args["input"]["wait_ms_before_async"].is_u64()
        && notifies(&args)
        && let Some(input) = args["input"].as_object_mut()
    {
        input.remove("wait_ms_before_async");
    }
    canonical(&args)
}

fn canonical(value: &Value) -> String {
    fn sorted(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut keys: Vec<_> = map.iter().collect();
                keys.sort_unstable_by_key(|(key, _)| *key);
                Value::Object(
                    keys.into_iter()
                        .map(|(key, value)| (key.clone(), sorted(value)))
                        .collect(),
                )
            }
            Value::Array(items) => items.iter().map(sorted).collect(),
            other => other.clone(),
        }
    }
    format!("{:x}", Sha256::digest(sorted(value).to_string()))
}

fn receipt(door: &Door, ask: &Ask) -> Value {
    let args = &ask.arguments;
    if ask.operation.is_some() || args.as_object().is_none_or(|args| args.len() != 2) {
        return errors::write("invalid_argument".into());
    }
    let caller = &door.binding.launch.session_id;
    let Some(op) = args["operation"].as_str() else {
        return errors::write("invalid_argument".into());
    };
    match door.root.operation(caller, op) {
        Ok(found) => ok(view(found.map_or_else(unknown, |(_, receipt)| receipt))),
        Err(_) => errors::uncertain(),
    }
}

fn unknown() -> Value {
    json!({"status":"unknown"})
}

fn view(mut receipt: Value) -> Value {
    errors::complete(&mut receipt);
    if serde_json::to_vec(&receipt).is_ok_and(|bytes| bytes.len() <= 8 * 1024) {
        return receipt;
    }
    json!({"status":receipt["status"],"http_status":receipt["http_status"],
        "domain_operation":receipt["domain_operation"],"partial":true,
        "detail":"matrix.control.read('operations.receipt',{operation},selection)"})
}

async fn read(door: &Door, op: &str, args: &Value) -> Result<Value, Error> {
    let caller = &door.binding.launch.session_id;
    let writes = door.root.controls(caller).unwrap_or(false);
    match op {
        "control.list" => {
            errors::only_keys(args, &["domain"])?;
            let domain = args
                .get("domain")
                .map(|_| errors::text(args, "domain"))
                .transpose()?;
            let mut value = list(door, domain, writes);
            value["writes_available"] = json!(writes);
            Ok(value)
        }
        "control.describe" => {
            errors::only_keys(args, &["name"])?;
            let op = offered(door, errors::text(args, "name")?).ok_or("unknown_operation")?;
            let mut value = describe(op);
            value["available"] = json!(writes || !op.write);
            Ok(value)
        }
        _ => {
            errors::only_keys(args, &["name", "input", "selection"])?;
            let op = offered(door, errors::text(args, "name")?).ok_or("unknown_operation")?;
            if op.write {
                return Err("read_only".into());
            }
            let value = reads::answer(door, op.name, &args["input"]).await?;
            let all = json!({"describe":true});
            if args.get("selection").is_some_and(|s| !s.is_object()) {
                return Err(errors::argument("selection must be an object"));
            }
            Ok(json!({"revision":canonical(&value),
                "page":select::select(&value, args.get("selection").unwrap_or(&all))?}))
        }
    }
}

/// The value of another read of this Matrix.
async fn through(door: &Door, family: &Family, op: &str, args: Value) -> Result<Value, Error> {
    if !(family.open)(door) {
        return Err("unavailable".into());
    }
    let ask = Ask {
        action: op.into(),
        arguments: args,
        operation: None,
    };
    let mut said = (family.answer)(door.clone(), ask).await;
    if said["state"] == "ok" {
        return Ok(said["value"].take());
    }
    Err(said["error"]["code"]
        .as_str()
        .unwrap_or("unavailable")
        .into())
}

fn readable() -> impl Iterator<Item = &'static Operation> {
    let asked = reads::PAGES.iter().flat_map(|part| part.iter());
    reads::ALL
        .iter()
        .map(|(op, _)| op)
        .chain(asked.map(|(op, _)| op))
}

fn catalogue() -> impl Iterator<Item = &'static Operation> {
    readable().chain(PARTS.iter().flat_map(|part| part.operations))
}

/// What this session can use now.
fn open(door: &Door) -> impl Iterator<Item = &'static Operation> {
    readable().chain(
        PARTS
            .iter()
            .filter(|part| (part.open)(door))
            .flat_map(|part| part.operations),
    )
}

fn offered(door: &Door, name: &str) -> Option<&'static Operation> {
    open(door).find(|op| op.name == name)
}

fn find(name: &str) -> Option<&'static Operation> {
    catalogue().find(|op| op.name == name)
}

/// Whether this name of the old catalogue is built here.
#[cfg(test)]
pub(super) fn offers(name: &str) -> bool {
    find(name).is_some()
}

fn known_domain(name: &str) -> bool {
    name.split_once('.')
        .is_some_and(|(domain, _)| DOMAINS.contains(&domain))
}

fn list(door: &Door, domain: Option<&str>, writes: bool) -> Value {
    if let Some(domain) = domain {
        return json!({"operations":open(door)
            .filter(|op| op.name.split('.').next() == Some(domain))
            .map(|op| json!({"name":op.name,"write":op.write,"available":writes || !op.write}))
            .collect::<Vec<_>>()});
    }
    let mut domains = std::collections::BTreeMap::<&str, usize>::new();
    for op in open(door) {
        *domains
            .entry(op.name.split('.').next().unwrap_or_default())
            .or_default() += 1;
    }
    json!({"domains":domains,
        "next":"control.list(domain), then control.describe(name)",
        "exceptions":{"identity":"Interactive login, passkeys, credential export and granting authority stay with their identity owner.",
        "host":"Device-local config, binary deployment and host enrollment use their owning CLI; no host credential is inherited by a session.",
        "native":"Filesystem/code editing and native agent execution retain the runtime's native tools.",
        "machine_scope":"A parent executing outside the Controller host cannot write to other Machines or shared state (machine_scope_denied).",
        "streams":"UI subscriptions, telemetry ingestion and browser leases retain their protocol owners."}})
}

fn describe(op: &Operation) -> Value {
    json!({"name":op.name,"write":op.write,"input":op.input,
        "invoke":if op.write {"matrix_execute({action:'control.apply',operation,arguments:{name,input}})"} else {"matrix.control.read(name,input,{path?,offset?,limit?,chars?,describe?})"},
        "receipt":if op.write {Some("matrix_receipt({domain:'control',operation}); accepted is submission, not completion. Pending/unknown is not safe to replay under a new id.")} else {None}})
}

/// Every domain of the old catalogue.
const DOMAINS: &[&str] = &[
    "sessions",
    "queue",
    "drafts",
    "configuration",
    "tools",
    "folders",
    "usage",
    "machines",
    "projects",
    "plugins",
    "diagnostics",
    "sync",
    "agents",
    "operations",
    "accounts",
    "admission",
    "cache",
    "documents",
    "evals",
    "experiments",
];

pub(super) const TOPIC: Topic = Topic {
    name: "control",
    open: FAMILY.open,
    value: |door| {
        let domains: Vec<_> = DOMAINS
            .iter()
            .filter(|domain| open(door).any(|op| op.name.split('.').next() == Some(domain)))
            .collect();
        json!({"types":declared(door, "control", &[SDK]),"domains":domains})
    },
    actions: |door| {
        let mut text = String::new();
        if offered(door, delegate::NAME).is_some() {
            text.push_str(DELEGATE);
        }
        text.push_str(APPLY);
        text
    },
    cards: &[],
};

const DELEGATE: &str = r#"// Isolated worktree edits: control.apply {name:"sessions.delegate",input};
//   control.describe("sessions.delegate"); wait_ms_before_async for tasks under a minute.
"#;
const APPLY: &str = "// control.apply: {name:string,input:object}; discover via matrix.control.list(domain)/describe(name).\n";
const SDK: &str = r#"
export interface Cowboy {
 control: {
  list(domain?:string):Promise<unknown>; // small catalog; no payloads or schemas
  describe(name:string):Promise<unknown>; // exact operation input, authority and receipt contract
  read(name:string,input?:object,selection?:{path?:string;offset?:number;limit?:number;chars?:number;describe?:boolean}):Promise<unknown>;
 };
}
// Writes: matrix_execute({action:'control.apply',operation,arguments:{name,input}}).
// Reads cannot invoke writes. Same operation + identical input never submits twice.
// Receipts: matrix_receipt({domain:'control',operation}). Pending/unknown needs observation,
// never an automatic new operation. Domain admission does not prove asynchronous completion.
// Prefer MCP for Matrix state and control. CLI remains a supported fallback when the
// live MCP capability is unavailable; do not repeatedly reload help at the same revision.
"#;
