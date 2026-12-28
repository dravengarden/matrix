//! One browser, one worker lifetime, one Machine lease. Never put shell
//! data through session actions, receipts, replay or the transcript.
use super::{Config, machine::Machines, now};
use crate::{http::Caller, join::Joined};
use axum::{
    Extension, Router,
    extract::{
        Path, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode as Code, header},
    response::{Html, IntoResponse, Response},
    routing::get,
};
use machine_wire::AdapterPayload;
use signin::SignIn;
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::{
    sync::{Semaphore, watch},
    time::{Instant, timeout},
};

struct Host {
    service: Joined,
    peers: Arc<Machines>,
    auth: SignIn,
    owner: String,
    slots: BTreeMap<String, Arc<Semaphore>>,
    stop: watch::Receiver<bool>,
}

pub(super) fn routes(
    cfg: &Config,
    service: Joined,
    peers: Arc<Machines>,
    auth: SignIn,
    stop: watch::Receiver<bool>,
) -> Router {
    if cfg.terminal.is_empty() {
        return Router::new();
    }
    let host = Arc::new(Host {
        service,
        peers,
        auth,
        owner: cfg.signin.owner.clone(),
        stop,
        slots: cfg
            .terminal
            .iter()
            .map(|m| (m.clone(), Arc::new(Semaphore::new(1))))
            .collect(),
    });
    Router::new()
        .route("/v1/terminal", get(page))
        .route("/v1/terminal/{session}", get(connect))
        .with_state(host)
}

fn owner(who: &Caller, expected: &str) -> Result<(), Code> {
    if matches!(who,Caller::Person{subject} if subject==expected) {
        Ok(())
    } else {
        Err(Code::FORBIDDEN)
    }
}

async fn page(
    State(host): State<Arc<Host>>,
    Extension(who): Extension<Caller>,
) -> Result<Response, Code> {
    owner(&who, &host.owner)?;
    let body = include_str!("terminal.html");
    let scripts = super::page::inline_scripts(body);
    let policy = format!(
        "default-src 'none'; connect-src 'self'; script-src{scripts}; \
         style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
    );
    let headers = [
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CONTENT_SECURITY_POLICY, policy.as_str()),
    ];
    Ok((headers, Html(body)).into_response())
}

#[derive(Clone)]
struct Browser {
    host: Arc<Host>,
    who: Caller,
    headers: HeaderMap,
    session: String,
}

#[derive(PartialEq)]
struct Binding {
    machine: String,
    worker: String,
}

impl Browser {
    fn binding(&self) -> Result<Binding, Code> {
        let denied = Code::FORBIDDEN;
        owner(&self.who, &self.host.owner)?;
        self.host.auth.recent_browser(&self.headers)?;
        let service = &self.host.service;
        let machine = service
            .place(self.who.clone(), &self.session, |o| &o.terminal)
            .ok()
            .flatten()
            .ok_or(denied)?
            .machine;
        let worker = service
            .check_worker(&self.who, &self.session)
            .ok()
            .flatten()
            .ok_or(denied)?;
        Ok(Binding { machine, worker })
    }
    async fn check(&self) -> Result<Binding, Code> {
        let browser = self.clone();
        tokio::task::spawn_blocking(move || browser.binding())
            .await
            .map_err(|_| Code::SERVICE_UNAVAILABLE)?
    }
}

async fn connect(
    State(host): State<Arc<Host>>,
    Extension(who): Extension<Caller>,
    Path(session): Path<String>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, Code> {
    owner(&who, &host.owner)?;
    if crate::id("session", &session).is_err() {
        return Err(Code::BAD_REQUEST);
    }
    let browser = Browser {
        host,
        who,
        headers,
        session,
    };
    let binding = Arc::new(browser.check().await?);
    let permit = browser
        .host
        .slots
        .get(&binding.machine)
        .ok_or(Code::FORBIDDEN)?
        .clone()
        .try_acquire_owned()
        .map_err(|_| Code::CONFLICT)?;
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| Code::SERVICE_UNAVAILABLE)?;
    let lease = format!("{:032x}", u128::from_be_bytes(bytes));
    Ok(ws
        .max_message_size(4096)
        .max_frame_size(4096)
        .on_upgrade(move |mut socket| async move {
            let _permit = permit;
            let mut stop = browser.host.stop.clone();
            let mut stream = Stream {
                browser,
                binding,
                lease,
                sequence: 0,
            };
            let explicit = tokio::select! {
                result=stream.serve(&mut socket)=>result==Some(true),
                _=stop.wait_for(|s|*s)=>false,
            };
            let ended = stream.sequence > 0 && stream.exchange(String::new(), true).await.is_some();
            if explicit && ended {
                let _ = timeout(
                    Duration::from_secs(1),
                    socket.send(Message::Text("ended".into())),
                )
                .await;
            }
        }))
}

struct Stream {
    browser: Browser,
    binding: Arc<Binding>,
    lease: String,
    sequence: u64,
}

impl Stream {
    async fn exchange(&mut self, input: String, end: bool) -> Option<String> {
        let b = self.browser.clone();
        let bound = self.binding.clone();
        let sequence = self.sequence;
        let lease = self.lease.clone();
        let expires = now().saturating_add(5000);
        let answer = tokio::task::spawn_blocking(move || {
            let _guard = if end {
                None
            } else {
                Some(b.host.auth.browser_registration().ok()?)
            };
            let expires = if end {
                expires
            } else {
                let deadline = b.host.auth.recent_browser(&b.headers).ok()?;
                if b.binding().ok()? != *bound || *b.host.stop.borrow() {
                    return None;
                }
                expires.min(deadline.saturating_mul(1000))
            };
            let payload = AdapterPayload::Terminal {
                lease,
                sequence,
                input,
                end,
                expires,
            };
            b.host
                .peers
                .ask(&bound.machine, b.session, payload)
                .ok()
                .flatten()
        })
        .await
        .ok()??;
        // A rejected browser poll never reached the Machine. End must
        // still use the next sequence the Machine is waiting for.
        self.sequence += 1;
        let data = timeout(Duration::from_secs(6), answer)
            .await
            .ok()?
            .ok()?
            .ok()?;
        if end {
            return (data["ended"] == true).then(String::new);
        }
        if self.browser.check().await.ok()? != *self.binding {
            return None;
        }
        Some(data["output"].as_str()?.to_owned())
    }

    async fn serve(&mut self, socket: &mut WebSocket) -> Option<bool> {
        let mut idle = Instant::now();
        let born = idle;
        loop {
            let Message::Text(text) = timeout(Duration::from_secs(5), socket.recv())
                .await
                .ok()??
                .ok()?
            else {
                return None;
            };
            if born.elapsed() >= Duration::from_secs(300)
                || idle.elapsed() >= Duration::from_secs(60)
            {
                return None;
            }
            if self.sequence > 0 && text == "end" {
                return Some(true);
            }
            let input = parse(self.sequence, &text)?;
            if !input.is_empty() {
                idle = Instant::now()
            }
            let output = self.exchange(input, false).await?;
            timeout(
                Duration::from_secs(2),
                socket.send(Message::Text(format!(">{output}").into())),
            )
            .await
            .ok()?
            .ok()?;
        }
    }
}

fn parse(sequence: u64, text: &str) -> Option<String> {
    match (sequence, text) {
        (0, "open") => Some(String::new()),
        (0, _) => None,
        (_, "poll") => Some(String::new()),
        (_, "interrupt") => Some(String::from("\x03")),
        _ => {
            let line = text.strip_prefix('>')?;
            (line.len() < 4096 && !line.chars().any(char::is_control)).then(|| format!("{line}\n"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_configured_person() {
        let person = Caller::Person {
            subject: "one".into(),
        };
        assert!(owner(&person, "one").is_ok());
        assert!(owner(&person, "two").is_err());
        assert!(
            owner(
                &Caller::AgentSession {
                    session: "one".into()
                },
                "one"
            )
            .is_err()
        );
    }
    #[test]
    fn explicit_open_then_one_bounded_line() {
        assert_eq!(parse(0, "open").unwrap(), "");
        assert_eq!(parse(1, ">echo test").unwrap(), "echo test\n");
        assert_eq!(parse(1, "interrupt").unwrap(), "\x03");
        assert!(parse(1, "open").is_none());
        for s in ["poll", ">echo", "interrupt", "end"] {
            assert!(parse(0, s).is_none());
        }
        for s in [">a\nb", ">a\0b", ">\x1b", &format!(">{}", "a".repeat(4096))] {
            assert!(parse(1, s).is_none());
        }
    }
}
