//! The Machine browser of an account, taken over from the old service
//! (docs/machine-browser.md): the same paths, answers, times and rules. A
//! person opens and uses it. A session of that person may open, send on and
//! stop it through `control.apply`, as before, and never sees the picture. The
//! service passes picture and input on without looking at them, and keeps and
//! prints nothing about it.
mod kept;

use super::{
    Config,
    access::Access,
    machine::{
        Machines,
        browser::{Held, random},
    },
    now,
};
use crate::http::Caller;
use axum::{
    Extension, Json, Router,
    extract::{
        Path, Query, State as Shared,
        ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use clock::timeout;
use futures_util::StreamExt;
use kept::{Kept, Profile};
use machine_link::Connection;
use machine_wire::{
    BrowserNetwork, ProviderAccountId, Reason,
    browser::{
        Command, InstanceRef, LEASE_EXPIRY_MS, MAX_FRAME_BYTES, PolicyVariant, Purpose,
        STREAM_PATH, STREAM_TOKEN_HEADER, State, StateEvent, Viewport, valid_url,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};
use tokio::sync::watch;

const PROTOCOL: &str = "cowboy-browser-v1";
const SIGN_IN_AGAIN: u16 = 4001;
const OPEN: Duration = Duration::from_secs(150);
const COMMAND: Duration = Duration::from_secs(20);
const HIBERNATE: Duration = Duration::from_secs(45);
const RESET: Duration = Duration::from_secs(60);
const QUERY: Duration = Duration::from_secs(5);
const PAIRING: Duration = Duration::from_secs(15);
const FRAME: Duration = Duration::from_secs(10);
const HEARTBEAT: Duration = Duration::from_secs(25);
const CLOSE: Duration = Duration::from_secs(2);

fn instance_id(owner: &str, machine: &str, account: &ProviderAccountId) -> String {
    let text = format!("{}:{}:{}", owner, account.as_str(), machine);
    format!("b-{:x}", Sha256::digest(text))[..26].to_owned()
}

pub(super) fn verify_instance(
    machines: &Machines,
    owner: &str,
    machine: &str,
    account: &ProviderAccountId,
    event: &StateEvent,
) -> Result<(), Refused> {
    if &event.instance.account_id != account
        || event.instance.instance_id != instance_id(owner, machine, account)
    {
        return Err("browser_instance_changed");
    }
    if machines.browser_ready(machine)?.network != Some(BrowserNetwork::Ipv4OnlyV1)
        && event.network != Some(BrowserNetwork::Ipv4OnlyV1)
    {
        return Err("browser_host_requirements");
    }
    Ok(())
}

struct Place {
    scope: String,
    subscription: bool,
    machine: String,
    account: ProviderAccountId,
    /// The sites of the vendor with a Machine floor stay closed there.
    guarded: bool,
}
struct Door {
    machines: Arc<Machines>,
    places: BTreeMap<String, Place>,
    kept: Kept,
    owner: String,
    stop: watch::Receiver<bool>,
}
type Refused = &'static str;

pub(super) fn routes(
    cfg: &Config,
    machines: Arc<Machines>,
    stop: watch::Receiver<bool>,
) -> anyhow::Result<(Router, Router)> {
    let kept = Kept::read(cfg)?;
    if cfg.machine_browsers.is_empty() && kept.left(&configured(cfg)).is_empty() {
        return Ok((Router::new(), Router::new()));
    }
    let places = cfg
        .browser_accounts()
        .filter(|(_, _, account)| !account.is_default())
        .map(|(scope, machine, account)| {
            let configured = if scope == cfg.scope {
                cfg.account.as_ref()
            } else {
                cfg.accounts.get(scope)
            };
            let subscription = configured.is_some_and(|a| a.fresh());
            let place = Place {
                scope: scope.into(),
                subscription,
                machine: machine.to_owned(),
                account: account.clone(),
                // The browser of a subscription opens its own vendor's sites,
                // after the network check of the account's Machine.
                guarded: !subscription && !cfg.floors.get(machine).is_some_and(|f| f.anthropic),
            };
            (scope.to_owned(), place)
        })
        .collect();
    let door = Arc::new(Door {
        machines,
        places,
        kept,
        owner: cfg.signin.owner.clone(),
        stop,
    });
    let person = Router::new()
        .route("/v1/machine-browser/index", get(index))
        .route("/v1/machine-browser/left", get(left))
        .route("/v1/machine-browser/left/reset", post(reset_left))
        .route("/v1/machine-browser/{account}", get(read))
        .route("/v1/machine-browser/{account}/stream", get(stream))
        .route("/v1/machine-browser/{account}/{action}", post(act))
        .with_state(door.clone());
    // The Machine shows the token of one attachment, never a credential.
    let machine = Router::new()
        .route(STREAM_PATH, get(machine_stream))
        .with_state(door);
    Ok((person, machine))
}

fn configured(cfg: &Config) -> BTreeSet<(String, String)> {
    cfg.browser_accounts()
        .map(|(_, machine, account)| (machine.to_owned(), account.as_str().to_owned()))
        .collect()
}
/// Whether a profile of an account that has left the configuration remains.
pub(super) fn left_behind(cfg: &Config) -> bool {
    Kept::read(cfg).is_ok_and(|kept| !kept.left(&configured(cfg)).is_empty())
}

fn refuse(code: Refused) -> Response {
    let status = match code {
        "unavailable" | "browser_list_unavailable" => StatusCode::SERVICE_UNAVAILABLE,
        "human_required" => StatusCode::FORBIDDEN,
        "account_unavailable" | "browser_not_placed" => StatusCode::NOT_FOUND,
        "invalid_argument" | "invalid_viewport" => StatusCode::BAD_REQUEST,
        _ => StatusCode::CONFLICT,
    };
    (status, Json(json!({"error":{"code":code}}))).into_response()
}
fn respond(result: Result<Value, Refused>) -> Response {
    match result {
        Ok(value) => ([(header::CACHE_CONTROL, "no-store")], Json(value)).into_response(),
        Err(code) => refuse(code),
    }
}

/// The state as the page asked for it, under the name it uses.
fn present(event: &StateEvent, shown: &str) -> Value {
    let mut value = json!(event);
    value["instance"]["account_id"] = json!(shown);
    value
}

impl Door {
    fn person(&self, caller: &Caller) -> Result<(), Refused> {
        match caller {
            Caller::Person { subject } if *subject == self.owner => Ok(()),
            Caller::Person { .. } => Err("account_unavailable"),
            _ => Err("human_required"),
        }
    }

    fn place(&self, caller: &Caller, account: &str) -> Result<&Place, Refused> {
        self.person(caller)?;
        // The page calls an account "bound-" and its scope.
        self.places
            .get(account.strip_prefix("bound-").unwrap_or(account))
            .ok_or("account_unavailable")
    }

    fn instance_id(&self, place: &Place) -> String {
        instance_id(&self.owner, &place.machine, &place.account)
    }

    fn variant(&self, place: &Place) -> Result<Option<PolicyVariant>, Refused> {
        if place.subscription {
            let (route, _) = self
                .machines
                .subscription(&place.account)
                .ok_or("account_unavailable")?;
            self.machines.link(&route.machine).floor_reader()(machine_link::Vendor::Anthropic)
                .map_err(|_| "browser_host_requirements")?;
        }
        let capability = self.machines.browser_ready(&place.machine)?;
        match (place.guarded, capability.guarded_policy) {
            (false, _) => Ok(None),
            (true, Some(true)) => Ok(Some(PolicyVariant::Guarded)),
            (true, _) => Err("browser_destination_guard_unavailable"),
        }
    }

    /// A running browser counts only with the network rule it was asked for.
    fn verified(&self, place: &Place, event: &StateEvent) -> Result<(), Refused> {
        if !event.state.running() {
            return Ok(());
        }
        verify_instance(
            &self.machines,
            &self.owner,
            &place.machine,
            &place.account,
            event,
        )?;
        let variant = self.variant(place)?;
        if variant.is_some() && event.policy_variant != variant {
            return Err("browser_destination_guard_unavailable");
        }
        Ok(())
    }

    fn result(&self, place: &Place, shown: &str, event: &StateEvent) -> Value {
        json!({"machine_id":place.machine,"state":present(event, shown),"browser_identity":"own"})
    }

    /// The name of a browser in the addresses of the page, which knows only
    /// the form of a UUID there. It is no name of the Machine.
    fn shown_id(&self, scope: &str) -> String {
        let text = format!("browser-index:{}:{scope}", self.owner);
        let hex = format!("{:x}", Sha256::digest(text));
        let (a, b, c, d, e) = (
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..32],
        );
        format!("{a}-{b}-{c}-{d}-{e}")
    }

    /// Every account with a browser, as last heard. No Machine is asked. One
    /// that never opened has no Machine yet, as in the old list.
    fn index(&self) -> Value {
        let rows: Vec<_> = self
            .places
            .iter()
            .map(|(scope, place)| {
                let (machine, account) = (place.machine.as_str(), place.account.as_str());
                let seen = self.machines.browser_seen(machine, account);
                let used = seen.is_some() || self.kept.has(machine, account);
                let machines = if used {
                    json!([{"machine_id": machine, "guarded": place.guarded}])
                } else {
                    json!([])
                };
                json!({"id": self.shown_id(scope), "account": format!("bound-{scope}"),
                    "machines": machines, "state": seen.map(|s| s.state)})
            })
            .collect();
        json!({ "browsers": rows })
    }

    async fn read(&self, place: &Place, shown: &str) -> Value {
        let mut seen = self
            .machines
            .browser_seen(&place.machine, place.account.as_str());
        if !seen.as_ref().is_some_and(|s| s.state.running())
            && self.machines.browser_ready(&place.machine).is_ok()
        {
            let query = Command::Query {
                account_id: place.account.clone(),
            };
            if let Some(event) = self
                .machines
                .browser_command(&place.machine, None, query, QUERY)
                .await
            {
                self.machines.browser_answered(&place.machine, &event);
                seen = Some(event);
            }
        }
        let ready = self.variant(place).map(|_| ());
        let admission = ready
            .and_then(|()| seen.as_ref().map_or(Ok(()), |s| self.verified(place, s)))
            .err();
        let kept = seen
            .as_ref()
            .filter(|s| s.profile_revision.is_some() || !s.instance.instance_id.is_empty());
        let placements: Vec<_> = kept
            .map(|s| {
                json!({"account_id":shown,"machine_id":place.machine,"last_open_ms":0,
                    "instance_id":self.instance_id(place),"profile_revision":s.profile_revision.unwrap_or(0)})
            })
            .into_iter()
            .collect();
        let capable: Vec<_> = (ready.is_ok())
            .then(|| json!({"machine_id":place.machine}))
            .into_iter()
            .collect();
        json!({"machine_id":seen.as_ref().map(|_| &place.machine),
            "state":seen.as_ref().map(|s| present(s, shown)),
            "placements":placements,"admission":admission,"choose_machine":false,
            "capable_machines":capable,"pinned":place.subscription,"pinned_machine":place.subscription.then_some(&place.machine),
            "guarded_machines":if place.guarded {vec![&place.machine]} else {vec![]},
            "share":null,"browser_identity":"own","restricted_placements":[],
            "navigate_identity_fenced":true})
    }

    async fn open(&self, place: &Place, viewport: Viewport) -> Result<StateEvent, Refused> {
        if !viewport.valid() {
            return Err("invalid_viewport");
        }
        if let Some(seen) = self
            .machines
            .browser_seen(&place.machine, place.account.as_str())
        {
            self.verified(place, &seen)?;
        }
        let command = Command::Open {
            account_id: place.account.clone(),
            instance_id: self.instance_id(place),
            purpose: Purpose::Tab,
            viewport,
            network: Some(BrowserNetwork::Ipv4OnlyV1),
            policy_variant: self.variant(place)?,
        };
        self.remember(place)?;
        let event = self
            .machines
            .browser_command(&place.machine, None, command, OPEN)
            .await
            .ok_or("browser_open_failed")?;
        // A reset may have ended in between.
        self.remember(place)?;
        self.verified(place, &event)?;
        Ok(event)
    }

    fn remember(&self, place: &Place) -> Result<(), Refused> {
        let account = place.account.as_str();
        self.kept.add(Profile {
            machine_id: place.machine.clone(),
            account_id: account.to_owned(),
            scope: place.scope.clone(),
        })
    }

    /// True once the Machine says that the profile is gone.
    fn emptied(&self, machine: &str, event: &StateEvent) -> Result<bool, Refused> {
        let done = event.state == State::Hibernated && event.reason == Some(Reason::OwnerRequest);
        if done {
            self.machines.browser_answered(machine, event);
            self.kept
                .remove(machine, event.instance.account_id.as_str())?;
        }
        Ok(done)
    }

    fn left(&self) -> Vec<Profile> {
        let configured = (self.places.values())
            .map(|p| (p.machine.clone(), p.account.as_str().to_owned()))
            .collect();
        self.kept.left(&configured)
    }

    /// Deletes a profile that no account of the configuration can open.
    async fn reset_left(&self, caller: &Caller, text: &str) -> Result<Value, Refused> {
        self.person(caller)?;
        let q: Left = body(text)?;
        let account_id = (self.left().iter())
            .find(|p| p.machine_id == q.machine_id && p.account_id == q.account_id)
            .and_then(|p| serde_json::from_value(json!(p.account_id)).ok())
            .ok_or("browser_not_placed")?;
        let ask = |command, patience| {
            (self.machines).browser_command(&q.machine_id, None, command, patience)
        };
        let query = Command::Query {
            account_id: ProviderAccountId::clone(&account_id),
        };
        let seen = ask(query, QUERY)
            .await
            .ok_or("browser_machine_unavailable")?;
        let command = Command::Reset {
            account_id,
            expected_profile_revision: seen.profile_revision.unwrap_or(0),
        };
        let event = ask(command, RESET).await.ok_or("browser_command_failed")?;
        if !self.emptied(&q.machine_id, &event)? {
            return Err("browser_command_failed");
        }
        Ok(json!({"profiles":self.left()}))
    }

    /// Takes the display and waits until the Machine has confirmed it.
    async fn attach(
        &self,
        place: &Place,
        instance: &InstanceRef,
        viewport: Viewport,
        takeover: bool,
    ) -> Result<(Held, Taken, StateEvent), Refused> {
        let seen = self.machines.browser_named(&place.machine, instance)?;
        self.verified(place, &seen)?;
        let token = random().ok_or("unavailable")?;
        let attachment = format!("att-{}", random().ok_or("unavailable")?);
        let held = self.machines.browser_hold(
            &place.machine,
            instance,
            &attachment,
            token.clone(),
            takeover,
        )?;
        // From here on the display comes back, also when the viewer leaves
        // while the Machine still answers.
        let taken = Taken {
            machines: self.machines.clone(),
            machine: place.machine.clone(),
            instance: instance.clone(),
            attachment: attachment.clone(),
            line: held.line,
        };
        let command = Command::Attach {
            instance: instance.clone(),
            attachment_id: attachment.clone(),
            stream_token: token,
            viewport,
        };
        let answer = self
            .machines
            .browser_command(&place.machine, Some(held.line), command, COMMAND)
            .await;
        let key = place.account.as_str();
        match answer {
            Some(event)
                if event.state == State::Attached
                    && event.instance == *instance
                    && event.network == held.before.network
                    && event.attachment_id.as_ref() == Some(&attachment) =>
            {
                self.machines
                    .browser_confirm(&place.machine, key, &attachment);
                Ok((held, taken, event))
            }
            Some(_) => Err("browser_attach_refused"),
            None => Err("browser_attach_failed"),
        }
    }
}

async fn read(
    Shared(door): Shared<Arc<Door>>,
    Extension(caller): Extension<Caller>,
    Path(account): Path<String>,
) -> Response {
    match door.place(&caller, &account) {
        Ok(place) => respond(Ok(door.read(place, &account).await)),
        Err(code) => refuse(code),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shown {
    account_id: String,
    instance_id: String,
    incarnation: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Opened {
    width: u32,
    height: u32,
    scale: u8,
    machine_id: Option<String>,
    expected_browser: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    machine_id: String,
    instance: Shown,
    url: Option<String>,
    attachment_id: Option<String>,
    expected_browser: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Emptied {
    machine_id: String,
    expected_profile_revision: u64,
    expected_browser: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Left {
    machine_id: String,
    account_id: String,
}

fn body<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, Refused> {
    serde_json::from_str(text).map_err(|_| "invalid_argument")
}
/// Only an account's own browser exists here, no shared one.
fn own(expected: Option<&String>) -> Result<(), Refused> {
    match expected.map(String::as_str) {
        None | Some("own") => Ok(()),
        Some(_) => Err("browser_identity_changed"),
    }
}

async fn index(Shared(door): Shared<Arc<Door>>, Extension(caller): Extension<Caller>) -> Response {
    respond(door.person(&caller).map(|()| door.index()))
}
async fn left(Shared(door): Shared<Arc<Door>>, Extension(caller): Extension<Caller>) -> Response {
    let list = door.person(&caller);
    respond(list.map(|()| json!({"profiles":door.left()})))
}
async fn reset_left(
    Shared(door): Shared<Arc<Door>>,
    Extension(caller): Extension<Caller>,
    text: String,
) -> Response {
    respond(door.reset_left(&caller, &text).await)
}
async fn act(
    Shared(door): Shared<Arc<Door>>,
    Extension(caller): Extension<Caller>,
    Path((account, action)): Path<(String, String)>,
    text: String,
) -> Response {
    if action == "reset" {
        // A lost HTTP client must not abandon the reset or its receipt.
        return respond(
            tasks::spawn(async move { door.act(&caller, &account, &action, &text).await })
                .await
                .unwrap_or(Err("browser_command_failed")),
        );
    }
    respond(door.act(&caller, &account, &action, &text).await)
}
impl Door {
    async fn act(
        &self,
        caller: &Caller,
        account: &str,
        action: &str,
        text: &str,
    ) -> Result<Value, Refused> {
        let place = self.place(caller, account)?;
        let here = |machine: &str| {
            (machine == place.machine)
                .then_some(())
                .ok_or("browser_not_placed")
        };
        match action {
            "open" => {
                let q: Opened = body(text)?;
                q.machine_id.as_deref().map_or(Ok(()), here)?;
                own(q.expected_browser.as_ref())?;
                let viewport = Viewport {
                    width: q.width,
                    height: q.height,
                    scale: q.scale,
                };
                let event = self.open(place, viewport).await?;
                Ok(self.result(place, account, &event))
            }
            "reset" => {
                let q: Emptied = body(text)?;
                here(&q.machine_id)?;
                own(q.expected_browser.as_ref())?;
                let _reset = if place.subscription {
                    Some(
                        self.machines
                            .subscription(&place.account)
                            .ok_or("account_unavailable")?
                            .1
                            .resetting()
                            .map_err(|_| "browser_busy")?,
                    )
                } else {
                    None
                };
                let command = Command::Reset {
                    account_id: place.account.clone(),
                    expected_profile_revision: q.expected_profile_revision,
                };
                let event = self
                    .machines
                    .browser_command(&place.machine, None, command, RESET)
                    .await
                    .ok_or("browser_command_failed")?;
                if event.instance.account_id != place.account {
                    return Err("browser_instance_changed");
                }
                let done = self.emptied(&place.machine, &event)?;
                if place.subscription {
                    if !done {
                        return Err("browser_command_failed");
                    }
                    self.machines
                        .subscription(&place.account)
                        .ok_or("account_unavailable")?
                        .1
                        .reset_confirmed()
                        .map_err(|_| "browser_busy")?;
                }
                Ok(self.result(place, account, &event))
            }
            "navigate" | "snapshot" | "hibernate" => {
                let q: Named = body(text)?;
                here(&q.machine_id)?;
                own(q.expected_browser.as_ref())?;
                let instance = shown(place, account, q.instance)?;
                let seen = self.machines.browser_named(&place.machine, &instance)?;
                // Stopping stays possible, whatever else is wrong.
                if action != "hibernate" {
                    self.verified(place, &seen)?;
                    if !seen.state.running() {
                        return Err("browser_not_running");
                    }
                }
                let (command, patience) = match (action, q.url) {
                    ("navigate", Some(url)) if valid_url(&url) => (
                        Command::Navigate {
                            instance,
                            url,
                            attachment_id: q.attachment_id,
                        },
                        COMMAND,
                    ),
                    ("snapshot", None) => (Command::Snapshot { instance }, HIBERNATE),
                    ("hibernate", None) => (Command::Hibernate { instance }, HIBERNATE),
                    _ => return Err("invalid_argument"),
                };
                let event = self
                    .machines
                    .browser_command(&place.machine, None, command, patience)
                    .await
                    .ok_or("browser_command_failed")?;
                Ok(self.result(place, account, &event))
            }
            _ => Err("invalid_argument"),
        }
    }
}

fn shown(place: &Place, account: &str, shown: Shown) -> Result<InstanceRef, Refused> {
    if shown.account_id != account || shown.instance_id.is_empty() {
        return Err("invalid_argument");
    }
    Ok(InstanceRef {
        account_id: place.account.clone(),
        instance_id: shown.instance_id,
        incarnation: shown.incarnation,
    })
}

async fn machine_stream(
    Shared(door): Shared<Arc<Door>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let token = headers
        .get(STREAM_TOKEN_HEADER)
        .and_then(|v| v.to_str().ok());
    let Some(viewer) = token.and_then(|t| door.machines.browser_paired(t)) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    ws.max_message_size(MAX_FRAME_BYTES)
        .on_upgrade(|socket| async {
            // A viewer that gave up closes it by dropping it.
            let _ = viewer.send(socket);
        })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wanted {
    #[serde(default)]
    takeover: bool,
    machine_id: String,
    instance_id: String,
    incarnation: u64,
    width: u32,
    height: u32,
    scale: u8,
}

async fn stream(
    Shared(door): Shared<Arc<Door>>,
    Extension(caller): Extension<Caller>,
    Extension(access): Extension<Access>,
    Path(account): Path<String>,
    Query(q): Query<Wanted>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let place = match door.place(&caller, &account) {
        Ok(place) if q.machine_id == place.machine => place,
        Ok(_) => return refuse("browser_not_placed"),
        Err(code) => return refuse(code),
    };
    let offered = headers
        .get_all(header::SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| v.split(',').any(|p| p.trim() == PROTOCOL));
    if !offered {
        return StatusCode::UPGRADE_REQUIRED.into_response();
    }
    let viewport = Viewport {
        width: q.width,
        height: q.height,
        scale: q.scale,
    };
    if !viewport.valid() {
        return refuse("invalid_viewport");
    }
    let instance = InstanceRef {
        account_id: place.account.clone(),
        instance_id: q.instance_id,
        incarnation: q.incarnation,
    };
    let (held, taken, event) = match door.attach(place, &instance, viewport, q.takeover).await {
        Ok(attached) => attached,
        Err(code) => return refuse(code),
    };
    let view = View {
        door: door.clone(),
        account,
        taken,
        held,
        first: Some(event),
        access,
    };
    // Dropped without an upgrade, the view gives the display back as well.
    ws.protocols([PROTOCOL])
        .max_message_size(MAX_FRAME_BYTES)
        .on_upgrade(|socket| view.serve(socket))
}

struct View {
    door: Arc<Door>,
    account: String,
    taken: Taken,
    held: Held,
    first: Option<StateEvent>,
    access: Access,
}

/// The display of one browser, held for one viewer until this is dropped.
struct Taken {
    machines: Arc<Machines>,
    machine: String,
    instance: InstanceRef,
    attachment: String,
    line: Connection,
}
impl Drop for Taken {
    fn drop(&mut self) {
        let machines = self.machines.clone();
        machines.browser_release(
            &self.machine,
            self.instance.account_id.as_str(),
            &self.attachment,
        );
        let (machine, line) = (self.machine.clone(), self.line);
        let detach = Command::Detach {
            instance: self.instance.clone(),
            attachment_id: self.attachment.clone(),
        };
        // Another viewer that took over has an attachment of its own.
        if let Ok(here) = tokio::runtime::Handle::try_current() {
            here.spawn(async move {
                let _ = machines
                    .browser_command(&machine, Some(line), detach, QUERY)
                    .await;
            });
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Control {
    Lease,
    Resize { width: u32, height: u32 },
}

enum End {
    Over,
    SignIn,
}

impl View {
    async fn serve(mut self, mut viewer: WebSocket) {
        let revoked = self.access.clone().revoked();
        let mut stop = self.door.stop.clone();
        let end = tokio::select! {
            biased;
            () = revoked => End::SignIn,
            () = said(&mut stop) => End::Over,
            end = self.relay(&mut viewer) => end,
        };
        let close = matches!(end, End::SignIn).then(|| CloseFrame {
            code: SIGN_IN_AGAIN,
            reason: "auth_required".into(),
        });
        let _ = timeout(CLOSE, viewer.send(Message::Close(close))).await;
    }

    async fn relay(&mut self, viewer: &mut WebSocket) -> End {
        let mut cancelled = self.held.cancelled.clone();
        let paired = tokio::select! {
            () = said(&mut cancelled) => return End::Over,
            paired = timeout(PAIRING, &mut self.held.socket) => paired,
        };
        let Ok(Ok(mut machine)) = paired else {
            return End::Over;
        };
        // The person may have left between the two halves.
        let check = self.access.0.clone();
        if !matches!(tasks::blocking(move || check()).await, Ok(true)) {
            return End::SignIn;
        }
        if let Some(first) = self.first.take() {
            let text = json!({"type":"state","state":present(&first, &self.account)});
            if !say(viewer, &text).await {
                return End::Over;
            }
        }
        let mut heartbeat = clock::interval(HEARTBEAT);
        heartbeat.tick().await;
        loop {
            tokio::select! {
                biased;
                () = said(&mut cancelled) => break,
                message = viewer.next() => match message {
                    Some(Ok(Message::Binary(bytes))) if bytes.len() <= MAX_FRAME_BYTES => {
                        if !passed(&mut machine, Message::Binary(bytes)).await {
                            // A frame of input may be stuck in it. No farewell.
                            return End::Over;
                        }
                    }
                    Some(Ok(Message::Text(text))) => {
                        if !self.control(viewer, &text).await {
                            break;
                        }
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    _ => break,
                },
                message = machine.next() => match message {
                    Some(Ok(Message::Binary(bytes))) if bytes.len() <= MAX_FRAME_BYTES => {
                        if !passed(viewer, Message::Binary(bytes)).await {
                            break;
                        }
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    _ => return End::Over,
                },
                _ = heartbeat.tick() => {
                    if !passed(viewer, Message::Ping(Vec::new().into())).await {
                        break;
                    }
                }
            }
        }
        let _ = timeout(CLOSE, machine.send(Message::Close(None))).await;
        End::Over
    }

    /// The only text a viewer sends: it is still there, or its screen turned.
    async fn control(&self, viewer: &mut WebSocket, text: &str) -> bool {
        let machines = &self.door.machines;
        let (instance, attachment_id) =
            (self.taken.instance.clone(), self.taken.attachment.clone());
        match serde_json::from_str(text) {
            Ok(Control::Lease) => {
                let lease = Command::Lease {
                    instance,
                    attachment_id,
                    expires_at_ms: (now() as i64).saturating_add(LEASE_EXPIRY_MS),
                };
                machines
                    .browser_lease(&self.taken.machine, self.held.line, lease)
                    .await
            }
            Ok(Control::Resize { width, height }) => {
                let viewport = Viewport {
                    width,
                    height,
                    scale: 1,
                };
                let resize = Command::Resize {
                    instance,
                    attachment_id,
                    width,
                    height,
                };
                let answer = if viewport.valid() {
                    machines
                        .browser_command(&self.taken.machine, Some(self.held.line), resize, COMMAND)
                        .await
                } else {
                    None
                };
                let text = answer.map_or_else(
                    || json!({"type":"error","code":"resize_failed"}),
                    |event| json!({"type":"state","state":present(&event, &self.account)}),
                );
                say(viewer, &text).await
            }
            Err(_) => false,
        }
    }
}

/// Set, or its sender is gone.
async fn said(flag: &mut watch::Receiver<bool>) {
    let _ = flag.wait_for(|v| *v).await;
}
async fn passed(to: &mut WebSocket, message: Message) -> bool {
    matches!(timeout(FRAME, to.send(message)).await, Ok(Ok(())))
}
async fn say(to: &mut WebSocket, value: &Value) -> bool {
    passed(to, Message::Text(value.to_string().into())).await
}
