//! One read at a time, with pauses, and an end at the first refusal.
use crate::{Credential, Refused, readable, stop};
use anyhow::{Context, Result, ensure};
use futures_util::StreamExt;
use reqwest::StatusCode;
use serde::Deserialize;
use serde_json::{Value, value::RawValue};
use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{
        Error, Message,
        client::IntoClientRequest,
        http::{HeaderName, HeaderValue},
        protocol::WebSocketConfig,
    },
};

const LIMIT: usize = archive::MAX_OBJECT as usize;
const LIST: &str = "/ws?bootstrap=lazy";
/// The list states that a reader needs. The others are settings and drafts.
const STATES: [&str; 4] = ["title", "order", "folders", "workspace-order"];

pub struct Old {
    http: reqwest::Client,
    address: SocketAddr,
    credential: Credential,
    pause: Duration,
    slow: Duration,
    slow_in_a_row: u32,
    finished: Option<(Instant, Duration)>,
    pub requests: u64,
    pub received: u64,
}

pub struct Listing {
    pub rows: Vec<Box<RawValue>>,
    pub state: Vec<Box<RawValue>>,
}

#[derive(Deserialize)]
struct Frame {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    sessions: Option<Vec<Box<RawValue>>>,
    #[serde(default)]
    capacity: Option<Value>,
}

impl Old {
    /// Only a loopback address: the login never crosses a network, and the
    /// server accepts a device login there without a proxy.
    pub fn new(
        address: SocketAddr,
        credential: Credential,
        pause: Duration,
        slow: Duration,
    ) -> Result<Self> {
        ensure!(
            address.ip().is_loopback(),
            "the old server must be on this machine"
        );
        Ok(Self {
            http: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(60))
                .build()?,
            address,
            credential,
            pause,
            slow,
            slow_in_a_row: 0,
            finished: None,
            requests: 0,
            received: 0,
        })
    }

    fn base(&self) -> String {
        format!("http://{}", self.address)
    }

    /// At least the pause, and never more than half of the time busy.
    async fn wait(&self) {
        if let Some((end, took)) = self.finished {
            let rest = self.pause.max(took).saturating_sub(end.elapsed());
            tokio::time::sleep(rest).await;
        }
    }

    fn done(&mut self, start: Instant, bytes: usize) -> Result<()> {
        let took = start.elapsed();
        self.finished = Some((Instant::now(), took));
        self.requests += 1;
        self.received += bytes as u64;
        self.slow_in_a_row = if took > self.slow {
            self.slow_in_a_row + 1
        } else {
            0
        };
        if self.slow_in_a_row == 3 || took > self.slow * 5 {
            return stop(format!(
                "the server is slow ({} ms for one answer)",
                took.as_millis()
            ));
        }
        Ok(())
    }

    async fn ready(&mut self) -> Result<()> {
        if !self.credential.usable() {
            self.wait().await;
            self.credential.renew(&self.http, &self.base()).await?;
        }
        Ok(())
    }

    /// `None` if the server does not have the thing, or not in this version.
    pub async fn get(&mut self, target: &str) -> Result<Option<Vec<u8>>> {
        self.ready().await?;
        for first in [true, false] {
            self.wait().await;
            let start = Instant::now();
            let mut request = self.http.get(format!("{}{target}", self.base()));
            for (name, value) in self.credential.headers(target)? {
                request = request.header(name, value);
            }
            let Ok(mut response) = request.send().await else {
                return stop("the server gave no answer");
            };
            let status = response.status();
            let mut body = Vec::new();
            loop {
                match response.chunk().await {
                    Ok(Some(part)) => body.extend_from_slice(&part),
                    Ok(None) => break,
                    Err(_) => return stop("an answer of the server broke off"),
                }
                ensure!(
                    body.len() <= LIMIT,
                    "an answer is larger than {LIMIT} bytes"
                );
            }
            self.done(start, body.len())?;
            match status {
                StatusCode::OK => return Ok(Some(body)),
                StatusCode::NOT_FOUND | StatusCode::CONFLICT => return Ok(None),
                // A restarted server forgets access tokens, and another client
                // of this login may have renewed it.
                StatusCode::UNAUTHORIZED if first => {
                    self.wait().await;
                    self.credential.renew(&self.http, &self.base()).await?;
                }
                StatusCode::BAD_REQUEST
                | StatusCode::INTERNAL_SERVER_ERROR
                | StatusCode::SERVICE_UNAVAILABLE => {
                    return Err(Refused(status.as_u16()).into());
                }
                other => return stop(format!("the server refused with {}", other.as_u16())),
            }
        }
        stop("the server refused the login")
    }

    /// The session list as the GUI gets it on connecting. The server has it
    /// nowhere else for a login. Nothing is sent on this line.
    pub async fn listing(&mut self) -> Result<Listing> {
        self.ready().await?;
        for first in [true, false] {
            self.wait().await;
            let start = Instant::now();
            let mut request = format!("ws://{}{LIST}", self.address).into_client_request()?;
            for (name, value) in self.credential.headers(LIST)? {
                request.headers_mut().insert(
                    HeaderName::from_static(name),
                    HeaderValue::from_str(&value)?,
                );
            }
            let config = WebSocketConfig::default()
                .max_message_size(Some(LIMIT))
                .max_frame_size(Some(LIMIT));
            let work = async {
                let mut line = match connect_async_with_config(request, Some(config), false).await {
                    Ok((line, _)) => line,
                    Err(Error::Http(r)) if r.status() == 401 && first => return Ok(None),
                    Err(Error::Http(r)) => {
                        return stop(format!("the server refused with {}", r.status().as_u16()));
                    }
                    Err(_) => return stop("the server gave no answer"),
                };
                let (mut rows, mut state, mut bytes) = (None, Vec::new(), 0);
                loop {
                    let text = match line.next().await {
                        Some(Ok(Message::Text(text))) => text,
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                        _ => return stop("the session list broke off"),
                    };
                    bytes += text.len();
                    let message: Frame = readable(serde_json::from_str(&text), "session list")?;
                    match message.kind.as_str() {
                        "sessions" => rows = message.sessions,
                        "sync_patch"
                            if message
                                .state
                                .as_deref()
                                .is_some_and(|s| STATES.contains(&s)) =>
                        {
                            state.push(RawValue::from_string(text.to_string())?);
                        }
                        "client_capacity"
                            if message
                                .capacity
                                .as_ref()
                                .is_some_and(|c| c["status"] != "active") =>
                        {
                            return stop("the server has no free place for another client");
                        }
                        "bootstrap_complete" => break,
                        _ => {}
                    }
                }
                let _ = line.close(None).await;
                let rows = rows.context("the server sent no session list")?;
                Ok(Some((Listing { rows, state }, bytes)))
            };
            let result = tokio::time::timeout(Duration::from_secs(60), work).await;
            let result = match result {
                Ok(result) => result?,
                Err(_) => return stop("the session list took too long"),
            };
            self.done(start, result.as_ref().map_or(0, |(_, bytes)| *bytes))?;
            if let Some((listing, _)) = result {
                return Ok(listing);
            }
            self.wait().await;
            self.credential.renew(&self.http, &self.base()).await?;
        }
        stop("the server refused the login")
    }
}
