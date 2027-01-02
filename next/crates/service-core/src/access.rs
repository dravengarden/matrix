use crate::{http::Caller, join::Joined};
use anyhow::{Result, ensure};
use axum::{
    Router,
    body::{Body, HttpBody},
    extract::Request,
    http::header,
    middleware::{self, Next},
};
use futures_util::StreamExt;
use ledger::Journal;
use signin::{SignIn, Who};
use std::{sync::Arc, time::Duration};

fn caller(who: Who) -> Caller {
    match who {
        Who::Person { subject } => Caller::Person { subject },
        Who::AgentSession { session } => Caller::AgentSession { session },
    }
}

// An upgraded socket outlives the HTTP response. Its handler must keep
// this extension and race the socket against revoked(), just like a body.
#[derive(Clone)]
pub struct Access(pub Arc<dyn Fn() -> bool + Send + Sync>);
impl Access {
    pub async fn revoked(self) {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let check = self.0.clone();
            if !matches!(tokio::task::spawn_blocking(move || check()).await, Ok(true)) {
                return;
            }
        }
    }
}

/// `left` runs after each completed sign-out.
pub fn protect(
    auth: SignIn,
    api: Router,
    left: impl Fn() + Clone + Send + Sync + 'static,
) -> Router {
    let on_loss = left.clone();
    let doors = auth
        .routes()
        .layer(middleware::from_fn(move |request: Request, next: Next| {
            let left = (request.uri().path() == signin::SIGN_OUT).then(|| left.clone());
            async move {
                let response = next.run(request).await;
                if let Some(left) = left
                    && response.status().is_success()
                {
                    left();
                }
                response
            }
        }));
    let guard = auth.clone();
    let api = api.layer(middleware::from_fn(
        move |mut request: Request, next: Next| {
            let auth = guard.clone();
            let on_loss = on_loss.clone();
            async move {
                let method = request.method().clone();
                let headers = request.headers().clone();
                let identity = request.extensions().get::<Caller>().cloned();
                let person = matches!(identity, Some(Caller::Person { .. }));
                if person && method == axum::http::Method::POST {
                    let check = auth
                        .browser_check(&headers)
                        .unwrap_or_else(|_| Arc::new(|| false));
                    request.extensions_mut().insert(crate::http::Browser(check));
                }
                let access = Access(Arc::new(move || {
                    let valid = auth
                        .identify(&method, &headers)
                        .is_ok_and(|who| Some(&caller(who)) == identity.as_ref());
                    if person && !valid {
                        on_loss();
                    }
                    valid
                }));
                request.extensions_mut().insert(access.clone());
                let mut response = next.run(request).await;
                if response.status().is_informational() {
                    return response;
                }
                if let Some(length) = response.body().size_hint().exact() {
                    response
                        .headers_mut()
                        .entry(header::CONTENT_LENGTH)
                        .or_insert(length.into());
                }
                response.map(move |body| {
                    let idle = access.clone().revoked();
                    Body::from_stream(
                        body.into_data_stream()
                            .take_while(move |_| std::future::ready((access.0)()))
                            .take_until(idle),
                    )
                })
            }
        },
    ));
    auth.protect(api, caller).merge(doors)
}

pub async fn credential(config: signin::Config, issue: bool, kind: &str, name: &str) -> Result<()> {
    ensure!(crate::id("name", name).is_ok(), "invalid credential name");
    let key = match kind {
        "host" => format!("host:{name}"),
        "session" if !name.starts_with("host:") => name.to_owned(),
        _ => anyhow::bail!("expected host or session, host: is reserved"),
    };
    ensure!(crate::id("name", &key).is_ok(), "credential name too long");
    tokio::task::spawn_blocking(move || -> Result<()> {
        let auth = SignIn::open(config)?;
        if issue {
            let secret = auth.credentials().issue(&key)?;
            println!("{}", secret.expose());
        } else {
            auth.credentials().revoke(&key)?;
        }
        Ok(())
    })
    .await?
}

// Called under the sign-out lock, even on a partial revocation. Never
// leave a send open just because notification cleanup later fails.
pub fn end_browsers(service: &Joined, journal: &Journal) -> bool {
    service.person_left();
    clear_push(journal)
}

pub fn clear_push(journal: &Journal) -> bool {
    journal
        .write_with(|tx| {
            if tx.table_exists(None, "push_devices")? {
                tx.execute_batch(
                    "DELETE FROM push_queue; DELETE FROM push_devices; DELETE FROM push_choices;",
                )?;
            }
            Ok(())
        })
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::ws::WebSocketUpgrade;
    use axum::{Extension, http::Request as HttpRequest, routing::get};
    use futures_util::stream;
    use sha2::{Digest, Sha256};
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        time::{SystemTime, UNIX_EPOCH},
    };
    use tokio_tungstenite::{connect_async, tungstenite::client::IntoClientRequest};
    use tower::ServiceExt;

    // The peer and the store are real. Advance only the idle poll timer,
    // inside the original deadline, after the credential change commits.
    async fn idle_tick() {
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::time::resume();
    }

    #[tokio::test]
    async fn revoked_and_signed_out_streams_close_while_idle() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let file = root.join("client");
        fs::write(&file, include_bytes!("../../signin/testdata/client.json"))?;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
        let origin = "https://service.invalid";
        let issuer = "https://issuer.test/oauth2/v4";
        let auth = SignIn::open(signin::Config {
            issuer: issuer.into(),
            client_id: "AQEBAQEBAQEBAQEBAQEBAQ".into(),
            registration: signin::Registration::V4 {
                account_epoch: 5,
                key_generation: 3,
                capability_generation: 2,
            },
            owner: "person".into(),
            public_origin: origin.into(),
            session_seconds: 600,
            state_dir: root.join("auth"),
            client_secret_file: file,
        })?;
        let db = ledger::Journal::create(&root.join("db"), &root.join("stamp"))?;
        let reads = crate::join::Joined::new(db, Arc::default(), "fixture".into());
        let left = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = left.clone();
        let app = protect(
            auth.clone(),
            Router::new()
                .merge(reads.clone().read_routes())
                .route(
                    "/socket",
                    get(
                        |Extension(access): Extension<Access>, ws: WebSocketUpgrade| async move {
                            ws.on_upgrade(move |mut socket| async move {
                                tokio::select! {
                                    _=access.revoked()=>{},
                                    _=socket.recv()=>{},
                                }
                            })
                        },
                    ),
                )
                .route(
                    "/events",
                    get(|Extension(id): Extension<Caller>| async move {
                        let name = match id {
                            Caller::Person { subject } => subject,
                            Caller::AgentSession { session } => session,
                        };
                        Body::from_stream(
                            stream::iter([Ok::<_, std::io::Error>(name)]).chain(stream::pending()),
                        )
                    }),
                ),
            move || {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            },
        );
        let ended = || left.load(std::sync::atomic::Ordering::SeqCst);
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let addr = listener.local_addr()?;
        let router = app.clone();
        let server = tokio::spawn(async move { axum::serve(listener, router).await });
        let admin = auth.clone();
        let agent =
            tokio::task::spawn_blocking(move || admin.credentials().issue("agent")).await??;
        // Synthetic browser session in the library's on-disk format. No issuer contact.
        let expires = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() + 300;
        fs::write(
            root.join("auth/persons")
                .join(format!("{:x}", Sha256::digest(b"synthetic"))),
            serde_json::json!({"issuer":issuer,"subject":"person","expires":expires}).to_string(),
        )?;
        let cookie = "__Host-session=synthetic";
        for (name, header, value) in [
            ("person", "cookie", cookie.to_owned()),
            (
                "agent",
                "authorization",
                format!("Bearer {}", agent.expose()),
            ),
        ] {
            let mut socket_request = format!("ws://{addr}/socket").into_client_request()?;
            socket_request.headers_mut().insert(header, value.parse()?);
            socket_request
                .headers_mut()
                .insert("host", "service.invalid".parse()?);
            socket_request
                .headers_mut()
                .insert("origin", origin.parse()?);
            let (mut socket, _) = connect_async(socket_request).await?;
            let req = HttpRequest::get("/events")
                .header(header, value)
                .body(Body::empty())?;
            let mut stream = app
                .clone()
                .oneshot(req)
                .await?
                .into_body()
                .into_data_stream();
            assert_eq!(stream.next().await.unwrap()?, name);
            if name == "person" {
                let watch = HttpRequest::post("/v1/watch")
                    .header("cookie", cookie)
                    .header("origin", origin)
                    .body(Body::empty())?;
                let response = app.clone().oneshot(watch).await?;
                assert_eq!(response.status(), 200);
                let mut lines = response.into_body().into_data_stream();
                assert_eq!(lines.next().await.unwrap()?, "{}\n");
                let foreign = HttpRequest::post(signin::SIGN_OUT)
                    .header("cookie", cookie)
                    .body(Body::empty())?;
                assert!(!app.clone().oneshot(foreign).await?.status().is_success());
                assert_eq!(ended(), 0);
                let end = HttpRequest::post(signin::SIGN_OUT)
                    .header("cookie", cookie)
                    .header("origin", origin)
                    .body(Body::empty())?;
                assert_eq!(app.clone().oneshot(end).await?.status(), 204);
                assert_eq!(ended(), 1, "what waited is not sent for them");
                assert!(
                    tokio::time::timeout(Duration::from_secs(3), async {
                        idle_tick().await;
                        lines.next().await
                    })
                    .await?
                    .is_none()
                );
            } else {
                let admin = auth.clone();
                assert!(
                    tokio::task::spawn_blocking(move || admin.credentials().revoke("agent"))
                        .await??
                );
            }
            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(3), async {
                    if name == "agent" {
                        idle_tick().await;
                    }
                    socket.next().await
                })
                .await?,
                None | Some(Err(_)) | Some(Ok(tokio_tungstenite::tungstenite::Message::Close(_)))
            ));
            assert!(
                tokio::time::timeout(Duration::from_secs(3), stream.next())
                    .await?
                    .is_none()
            );
        }
        server.abort();
        Ok(())
    }
}
