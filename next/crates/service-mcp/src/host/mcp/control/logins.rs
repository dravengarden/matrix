//! The account operations of the old `matrix.accounts` and `matrix_execute`:
//! sign-ins as they stand, their cancellation, and the browser of an account.
//! Only a person starts a sign-in or gives an account more than it has.
//!
//! A sign-in shows its state only. Its address and its code stay with the
//! person. The new Matrix has no revocation, transition or promotion, so each
//! of these is answered as the old one answered when there was none.
use super::accounts::aside;
use super::{
    super::{
        Ask as Asked, Door, Family, Mode, Reply,
        answer::ok,
        help::{Topic, declared},
        reads::accounts as known,
    },
    errors::{self, Error, argument, only_keys, text},
    page::{self, Ask},
};
use serde_json::{Value, json};
use service_core::host::account_names::{self, Rename};

const fn family(operations: &'static [&'static str], receipts: &'static str) -> Family {
    Family {
        operations,
        receipts: Some(receipts),
        open: |door| door.policy.mode != Mode::List,
        answer: |door, ask| Box::pin(answer(door, ask)) as Reply,
    }
}

const READS: &[&str] = &[
    "accounts.login_options",
    "accounts.logins",
    "accounts.login_status",
    "accounts.revocation_status",
    "accounts.transition_status",
    "accounts.browser",
    "browsers.list",
];
pub(in super::super) const LOGINS: Family = family(READS, "logins");
pub(in super::super) const ACCOUNTS: Family = family(
    &[
        "accounts.update",
        "accounts.revoke",
        "accounts.login_start",
        "accounts.promote_native_login",
        "accounts.login_cancel",
        "accounts.login_cancel_request",
        "accounts.reconcile",
        "accounts.transition_plan",
        "accounts.transition_reconcile",
    ],
    "accounts",
);
pub(in super::super) const PROMOTIONS: Family = family(&[], "promotions");

pub(in super::super) const TOPIC: Topic = Topic {
    name: "accounts",
    open: known::FAMILY.open,
    value: |door| json!({"types":declared(door, "accounts", &[SDK])}),
    actions: |door| {
        if (ACCOUNTS.open)(door) {
            "// accounts.login_cancel_request {account_id,request_id} cancels a sign-in that runs.\n// Everything that starts a sign-in or gives an account more needs a person.\n".into()
        } else {
            String::new()
        }
    },
    cards: &[],
};
const SDK: &str = r#"export interface AccountList{registry:{revision:number;accounts:{id:string;provider_id:string;label:string;enabled:boolean;revoking:boolean}[];defaults:Record<string,string>};retired_default_providers:string[];session_admission:string;session_providers:string[]}
export interface Cowboy{accounts:{
    list():Promise<AccountList>;
    usage(account_id:string):Promise<unknown>;
    login_options(account_id:string,machine_id:string):Promise<unknown>;// readiness as it stands; no permission
    logins(account_id:string,q?:{after_machine?:string;limit?:number}):Promise<unknown>;// the sign-in of each Machine
    login_status(account_id:string,request_id:string):Promise<unknown>;
    revocation_status(account_id:string):Promise<unknown>;
    transition_status(operation:string):Promise<unknown>;
    browser(account_id:string,machine_id?:string):Promise<unknown>;// state of the Machine browser
};browsers:{list():Promise<unknown>}}
// Only a person can start a sign-in. Sessions may observe and cancel one:
// matrix_execute({action:"accounts.login_cancel_request",operation,arguments:{account_id,request_id}}).
// Its address and code are shown to the person only. Observe the end through login_status.
// accounts.update: {expected_revision,change:{type:'rename',id,label}} renames an account for every page (revision of accounts.list). Whether an account and its browser are used stands in the deployed configuration.
// Browser: control.apply accounts.browser_open|navigate|snapshot|hibernate. Close an Antigravity account: accounts.control.
"#;

async fn answer(door: Door, ask: Asked) -> Value {
    let op = ask.action.as_str();
    if op == "receipts.get" {
        return receipt(&door, &ask);
    }
    if READS.contains(&op) {
        let read = read(&door, op, &ask.arguments).await;
        return read.map_or_else(|error| errors::read(op, &ask.arguments, error), ok);
    }
    match act(&door, &ask).await {
        Ok(value) => ok(value),
        Err(error) => errors::write(error),
    }
}

/// Only a rename leaves a receipt: a cancellation is repeated without harm,
/// and a session starts none of the others.
fn receipt(door: &Door, ask: &Asked) -> Value {
    let args = &ask.arguments;
    if only_keys(args, &["domain", "operation"]).is_err()
        || text(args, "operation").map_or(true, |op| crate::id("operation", op).is_err())
    {
        return errors::write("invalid_argument".into());
    }
    if let Err(error) = page::owner(door) {
        return errors::write(error);
    }
    ok(if args["domain"] == "logins" {
        json!({"status":"unknown","dispatch_reserved":false})
    } else if args["domain"] == "accounts"
        && let Ok(Some(done)) = account_names::kept(
            &door.root,
            &door.binding.launch.session_id,
            args["operation"].as_str().unwrap_or_default(),
        )
    {
        done
    } else {
        json!({"status":"unknown"})
    })
}

fn account<'a>(door: &Door, args: &'a Value) -> Result<&'a str, Error> {
    let account = text(args, "account_id")?;
    if crate::id("account_id", account).is_err() || !door.sources.accounts.contains_key(account) {
        return Err("account_unavailable".into());
    }
    Ok(account)
}

async fn read(door: &Door, op: &str, args: &Value) -> Result<Value, Error> {
    page::owner(door)?;
    match op {
        "accounts.login_options" => {
            only_keys(args, &["account_id", "machine_id"])?;
            options(door, account(door, args)?, text(args, "machine_id")?).await
        }
        "accounts.logins" => {
            only_keys(args, &["account_id", "after_machine", "limit"])?;
            let after = match args.get("after_machine") {
                None | Some(Value::Null) => "",
                Some(_) => text(args, "after_machine")?,
            };
            let limit = args.get("limit").filter(|n| !n.is_null());
            if limit.is_some_and(|n| n.as_u64().is_none_or(|n| !(1..=50).contains(&n))) {
                return Err(argument("limit must be 1 to 50"));
            }
            let place = Place::find(door, account(door, args)?).await?;
            let login = place.login(door, json!({"tag":"login_status"}), true);
            let logins: Vec<_> = (login.await?.into_iter())
                .filter(|login| login["machine_id"].as_str() > Some(after))
                .collect();
            Ok(
                json!({"account_id":place.account,"provider_id":place.provider,"logins":logins,
                "next_after_machine":null}),
            )
        }
        "accounts.login_status" => {
            only_keys(args, &["account_id", "request_id"])?;
            let request = request(args)?;
            let place = Place::find(door, account(door, args)?).await?;
            place.request(door, "login_status", request).await
        }
        "accounts.revocation_status" => {
            only_keys(args, &["account_id"])?;
            Ok(json!({"status":"not_started","account_id":account(door, args)?}))
        }
        "accounts.transition_status" => {
            only_keys(args, &["operation"])?;
            let operation = text(args, "operation")?;
            crate::id("operation", operation).map_err(|_| "invalid_argument")?;
            let mut value = transition();
            value["operation"] = json!(operation);
            Ok(value)
        }
        "accounts.browser" => {
            only_keys(args, &["account_id", "machine_id"])?;
            browser(door, args).await
        }
        _ => {
            only_keys(args, &[])?;
            // A browser belongs to an account here. There is no other one.
            Ok(
                json!({"gate":"not_enabled","limit":0,"default_machine":null,
                "capable_machines":[],"browsers":[]}),
            )
        }
    }
}

fn transition() -> Value {
    json!({"stage":"unknown","evidence":"historical","worker_state":"not_observed"})
}

fn request(args: &Value) -> Result<&str, Error> {
    let request = text(args, "request_id")?;
    crate::id("request_id", request).map_err(|_| "invalid_login_reference")?;
    Ok(request)
}

async fn browser(door: &Door, args: &Value) -> Result<Value, Error> {
    let account = account(door, args)?;
    let machine = match args.get("machine_id") {
        None | Some(Value::Null) => None,
        Some(_) => Some(text(args, "machine_id")?),
    };
    let asked = Ask {
        path: format!("/v1/machine-browser/{account}"),
        body: None,
        reads: "",
        headers: Vec::new(),
    };
    let value = match page::with(door, asked).await {
        Err(error) if error.code == "not_found" => {
            return Ok(json!({"machine_id":null,"state":null,"placements":[],
                "admission":"browser_not_enabled","choose_machine":false,"capable_machines":[],
                "pinned":false,"pinned_machine":null,"share":null}));
        }
        value => value?,
    };
    if let Some(machine) = machine {
        let at = |key: &str| {
            value[key]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row["machine_id"] == machine))
        };
        if value["machine_id"] != machine && !at("placements") && !at("capable_machines") {
            return Err("browser_not_placed".into());
        }
    }
    Ok(value)
}

/// A place where the page signs in to an account.
struct Place {
    account: String,
    provider: String,
    digest: String,
    machine: String,
    /// Each place with its Machine, the account itself first.
    places: Vec<(String, String)>,
    version: String,
}

fn method(provider: &str) -> Option<&'static str> {
    match provider {
        "codex" => Some("chatgpt-subscription"),
        "antigravity" => Some("google-subscription"),
        "grok" => Some("xai-subscription"),
        _ => None,
    }
}

impl Place {
    async fn find(door: &Door, account: &str) -> Result<Self, Error> {
        let list = page::get(door, "/v1/projects").await?;
        let rows = list["accounts"].as_array().ok_or("unavailable")?;
        let own = (rows.iter())
            .find(|row| row["scope"] == account)
            .ok_or("account_unavailable")?;
        let word = |row: &Value, key: &str| row[key].as_str().unwrap_or_default().to_owned();
        let places = rows
            .iter()
            .filter(|row| {
                row["scope"] == account
                    || (row["account"] == account
                        && row["provider"] == own["provider"]
                        && row["digest"] == own["digest"])
            })
            .map(|row| (word(row, "scope"), word(row, "machine")));
        let mut places: Vec<_> = places.collect();
        places.sort_by_key(|(scope, _)| scope != account);
        Ok(Self {
            account: account.to_owned(),
            provider: word(own, "provider"),
            digest: word(own, "digest"),
            machine: word(own, "machine"),
            version: word(own, "version"),
            places,
        })
    }

    /// The last sign-in, or the one that `command` names. `quiet` asks no
    /// Machine for it.
    async fn login(
        &self,
        door: &Door,
        command: Value,
        quiet: bool,
    ) -> Result<Option<Value>, Error> {
        if method(&self.provider).is_none() || self.digest.is_empty() {
            return Ok(None);
        }
        let mut headers = vec![
            ("x-matrix-account", self.account.clone()),
            ("x-matrix-provider-digest", self.digest.clone()),
        ];
        if quiet {
            headers.push(("x-matrix-login-snapshot", "1".into()));
        }
        let asked = Ask {
            path: format!("/v1/account/{}", self.account),
            body: Some(command),
            reads: "",
            headers,
        };
        let owner = page::owner(door)?;
        let peers = door.peers.upgrade().ok_or("unavailable")?;
        let answer = peers.page_with(&owner, asked).await;
        let (status, headers, view) = answer.map_err(|_| "unavailable")?;
        match status.as_u16() {
            200 => {}
            409 => return Err("conflict".into()),
            403 => return Err("permission_denied".into()),
            _ => return Err("unavailable".into()),
        }
        let login = &view["login"];
        if login.is_null() {
            return Ok(None);
        }
        let machine = headers
            .get("x-matrix-login-machine")
            .and_then(|machine| machine.to_str().ok())
            .unwrap_or(&self.machine);
        let request = login["request_id"].as_str().unwrap_or_default();
        Ok(Some(json!({
            "status":match login["state"].as_str() {
                Some("sent" | "sending") => "active",
                Some("failed") => "inactive",
                Some(state @ ("completed" | "cancelled")) => state,
                _ => "unknown",
            },
            "request_id":request,"account_id":self.account,"provider_id":self.provider,
            "machine_id":machine,"cancel_requested":login["state"] == "cancelled",
            "native_generation":login["generation"].as_u64().filter(|n| *n > 0),
            "continue_url":format!("/#subscription-sign-in/bound-{}/{request}", self.account),
        })))
    }

    async fn request(&self, door: &Door, tag: &str, request: &str) -> Result<Value, Error> {
        let named = self.login(door, json!({"tag":tag,"request_id":request}), false);
        match named.await {
            Ok(Some(login)) if login["request_id"] == request => Ok(login),
            Ok(_) => Err("login_operation_not_found".into()),
            Err(error) if error.code == "conflict" => {
                // The route does not say why. What is not the sign-in that
                // stands is none that this session can name.
                let last = self.login(door, json!({"tag":"login_status"}), true).await;
                Err(match last {
                    Ok(Some(last)) if last["request_id"] == request => "unavailable".into(),
                    Ok(_) => "login_operation_not_found".into(),
                    Err(error) => error,
                })
            }
            Err(error) => Err(error),
        }
    }
}

async fn options(door: &Door, account: &str, machine: &str) -> Result<Value, Error> {
    let place = Place::find(door, account).await?;
    let asked = Ask {
        path: "/v1/settings/providers".into(),
        body: None,
        reads: "",
        headers: vec![("x-matrix-login-places", "1".into())],
    };
    let snapshot = page::with(door, asked).await?;
    let at = (place.places.iter()).find(|(_, at)| at == machine);
    let row = at.and_then(|(scope, _)| {
        snapshot["providers"]
            .as_array()?
            .iter()
            .find(|row| row["label"] == *scope)
    });
    let missing = |row: &Value| {
        row["holds"]
            .as_array()
            .is_some_and(|all| all.iter().any(|h| h == "Machine or provider unavailable"))
    };
    let reason = match (method(&place.provider), at, row) {
        (None, ..) => Some("native_identity_verification_unavailable"),
        (_, None, _) => Some("machine_not_permitted"),
        (_, _, None) => Some("machine_unavailable"),
        (_, _, Some(row)) if missing(row) => Some("machine_unavailable"),
        (_, _, Some(row)) if row["uncertain"] == true => Some("sign_in_outcome_unknown"),
        (_, _, Some(row)) if row["pending"] == true => Some("sign_in_pending"),
        (_, _, Some(row)) if row["can_login"] == true => None,
        (_, _, Some(row)) if row["signed_in"] == true => Some("already_signed_in"),
        _ => Some("account_disabled"),
    };
    let names = account_names::Names::now(&door.root);
    let revision = names.map_err(|_| "unavailable")?.revision;
    let methods: Vec<_> = (method(&place.provider).into_iter())
        .map(|id| json!({"id":id,"available":reason.is_none(),"reason":reason}))
        .collect();
    let release = at
        .filter(|_| !place.digest.is_empty())
        .map(|_| json!({"provider_version":place.version,"generation_digest":place.digest}));
    let profile = row
        .filter(|row| row["signed_in"] == true && row["generation"].as_u64() > Some(0))
        .map(|row| {
            json!({"generation":row["generation"],"provider_version":place.version,
            "generation_digest":place.digest,"method":method(&place.provider)})
        });
    Ok(
        json!({"account_id":account,"provider_id":place.provider,"machine_id":machine,
        "registry_revision":revision,"available":reason.is_none(),"reason":reason,"release":release,
        "methods":methods,"native_profile":profile,"session_admission":"enabled"}),
    )
}

async fn act(door: &Door, ask: &Asked) -> Result<Value, Error> {
    let args = &ask.arguments;
    let caller = &door.binding.launch.session_id;
    let operation = ask.operation.as_deref().unwrap_or_default();
    crate::id("operation", operation).map_err(|_| "invalid_operation")?;
    if !door.root.controls(caller).unwrap_or(false) {
        return Err("permission_denied".into());
    }
    match ask.action.as_str() {
        "accounts.revoke"
        | "accounts.login_start"
        | "accounts.promote_native_login"
        | "accounts.transition_plan" => Err("owner_only_preference".into()),
        "accounts.update" => update(door, operation, args).await,
        "accounts.login_cancel" => {
            only_keys(args, &[])?;
            page::owner(door)?;
            // It names a sign-in that this session started. There is none.
            Err("login_operation_not_found".into())
        }
        "accounts.login_cancel_request" => {
            only_keys(args, &["account_id", "request_id"])?;
            let request = request(args)?;
            page::owner(door)?;
            let place = Place::find(door, account(door, args)?).await?;
            let login = place.request(door, "cancel_login", request).await?;
            // What is over is not asked again, as before.
            if login["status"] != "active" && login["status"] != "unknown" {
                return Ok(login);
            }
            Ok(
                json!({"status":"cancellation_requested","request_id":request,
                "cancel_requested":true}),
            )
        }
        "accounts.reconcile" => {
            only_keys(args, &["account_id"])?;
            page::owner(door)?;
            if args.get("account_id").is_some_and(|id| !id.is_null()) {
                account(door, args)?;
            }
            Err("revocation_operation_missing".into())
        }
        _ => {
            only_keys(args, &[])?;
            page::owner(door)?;
            let mut value = transition();
            value["reconciliation"] = json!("not_admitted");
            Ok(value)
        }
    }
}

/// The changes of the old registry, and what each has beside its type.
const CHANGES: &[(&str, &[&str])] = &[
    ("rename", &["id", "label"]),
    ("set_enabled", &["id", "enabled"]),
    ("set_browser_enabled", &["id", "enabled"]),
    ("create", &["provider_id", "label"]),
    ("set_default", &["provider_id", "id"]),
    ("set_agent_initiated_use", &["id", "value"]),
    ("create_browser_share", &["label"]),
    ("rename_browser_share", &["share_id", "label"]),
    ("delete_browser_share", &["share_id"]),
    ("set_browser_share", &["member", "share_id"]),
];

async fn update(door: &Door, operation: &str, args: &Value) -> Result<Value, Error> {
    only_keys(args, &["expected_revision", "change"])?;
    if !args["expected_revision"].is_u64() {
        return Err(argument("expected_revision must be a number"));
    }
    let change = &args["change"];
    let kind = change["type"].as_str().unwrap_or_default();
    let (_, fields) = (CHANGES.iter().find(|(name, _)| *name == kind))
        .ok_or_else(|| argument("change.type is not a change of an account"))?;
    let all: Vec<_> = ["type"].iter().chain(*fields).copied().collect();
    only_keys(change, &all)?;
    if let Some(missing) = fields.iter().find(|field| change.get(**field).is_none()) {
        return Err(argument(format!("change.{missing} is required")));
    }
    if kind != "rename" && change["enabled"] != false {
        return Err("owner_only_preference".into());
    }
    page::owner(door)?;
    let id = account(door, &json!({"account_id":change["id"]}))?.to_owned();
    if kind == "rename" {
        return rename(door, operation, args, id).await;
    }
    Err(Error {
        code: "deployed_configuration".into(),
        detail: Some("Whether an account and its browser are used stands in the deployed configuration of the new Matrix, so nothing was changed. accounts.control can block an Antigravity account now".into()),
    })
}

async fn rename(door: &Door, operation: &str, args: &Value, id: String) -> Result<Value, Error> {
    let label = text(&args["change"], "label")?.to_owned();
    let expected = args["expected_revision"].as_u64().unwrap_or_default();
    let (operation, digest) = (operation.to_owned(), super::digest(args.clone()));
    let caller = door.binding.launch.session_id.clone();
    let named = door.sources.named(&id).to_owned();
    let root = door.root.clone();
    let done = aside(move || {
        Rename {
            caller: &caller,
            operation: &operation,
            digest: &digest,
            expected,
            account: (&id, &named),
            label: &label,
        }
        .run(&root, page::now())
    });
    match done.await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err("revision_conflict")) => Err(Error {
            code: "revision_conflict".into(),
            detail: Some("nothing was changed; read accounts.list for the present revision".into()),
        }),
        Ok(Err(code)) => Err(code.into()),
        Err(_) => Err(Error {
            code: "unavailable".into(),
            detail: Some("the outcome is not known; check receipts.get with domain accounts and the same operation".into()),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::mcp::{FAMILIES, help::SDK_HEADER};

    #[test]
    fn the_help_declares_every_read_of_an_account() {
        let declared = |op: &str| SDK.contains(&format!("    {}(", op.replace("accounts.", "")));
        for op in READS.iter().filter(|op| op.starts_with("accounts.")) {
            assert!(declared(op), "{op}");
        }
        assert!(declared("list") && declared("usage"));
        assert!(!SDK.contains(SDK_HEADER));
        assert!(FAMILIES.iter().any(|f| f.receipts == Some("promotions")));
    }
}
