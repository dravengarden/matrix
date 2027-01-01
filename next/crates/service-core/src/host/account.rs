//! One live authority for browser and local administration. No second ledger open.
use super::{Config, Machines, Route, ac, protected};
use crate::{
    account_client::generated::{AccountCommand as Command, AccountHold, AccountView, LoginView},
    http::Caller,
};
use axum::{Extension, Json, Router, http::StatusCode as Code, routing::post};
use machine_link::Gate;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::{
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
};

/// The accounts that the old service could close. The others have no controls.
fn controlled(provider: &str) -> bool {
    matches!(provider, "antigravity" | "claude-code")
}

impl Machines {
    /// Every place of an account with controls.
    fn controlled_places(&self, account: &str) -> Vec<&Route> {
        self.all_routes()
            .filter(|route| {
                route
                    .account
                    .as_ref()
                    .is_some_and(|a| controlled(&a.provider) && a.part_of(&route.scope, account))
            })
            .collect()
    }

    /// Whether the account is closed by [`Self::block_account`] or by a
    /// suspension. `None` without such an account.
    pub fn account_blocked(&self, account: &str) -> anyhow::Result<Option<bool>> {
        let mut blocked = None;
        for route in self.controlled_places(account) {
            let state = (route.authority.state(&route.scope))
                .map_err(|_| anyhow::anyhow!("unavailable"))?;
            let held = (state.holds.iter()).any(|h| h.reason == super::END_WORKERS);
            blocked = Some(blocked == Some(true) || held);
        }
        Ok(blocked)
    }

    /// The old kill switch: closes the account first, and then ends each of
    /// its workers. Only a person opens it again.
    pub fn block_account(&self, account: &str) -> anyhow::Result<()> {
        for route in self.controlled_places(account) {
            (route.authority.hold(&route.scope, super::END_WORKERS))
                .map_err(|_| anyhow::anyhow!("not stored"))?;
            route.service.wake_dispatch();
        }
        Ok(())
    }
}

fn checked(result: Result<ac::Answer, ac::Failed>) -> Result<(), Code> {
    match result {
        Ok(ac::Answer::Done | ac::Answer::Same) => Ok(()),
        Err(ac::Failed::Refused(_)) | Ok(_) => Err(Code::CONFLICT),
        Err(_) => Err(Code::SERVICE_UNAVAILABLE),
    }
}

/// Work of the first service whose outcome nobody knows. Each is shown as a
/// restriction of its session, so a person settles it like any other one.
/// Nothing is sent. The first few are shown, the others follow.
fn earlier(state: &ac::State) -> impl Iterator<Item = (String, &str, &str)> {
    state
        .sessions
        .iter()
        .flat_map(|(session, it)| it.carried.iter().map(move |id| (session, id)))
        .take(64)
        .map(|(session, id)| {
            let name = serde_json::json!([session, id]).to_string();
            let name = format!("earlier-{:x}", Sha256::digest(name));
            (name, session.as_str(), id.as_str())
        })
}

fn earlier_reason(session: &str, id: &str) -> String {
    format!(
        "outcome of earlier work unknown, session {session}, item {id}. A release settles it and sends nothing"
    )
}

impl Route {
    pub(super) fn operate(
        &self,
        who: &str,
        cmd: Command,
        stopped: bool,
        login_command: impl FnOnce(Command) -> anyhow::Result<Option<LoginView>>,
    ) -> Result<AccountView, Code> {
        let a = self.account.as_ref().ok_or(Code::SERVICE_UNAVAILABLE)?;
        if !self.guard.valid() {
            return Err(Code::SERVICE_UNAVAILABLE);
        }
        if matches!(cmd, Command::ReleaseHold(_) | Command::BrakeSeen(_))
            && who
                .strip_prefix("person:")
                .is_none_or(|s| s.trim().is_empty())
            && self.service.person_only_account(&a.provider)
        {
            return Err(Code::FORBIDDEN);
        }
        let auth = &self.authority;
        let key = &self.scope;
        let read = || auth.state(key).map_err(|_| Code::SERVICE_UNAVAILABLE);
        let mut login = None;
        match cmd {
            Command::AccountStatus(_) => {}
            Command::OpenAccount(q) => {
                if protected::covers(&a.provider)
                    && !a.gateway_account()
                    && !(a.fresh()
                        && who == "local"
                        && q.approval == protected::approval(a)
                        && read()?.import_gate.is_none())
                {
                    return Err(Code::FORBIDDEN);
                }
                checked(auth.handover(
                    key,
                    q.number,
                    ac::Step::OwnLogin {
                        approval: q.approval,
                    },
                ))?;
            }
            Command::Logout(_) => {
                login = login_command(cmd).map_err(|_| Code::CONFLICT)?;
            }
            Command::AdoptLogin(_)
            | Command::BeginLogin(_)
            | Command::LoginStatus(_)
            | Command::SubmitLoginCode(_)
            | Command::CancelLogin(_) => {
                login = login_command(cmd).map_err(|_| Code::CONFLICT)?;
            }
            Command::ReleaseHold(q) => {
                let state = read()?;
                if let Some((_, session, id)) = earlier(&state)
                    .find(|(name, s, id)| *name == q.id && earlier_reason(s, id) == q.reason)
                {
                    // Number 0 is the first service. No attempt of this one has it.
                    let report = ac::Report {
                        session: session.into(),
                        id: id.into(),
                        number: 0,
                        what: ac::Reported::Ended,
                    };
                    checked(auth.report(key, report))?;
                } else {
                    let h = state
                        .holds
                        .iter()
                        .find(|h| {
                            h.id.to_string() == q.id
                                && h.reason == q.reason
                                && h.lift != ac::Lift::Login
                        })
                        .ok_or(Code::CONFLICT)?;
                    checked(auth.release(key, h.id, ac::By::Person))?;
                }
            }
            Command::Handover(q) => {
                let step: ac::Step =
                    serde_json::from_str(&q.step).map_err(|_| Code::BAD_REQUEST)?;
                if a.fresh()
                    || matches!(step, ac::Step::OwnLogin { .. })
                    || matches!(&step,ac::Step::Recorded{carried} if !carried.logins.is_empty())
                {
                    return Err(Code::BAD_REQUEST);
                }
                if protected::covers(&a.provider) {
                    if !protected::step(a, &read()?, &step) {
                        return Err(Code::BAD_REQUEST);
                    }
                    // Back only after the close, the stop of the Machine and the
                    // recorded end of every worker. Unclear work stays here.
                    if matches!(step, ac::Step::GivenBack)
                        && (a.admitted
                            || !stopped
                            || self
                                .service
                                .unproven_work()
                                .map_err(|_| Code::SERVICE_UNAVAILABLE)?)
                    {
                        return Err(Code::CONFLICT);
                    }
                }
                checked(auth.handover(key, q.number, step))?;
            }
            Command::BrakeSeen(_) => checked(auth.brake_seen(key, ac::By::Person))?,
        }
        let state = read()?;
        let open: Vec<_> = earlier(&state)
            .map(|(id, session, item)| AccountHold {
                id,
                reason: earlier_reason(session, item),
                releasable: true,
                group: None,
            })
            .collect();
        let operator = who == "local" && protected::covers(&a.provider);
        Ok(AccountView {
            handover: operator.then_some(state.handover),
            import_gate: state.import_gate.filter(|_| operator).map(|gate| {
                match gate {
                    ac::ImportGate::Prepared => "prepared",
                    ac::ImportGate::Open => "open",
                    ac::ImportGate::Sealed => "sealed",
                }
                .into()
            }),
            login,
            owner: match state.owner {
                ac::Owner::Unknown => "unknown",
                ac::Owner::Moving => "moving",
                ac::Owner::Old => "old",
                ac::Owner::New => "new",
            }
            .into(),
            login_confirmed: state
                .logins
                .get(&a.place.machine)
                .is_some_and(|l| a.holds_login(l)),
            brake_unseen: state.brake_unseen,
            holds: state
                .holds
                .into_iter()
                .map(|h| AccountHold {
                    id: h.id.to_string(),
                    reason: h.reason,
                    releasable: h.lift != ac::Lift::Login,
                    group: h.group,
                })
                .chain(self.service.workspace_hold().map(|reason| AccountHold {
                    id: "workspace".into(),
                    reason,
                    releasable: false,
                    group: None,
                }))
                .chain(open)
                .collect(),
        })
    }
    fn apply_now(&self, machines: &Machines, who: &str, cmd: Command) -> Result<AccountView, Code> {
        let stopped = machines.stopped(&self.machine);
        self.operate(who, cmd, stopped, |cmd| machines.login(self, cmd, who))
    }

    async fn apply(
        self,
        machines: Arc<Machines>,
        who: String,
        cmd: Command,
    ) -> Result<AccountView, Code> {
        tokio::task::spawn_blocking(move || self.apply_now(&machines, &who, cmd))
            .await
            .map_err(|_| Code::SERVICE_UNAVAILABLE)?
    }
}

// The sign-in directory is checked private at startup. Only its owner can
// administer the running service locally. Never forward HTTP credentials.
async fn local(
    mut stream: UnixStream,
    route: Route,
    machines: Arc<Machines>,
) -> anyhow::Result<()> {
    let mut data = Vec::new();
    (&mut stream).take(65537).read_to_end(&mut data).await?;
    anyhow::ensure!(data.len() <= 65536, "request too large");
    match route
        .apply(
            machines,
            "local".into(),
            serde_json::from_slice(&data).map_err(|_| anyhow::anyhow!("invalid request"))?,
        )
        .await
    {
        Ok(reply) => stream.write_all(&serde_json::to_vec(&reply)?).await?,
        Err(Code::FORBIDDEN) => {
            stream
                .write_all(crate::account_client::PERSON_REQUIRED)
                .await?
        }
        Err(_) => {}
    }
    Ok(())
}

// Starts name a configured place. Later reads and cancellation still use
// the account URL, including after reload. Trust only the recorded binding.
fn login_route(
    route: Route,
    machines: &Machines,
    cmd: &Command,
    headers: &axum::http::HeaderMap,
) -> Result<(Route, Option<String>), Code> {
    if let Some(machine) = headers.get("x-matrix-login-machine")
        && machine.as_bytes() != route.machine.as_bytes()
    {
        return Err(Code::FORBIDDEN);
    }
    let Some(login) = route.login().filter(|l| l.codex_place()) else {
        return Ok((route, None));
    };
    if login.stands_for() != Some(&route.scope) {
        if matches!(
            cmd,
            Command::BeginLogin(_) | Command::LoginStatus(_) | Command::CancelLogin(_)
        ) && !(matches!(cmd, Command::BeginLogin(_))
            && headers.contains_key("x-matrix-login-machine")
            && headers.contains_key("x-matrix-provider-digest"))
        {
            return Err(Code::FORBIDDEN);
        }
        return Ok((route, None));
    }
    let Some(machine) = login
        .sign_in_machine(cmd)
        .map_err(|_| Code::SERVICE_UNAVAILABLE)?
    else {
        return Ok((route, None));
    };
    let selected = machines
        .login_places(&route.scope)
        .find(|r| r.machine == machine)
        .cloned();
    // Only status and cancellation reach this lookup. The account can
    // show a retired place's receipt, still labelled with its original name.
    Ok((selected.unwrap_or(route), Some(machine)))
}

fn login_headers(
    route: &Route,
    machines: &Machines,
    view: &AccountView,
    recorded: Option<&str>,
) -> axum::http::HeaderMap {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    if let Some(receipt) = &view.login
        && let Some(login) = route.login().filter(|l| l.codex_place())
    {
        if let Ok(value) = recorded.unwrap_or(&route.machine).parse() {
            headers.insert("x-matrix-login-machine", value);
        }
        if receipt.state == "completed"
            && let Some(scope) = login.stands_for()
        {
            let names = machines
                .login_places(scope)
                .filter(|r| r.login().is_some_and(|l| l.confirmed(receipt.generation)))
                .map(|r| r.machine.as_str())
                .collect::<Vec<_>>()
                .join(",");
            if let Ok(value) = names.parse() {
                headers.insert("x-matrix-login-confirmed", value);
            }
        }
    }
    headers
}

pub(super) fn routes(
    cfg: &Config,
    machines: Arc<Machines>,
    route: Route,
) -> anyhow::Result<Router> {
    let main = cfg.scope == route.scope;
    // Every account has its own name here. The first one keeps its old path.
    let named = format!("/v1/account/{}", route.scope);
    if route.account.is_some() {
        let dir = &cfg.signin.state_dir;
        let uid = dir.metadata()?.uid();
        let path = dir.join(if main {
            "account.sock".into()
        } else {
            format!("account-{}.sock", route.scope)
        });
        if let Ok(meta) = path.symlink_metadata() {
            anyhow::ensure!(
                meta.file_type().is_socket()
                    && meta.uid() == uid
                    && matches!(std::os::unix::net::UnixStream::connect(&path),Err(e) if e.kind()==std::io::ErrorKind::ConnectionRefused),
                "account socket occupied"
            );
            fs::remove_file(&path)?;
        }
        let local_socket = UnixListener::bind(&path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        let operator = route.clone();
        let peers = machines.clone();
        let mut stop = operator.guard.stop.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop.changed() => return,
                    accepted = local_socket.accept() => {
                        let Ok((stream, _)) = accepted else { return };
                        if stream.peer_cred().is_ok_and(|c| c.uid() == uid) {
                            let request = local(stream, operator.clone(),peers.clone());
                            let _ = tokio::time::timeout(Duration::from_secs(5), request).await;
                        }
                    }
                }
            }
        });
    }
    let session_login = cfg.offers().session_login;
    let show_login = cfg.settings_providers && cfg.settings_login;
    let owner = format!("person:{}", cfg.signin.owner);
    let handler = post(
        move |Extension(caller): Extension<Caller>,
              headers: axum::http::HeaderMap,
              body: axum::body::Bytes| async move {
            let (who, cmd) = person_command(caller, &body)?;
            let target = headers.get("x-matrix-account");
            let fresh = route.account.as_ref().is_some_and(|a| a.fresh());
            if fresh
                && (who != owner
                    || (matches!(
                        cmd,
                        Command::BeginLogin(_)
                            | Command::LoginStatus(_)
                            | Command::SubmitLoginCode(_)
                            | Command::CancelLogin(_)
                    ) && (!headers.contains_key("x-matrix-provider-digest")
                        || (matches!(cmd, Command::BeginLogin(_))
                            && !headers.contains_key("x-matrix-login-machine")))))
            {
                return Err(Code::FORBIDDEN);
            }
            if let Some(digest) = headers.get("x-matrix-provider-digest") {
                let account = route.account.as_ref().ok_or(Code::FORBIDDEN)?;
                if !session_login
                    || target.is_none()
                    || digest.as_bytes() != account.provider_generation_digest.as_bytes()
                    || (!fresh
                        && !matches!(account.provider.as_str(), "codex" | "antigravity" | "grok"))
                    || (account.provider == "grok" && matches!(cmd, Command::SubmitLoginCode(_)))
                    || !matches!(
                        cmd,
                        Command::BeginLogin(_)
                            | Command::LoginStatus(_)
                            | Command::CancelLogin(_)
                            | Command::SubmitLoginCode(_)
                    )
                {
                    return Err(Code::FORBIDDEN);
                }
            }
            if target.is_some_and(|label| label.as_bytes() != route.scope.as_bytes())
                || (matches!(cmd, Command::Logout(_)) && target.is_none())
                || (target.is_some() && !show_login && !matches!(cmd, Command::Logout(_)))
            {
                return Err(Code::FORBIDDEN);
            }
            let scoped = target.is_some();
            // The route lookup and the delivery receipts read durable state too.
            tokio::task::spawn_blocking(move || {
                let (route, recorded) = login_route(route, &machines, &cmd, &headers)?;
                // List and event snapshots never ask a Machine for an observation.
                let mut view = if headers.contains_key("x-matrix-login-snapshot") {
                    if !headers.contains_key("x-matrix-provider-digest")
                        || !matches!(cmd, Command::LoginStatus(_))
                    {
                        return Err(Code::FORBIDDEN);
                    }
                    route.operate(&who, cmd, false, |cmd| {
                        route
                            .login()
                            .ok_or_else(|| anyhow::anyhow!("unavailable"))?
                            .operate(&route, cmd, &who, false, &|_| false)
                    })?
                } else {
                    route.apply_now(&machines, &who, cmd)?
                };
                if scoped {
                    view.holds.clear();
                }
                Ok((
                    login_headers(&route, &machines, &view, recorded.as_deref()),
                    Json(view),
                ))
            })
            .await
            .map_err(|_| Code::SERVICE_UNAVAILABLE)?
        },
    );
    let mut router = Router::new().route(&named, handler.clone());
    if main {
        router = router.route("/v1/account", handler);
    }
    Ok(router)
}

fn person_command(caller: Caller, body: &[u8]) -> Result<(String, Command), Code> {
    let Caller::Person { subject } = caller else {
        return Err(Code::FORBIDDEN);
    };
    if body.len() > 65536 {
        return Err(Code::BAD_REQUEST);
    }
    let cmd = serde_json::from_slice(body).map_err(|_| Code::BAD_REQUEST)?;
    Ok((format!("person:{subject}"), cmd))
}

#[test]
fn login_requires_a_person_and_has_no_manual_confirmation() {
    for body in [
        r#"{"tag":"release","id":"1","reason":"hold"}"#,
        r#"{"tag":"adopt","account_id":"fixture","generation":1,"request_id":"a"}"#,
        r#"{"tag":"begin_login","operation":"a"}"#,
        r#"{"tag":"login_status"}"#,
        r#"{"tag":"cancel_login","request_id":"a"}"#,
        r#"{"tag":"submit_login_code","request_id":"a","code":"private"}"#,
    ] {
        assert!(matches!(
            person_command(
                Caller::AgentSession {
                    session: "n-a".into()
                },
                body.as_bytes()
            ),
            Err(Code::FORBIDDEN)
        ));
        assert!(
            person_command(
                Caller::Person {
                    subject: "owner".into()
                },
                body.as_bytes()
            )
            .is_ok()
        );
    }
    assert!(
        person_command(
            Caller::Person {
                subject: "owner".into()
            },
            br#"{"tag":"login","generation":1}"#
        )
        .is_err()
    );
}
