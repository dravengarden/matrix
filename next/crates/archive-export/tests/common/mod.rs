//! An imitated old server. Routes, shapes, page rules and the login check were
//! read in the old server at 68e580ad7a. All data is synthetic.
use archive::digest;
use axum::{
    Json, Router,
    body::Body,
    extract::{
        Request, State,
        ws::{Message, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::any,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::{Signature, SigningKey, Verifier};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    net::{Ipv4Addr, SocketAddr},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const KEY: [u8; 32] = [7; 32];
const DEVICE: &str = "0123456789abcdef0123456789abcdef";

#[derive(Default)]
pub struct Session {
    pub row: Value,
    pub events: Vec<Value>,
    /// Counted, but this release cannot show them.
    pub hidden: u64,
    pub status: String,
    pub waiting: Vec<Value>,
    pub unsent: u64,
    pub helpers: BTreeMap<String, Vec<Value>>,
    pub hops: Vec<Value>,
    pub sealed: BTreeMap<String, Vec<Value>>,
}

#[derive(Default)]
pub struct Inner {
    pub sessions: Vec<Session>,
    pub attachments: BTreeMap<String, Vec<u8>>,
    pub unlisted: u64,
    /// Known by ID, but in no list.
    pub hidden_rows: Vec<Session>,
    /// The sessions of their runs. A run that never started has none.
    pub automations: BTreeMap<String, Vec<Option<String>>>,
    /// Paths that begin so are always refused.
    pub broken: BTreeMap<String, u16>,
    pub token: String,
    pub refresh: String,
    /// Path and query of each request, in order.
    pub log: Vec<String>,
    /// Answer with this status from the given request on.
    pub refuse: Option<(usize, u16)>,
    pub delay: Duration,
    pub capacity: Option<&'static str>,
    /// Add an event to this session after each request for its history.
    pub grows: Option<String>,
    nonces: BTreeSet<String>,
    active: u32,
    pub crowded: bool,
    ended: Option<Instant>,
    pub least_gap: Option<Duration>,
}

#[derive(Clone)]
pub struct Fake {
    pub inner: Arc<Mutex<Inner>>,
    pub address: SocketAddr,
}

pub fn text_event(id: &str, seq: u64, kind: &str, text: &str) -> Value {
    json!({"session_id":id,"seq":seq,"kind":"update",
        "update":{"sessionUpdate":kind,"content":{"type":"text","text":text}}})
}

pub fn session(id: &str, count: u64) -> Session {
    Session {
        row: json!({"id":id,"title":format!("title {id}"),"provider":"fixture","cwd":"/fixture","status":"exited"}),
        // Numbers with gaps, as after a clear.
        events: (0..count)
            .map(|n| {
                text_event(
                    id,
                    n * 2 + 3,
                    "agent_message_chunk",
                    &format!("part {n} é \"x\""),
                )
            })
            .collect(),
        status: "exited".into(),
        ..Session::default()
    }
}

pub fn picture(bytes: &[u8]) -> (String, Vec<u8>) {
    (format!("{}.png", digest(bytes)), bytes.to_vec())
}

impl Inner {
    pub fn session(&mut self, id: &str) -> &mut Session {
        self.sessions
            .iter_mut()
            .find(|s| s.row["id"] == id)
            .unwrap()
    }

    fn info(&self, id: &str) -> Option<Value> {
        let mut all = self.sessions.iter().chain(&self.hidden_rows);
        let session = all.find(|s| s.row["id"] == id)?;
        let mut info = session.row.clone();
        info["status"] = json!(session.status);
        info["event_count"] = json!(session.events.len() as u64 + session.hidden);
        info["queue_count"] = json!(session.waiting.len());
        info["drafts_count"] = json!(session.unsent);
        Some(info)
    }
}

/// `history_page` and `bound_history_page`.
fn page(events: &[Value], before: u64, extra: Value) -> Response {
    let below: Vec<_> = events
        .iter()
        .filter(|e| e["seq"].as_u64().unwrap() < before)
        .collect();
    let mut start = below.len();
    let mut bytes = 0;
    while start > 0 && below.len() - start < 64 {
        let size = below[start - 1].to_string().len();
        if bytes > 0 && bytes + size > 512 * 1024 {
            break;
        }
        (start, bytes) = (start - 1, bytes + size);
    }
    let shown = &below[start..];
    let mut body = json!({"events":shown,"reached_start":start==0,
        "next_before_seq":(start > 0).then(|| shown[0]["seq"].clone())});
    body.as_object_mut()
        .unwrap()
        .extend(extra.as_object().cloned().unwrap_or_default());
    Json(body).into_response()
}

fn signed(inner: &mut Inner, headers: &HeaderMap, method: &str, target: &str, token: &str) -> bool {
    let text = |name| headers.get(name).and_then(|v| v.to_str().ok());
    let (Some(time), Some(nonce), Some(proof)) = (
        text("x-cowboy-proof-time"),
        text("x-cowboy-proof-nonce"),
        text("x-cowboy-proof"),
    ) else {
        return false;
    };
    let message = format!(
        "cowboy-device-proof-v1\n{method}\n{target}\n{time}\n{nonce}\n{}",
        digest(token.as_bytes())
    );
    let signature = Signature::from_slice(&URL_SAFE_NO_PAD.decode(proof).unwrap()).unwrap();
    text("authorization") == Some(&format!("Bearer {token}"))
        && text("x-cowboy-device-id") == Some(DEVICE)
        && time.parse::<u64>().unwrap().abs_diff(now()) < 90_000
        && inner.nonces.insert(nonce.to_owned())
        && SigningKey::from_bytes(&KEY)
            .verifying_key()
            .verify(message.as_bytes(), &signature)
            .is_ok()
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

async fn guard(State(fake): State<Fake>, request: Request, next: Next) -> Response {
    let target = request.uri().path_and_query().unwrap().to_string();
    let method = request.method().as_str().to_owned();
    let (delay, early) = {
        let mut inner = fake.inner.lock().unwrap();
        inner.active += 1;
        inner.crowded |= inner.active > 1;
        if let Some(gap) = inner.ended.map(|t| t.elapsed()) {
            inner.least_gap = Some(inner.least_gap.map_or(gap, |least| least.min(gap)));
        }
        inner.log.push(target.clone());
        let renewal = target == "/api/auth/device/refresh" && method == "POST";
        let token = if renewal {
            inner.refresh.clone()
        } else {
            inner.token.clone()
        };
        let refuse = inner.refuse.filter(|(from, _)| inner.log.len() > *from);
        let early = match refuse {
            Some((_, status)) => Some(StatusCode::from_u16(status).unwrap().into_response()),
            _ if !renewal && method != "GET" => {
                Some(StatusCode::METHOD_NOT_ALLOWED.into_response())
            }
            _ if !signed(&mut inner, request.headers(), &method, &target, &token) => {
                Some(StatusCode::UNAUTHORIZED.into_response())
            }
            _ if inner.broken.keys().any(|path| target.starts_with(path)) => {
                let status = inner
                    .broken
                    .iter()
                    .find(|(path, _)| target.starts_with(*path));
                let status = StatusCode::from_u16(*status.unwrap().1).unwrap();
                Some((status, "a private reason").into_response())
            }
            _ if renewal => {
                inner.token = format!("cow_access_{}", inner.log.len());
                inner.refresh = format!("cow_refresh_{}", inner.log.len());
                Some(
                    Json(json!({"device_id":DEVICE,"access_token":inner.token,
                        "access_expires_at_ms":now()+600_000,"refresh_token":inner.refresh,
                        "refresh_expires_at_ms":now()+9_000_000}))
                    .into_response(),
                )
            }
            _ => None,
        };
        (inner.delay, early)
    };
    tokio::time::sleep(delay).await;
    let response = match early {
        Some(response) => response,
        None => next.run(request).await,
    };
    let mut inner = fake.inner.lock().unwrap();
    inner.active -= 1;
    inner.ended = Some(Instant::now());
    response
}

async fn answer(State(fake): State<Fake>, request: Request) -> Response {
    let uri = request.uri().clone();
    let query: BTreeMap<_, _> = uri
        .query()
        .unwrap_or("")
        .split('&')
        .filter_map(|p| p.split_once('='))
        .collect();
    let before = query
        .get("before_seq")
        .map_or(u64::MAX, |v| v.parse().unwrap());
    let parts: Vec<_> = uri
        .path()
        .split('/')
        .skip(2)
        .map(|part| {
            percent_encoding::percent_decode_str(part)
                .decode_utf8()
                .unwrap()
        })
        .collect();
    let parts: Vec<&str> = parts.iter().map(AsRef::as_ref).collect();
    let mut inner = fake.inner.lock().unwrap();
    let missing = || StatusCode::NOT_FOUND.into_response();
    match parts.as_slice() {
        ["session-maintenance"] => {
            let count = (inner.sessions.len() + inner.hidden_rows.len()) as u64 + inner.unlisted;
            Json(json!([{"sessions":count,"machine":{"id":"fixture"}}])).into_response()
        }
        ["sessions", id, "info"] => inner
            .info(id)
            .map_or_else(missing, |i| Json(i).into_response()),
        ["history", id] => {
            let Some(session) = inner.sessions.iter().find(|s| s.row["id"] == *id) else {
                return missing();
            };
            let response = page(&session.events, before, json!({}));
            if inner.grows.as_deref() == Some(id) {
                let session = inner.session(id);
                let last = session.events.last().unwrap()["seq"].as_u64().unwrap();
                let more = text_event(id, last + 1, "agent_message_chunk", "more");
                session.events.push(more);
            }
            response
        }
        ["sessions", id, "lineage"] => {
            let session = inner.session(id);
            Json(
                json!({"session_id":id,"display_detached":false,"hops":session.hops,"branches":[]}),
            )
            .into_response()
        }
        ["sessions", id, "lineage", hop, "history"] => {
            let session = inner.session(id);
            if query["edge_version"] != "4" {
                return (StatusCode::CONFLICT, Json(json!({"edge_version":4}))).into_response();
            }
            session.sealed.get(*hop).map_or_else(missing, |events| {
                page(events, before, json!({"is_sealed":true}))
            })
        }
        ["sessions", id, "subagents", helper, "transcript"] => {
            let events = inner.session(id).helpers.get(*helper).cloned();
            let below: Vec<_> = events
                .unwrap_or_default()
                .into_iter()
                .filter(|e| e["seq"].as_u64().unwrap() < before)
                .collect();
            let start = below.len().saturating_sub(200);
            Json(json!({"schema":1,"events":below[start..],"more_before":start>0,"more_after":false}))
                .into_response()
        }
        // It writes to the database of the real one.
        ["sessions", _, "bootstrap"] => panic!("the exporter opened a session"),
        ["automations"] => {
            let rows: Vec<_> = inner
                .automations
                .keys()
                .map(|id| json!({"id":id}))
                .collect();
            assert_eq!(uri.query(), Some("include_archived=true"));
            Json(json!({"enabled":true,"automations":rows})).into_response()
        }
        ["automations", id, "runs"] => {
            let runs = inner.automations[*id].iter();
            let runs: Vec<_> = runs
                .map(|run| json!({"id":"run","session_id":run,"summary_md":"a private summary"}))
                .collect();
            Json(json!({"automation_id":id,"runs":runs})).into_response()
        }
        ["artifacts", name] => inner
            .attachments
            .get(*name)
            .map_or_else(missing, |bytes| Body::from(bytes.clone()).into_response()),
        _ => missing(),
    }
}

async fn line(State(fake): State<Fake>, socket: WebSocketUpgrade) -> Response {
    let messages = {
        let inner = fake.inner.lock().unwrap();
        let rows: Vec<_> = inner.sessions.iter().map(|s| s.row.clone()).collect();
        let order: Vec<_> = rows.iter().map(|r| r["id"].clone()).collect();
        let patch = |state: &str, value: Value| json!({"type":"sync_patch","state":state,"version":1,"value":value,"confirmed":[],"resync":true});
        [
            json!({"type":"client_capacity","capacity":{"status":inner.capacity.unwrap_or("active"),"channel_limit":4}}),
            json!({"type":"sessions","sessions":rows}),
            json!({"type":"settings","settings":{}}),
            patch("order", json!(order)),
            patch("preferences", json!({"private":"setting"})),
            patch("folders", json!({"folders":[],"placement":{}})),
            json!({"type":"bootstrap_complete"}),
        ]
    };
    socket.on_upgrade(move |mut socket| async move {
        for message in messages {
            if socket
                .send(Message::Text(message.to_string().into()))
                .await
                .is_err()
            {
                return;
            }
        }
        // A client that speaks here would be a fault.
        while let Some(Ok(message)) = socket.recv().await {
            assert!(matches!(message, Message::Close(_)), "the exporter spoke");
        }
    })
}

impl Fake {
    pub async fn start(sessions: Vec<Session>) -> Self {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let fake = Self {
            inner: Arc::new(Mutex::new(Inner {
                sessions,
                token: "cow_access_first".into(),
                refresh: "cow_refresh_first".into(),
                ..Inner::default()
            })),
            address: listener.local_addr().unwrap(),
        };
        let app = Router::new()
            .route("/ws", any(line))
            .fallback(answer)
            .layer(middleware::from_fn_with_state(fake.clone(), guard))
            .with_state(fake.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        fake
    }

    /// The file that the old client writes after a login.
    pub fn login(&self, folder: &Path, expires_in: i64) -> PathBuf {
        let path = folder.join("login.json");
        let inner = self.inner.lock().unwrap();
        let text = json!({"version":1,"origin":"https://old.invalid/","name":"fixture","device_id":DEVICE,
            "private_key":URL_SAFE_NO_PAD.encode(KEY),"access_token":inner.token,
            "access_expires_at_ms":now() as i64+expires_in,"refresh_token":inner.refresh,
            "refresh_expires_at_ms":now()+9_000_000});
        fs::write(&path, text.to_string()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        path
    }
}
