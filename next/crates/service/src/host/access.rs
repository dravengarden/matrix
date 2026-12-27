use crate::http::Caller;
use anyhow::{Result, ensure};
use axum::{
    Router,
    body::{Body, HttpBody},
    extract::Request,
    http::header,
    middleware::{self, Next},
};
use futures_util::{StreamExt, stream};
use signin::{SignIn, Who};
use std::time::Duration;

fn caller(who: Who) -> Caller {
    match who {
        Who::Person { subject } => Caller::Person { subject },
        Who::AgentSession { session } => Caller::AgentSession { session },
    }
}

pub(super) fn protect(auth: SignIn, api: Router) -> Router {
    let guard = auth.clone();
    let api = api.layer(middleware::from_fn(move |request: Request, next: Next| {
        let auth = guard.clone();
        async move {
            let method = request.method().clone();
            let headers = request.headers().clone();
            let identity = request.extensions().get::<Caller>().cloned();
            let mut response = next.run(request).await;
            // Preserve the known size of ordinary JSON replies when wrapping the body.
            if let Some(length) = response.body().size_hint().exact() {
                response
                    .headers_mut()
                    .entry(header::CONTENT_LENGTH)
                    .or_insert(length.into());
            }
            let valid = move || {
                auth.identify(&method, &headers)
                    .is_ok_and(|who| Some(&caller(who)) == identity.as_ref())
            };
            response.map(move |body| {
                Body::from_stream(stream::unfold(
                    (body.into_data_stream(), valid),
                    |(mut chunks, valid)| async move {
                        // Check before each chunk and also when the producer is idle.
                        loop {
                            let chunk =
                                tokio::time::timeout(Duration::from_secs(1), chunks.next()).await;
                            if matches!(chunk, Ok(None)) || !valid() {
                                return None;
                            }
                            if let Ok(Some(data)) = chunk {
                                return Some((data, (chunks, valid)));
                            }
                        }
                    },
                ))
            })
        }
    }));
    auth.protect(api, caller).merge(auth.routes())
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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Extension, http::Request as HttpRequest, routing::get};
    use sha2::{Digest, Sha256};
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        time::{SystemTime, UNIX_EPOCH},
    };
    use tower::ServiceExt;

    #[tokio::test]
    async fn revoked_and_signed_out_streams_close_while_idle() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let file = root.join("client");
        fs::write(&file, "fixture")?;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
        let origin = "https://service.invalid";
        let issuer = "https://issuer.invalid";
        let auth = SignIn::open(signin::Config {
            issuer: issuer.into(),
            client_id: "fixture".into(),
            owner: "person".into(),
            public_origin: origin.into(),
            session_seconds: 600,
            state_dir: root.join("auth"),
            client_secret_file: file,
        })?;
        let app = protect(
            auth.clone(),
            Router::new().route(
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
        );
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
                let end = HttpRequest::post(signin::SIGN_OUT)
                    .header("cookie", cookie)
                    .header("origin", origin)
                    .body(Body::empty())?;
                assert_eq!(app.clone().oneshot(end).await?.status(), 204);
            } else {
                let admin = auth.clone();
                assert!(
                    tokio::task::spawn_blocking(move || admin.credentials().revoke("agent"))
                        .await??
                );
            }
            assert!(
                tokio::time::timeout(Duration::from_secs(3), stream.next())
                    .await?
                    .is_none()
            );
        }
        Ok(())
    }
}
