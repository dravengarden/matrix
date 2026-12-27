//! One live authority for browser and local administration. No second ledger open.
use super::{Config, Route, ac};
use crate::{
    account_client::generated::{AccountCommand as Command, AccountHold, AccountView},
    http::Caller,
};
use axum::{Extension, Json, Router, http::StatusCode as Code, routing::post};
use machine_link::Gate;
use std::{
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
};

fn checked(result: Result<ac::Answer, ac::Failed>) -> Result<(), Code> {
    match result {
        Ok(ac::Answer::Done | ac::Answer::Same) => Ok(()),
        Err(ac::Failed::Refused(_)) | Ok(_) => Err(Code::CONFLICT),
        Err(_) => Err(Code::SERVICE_UNAVAILABLE),
    }
}

impl Route {
    fn operate(&self, cmd: Command) -> Result<AccountView, Code> {
        let a = self.account.as_ref().ok_or(Code::SERVICE_UNAVAILABLE)?;
        if !self.guard.valid() {
            return Err(Code::SERVICE_UNAVAILABLE);
        }
        let auth = &self.authority;
        let key = &self.scope;
        let read = || auth.state(key).map_err(|_| Code::SERVICE_UNAVAILABLE);
        let admit = || checked(auth.admission(key, Some(a.admitted)));
        match cmd {
            Command::AccountStatus(_) => {}
            Command::OpenAccount(q) => {
                checked(auth.handover(
                    key,
                    q.number,
                    ac::Step::OwnLogin {
                        approval: q.approval,
                    },
                ))?;
            }
            Command::ConfirmLogin(q) => {
                if q.generation != a.login {
                    return Err(Code::CONFLICT);
                }
                checked(auth.logged_in(
                    key,
                    ac::Login {
                        machine: a.place.machine.clone(),
                        generation: q.generation,
                    },
                ))?;
                admit()?;
            }
            Command::ReleaseHold(q) => {
                let state = read()?;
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
            Command::Handover(q) => {
                let step: ac::Step =
                    serde_json::from_str(&q.step).map_err(|_| Code::BAD_REQUEST)?;
                if matches!(step, ac::Step::OwnLogin { .. }) {
                    return Err(Code::BAD_REQUEST);
                }
                checked(auth.handover(key, q.number, step))?;
            }
            Command::BrakeSeen(_) => checked(auth.brake_seen(key, ac::By::Person))?,
        }
        let state = read()?;
        Ok(AccountView {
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
                .is_some_and(|l| l.usable && l.generation == a.login),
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
                .collect(),
        })
    }
    async fn apply(self, cmd: Command) -> Result<AccountView, Code> {
        tokio::task::spawn_blocking(move || self.operate(cmd))
            .await
            .map_err(|_| Code::SERVICE_UNAVAILABLE)?
    }
}

// The sign-in directory is checked private at startup. Only its owner can
// administer the running service locally. Never forward HTTP credentials.
async fn local(mut stream: UnixStream, route: Route) -> anyhow::Result<()> {
    let mut data = Vec::new();
    (&mut stream).take(65537).read_to_end(&mut data).await?;
    anyhow::ensure!(data.len() <= 65536, "request too large");
    if let Ok(reply) = route.apply(serde_json::from_slice(&data)?).await {
        stream.write_all(&serde_json::to_vec(&reply)?).await?;
    }
    Ok(())
}

pub(super) fn routes(cfg: &Config, route: Route) -> anyhow::Result<Router> {
    if route.account.is_some() {
        let dir = &cfg.signin.state_dir;
        let uid = dir.metadata()?.uid();
        let path = dir.join("account.sock");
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
        let mut stop = operator.guard.stop.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop.changed() => return,
                    accepted = local_socket.accept() => {
                        let Ok((stream, _)) = accepted else { return };
                        if stream.peer_cred().is_ok_and(|c| c.uid() == uid) {
                            let request = local(stream, operator.clone());
                            let _ = tokio::time::timeout(Duration::from_secs(5), request).await;
                        }
                    }
                }
            }
        });
    }
    Ok(Router::new().route(
        "/v1/account",
        post(
            move |Extension(caller): Extension<Caller>, Json(cmd): Json<Command>| async move {
                if !matches!(caller, Caller::Person { .. }) {
                    return Err(Code::FORBIDDEN);
                }
                route.apply(cmd).await.map(Json)
            },
        ),
    ))
}
