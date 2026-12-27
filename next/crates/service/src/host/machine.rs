use super::{Config, now, trust::Keys};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
};
use futures_util::{SinkExt, StreamExt};
use hyper_util::rt::TokioIo;
use ledger::Journal;
use tokio::io::AsyncReadExt;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        handshake::server::create_response_with_body,
        protocol::{CloseFrame, Role, WebSocketConfig, frame::coding::CloseCode},
    },
};
type Socket = TokioIo<hyper::upgrade::Upgraded>;
type WebSocket = WebSocketStream<Socket>;
use machine_link::{Challenge, Channel, Connection, Error, Ledger, Link, Trust};
use machine_wire::{FromPeer, MAX_FRAME_BYTES, MachineEnrollResponse, MachineFrame};
use std::{
    collections::BTreeMap,
    io,
    sync::{Arc, Mutex},
    task::{Context as Task, Poll},
    time::Duration,
};
use tokio::{
    sync::{mpsc, watch},
    task::spawn_blocking,
    time::timeout,
};

const PROOF: Duration = Duration::from_secs(10);
const CLOCK_SKEW: Duration = Duration::from_secs(10);
const TOO_LARGE: &str = "Machine hello exceeds 65535 bytes";
const HANDSHAKE: Duration = Duration::from_secs(15);
const SILENCE: Duration = Duration::from_secs(30);

// Only handshake, replay and ACK frames may take this control path.
// A queued frame is never evidence of an account write.
struct Controls {
    challenge: Option<String>,
    tx: mpsc::Sender<String>,
}
impl Channel for Controls {
    fn control(&mut self, text: &str) -> Result<(), Error> {
        if let Some(sent) = self.challenge.take() {
            // The socket needed the challenge before we knew the Machine id.
            return if text == sent {
                Ok(())
            } else {
                Err(Error::Protocol)
            };
        }
        self.tx.try_send(text.into()).map_err(|_| Error::Closed)
    }
}
impl account_authority::Stream for Controls {
    fn poll_write(&mut self, _: &mut Task<'_>, _: &[u8]) -> Poll<io::Result<usize>> {
        Poll::Ready(Err(io::ErrorKind::NotConnected.into()))
    }
}

struct Presence {
    active: Option<Connection>,
    away: Option<u64>,
}
struct Peer<L: Ledger> {
    link: Link<L>,
    presence: Mutex<Presence>,
}
pub(super) struct Machines<L: Ledger> {
    peers: BTreeMap<String, Arc<Peer<L>>>,
    keys: Keys,
    db: Journal,
    stop: watch::Receiver<bool>,
}
impl<L: Ledger + 'static> Machines<L> {
    pub fn new(
        cfg: &Config,
        db: Journal,
        stop: watch::Receiver<bool>,
        make: impl Fn(&str) -> L,
    ) -> Result<Arc<Self>> {
        let keys = Keys::open(cfg)?;
        let peers = cfg
            .machines
            .keys()
            .map(|id| {
                (
                    id.clone(),
                    Arc::new(Peer {
                        link: Link::new(id.clone(), make(id), keys.clone()),
                        presence: Mutex::new(Presence {
                            active: None,
                            away: Some(now()),
                        }),
                    }),
                )
            })
            .collect();
        Ok(Arc::new(Self {
            peers,
            keys,
            db,
            stop,
        }))
    }

    pub fn away(&self) -> BTreeMap<String, Option<u64>> {
        self.peers
            .iter()
            .map(|(id, p)| (id.clone(), p.presence.lock().unwrap().away))
            .collect()
    }

    pub fn routes(self: Arc<Self>) -> Router {
        Router::new()
            .route(
                "/api/machine/enroll",
                post(enroll::<L>).layer(DefaultBodyLimit::max(16384)),
            )
            .route("/api/machine/connect", get(connect::<L>))
            .with_state(self)
    }

    async fn serve(&self, io: Socket) -> Result<()> {
        let random = || -> Result<String> {
            let mut bytes = [0; 32];
            getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("no randomness"))?;
            Ok(super::trust::digest(&format!("{bytes:?}")))
        };
        // Only the signed wall-clock expiry includes skew. The service
        // enforces the original proof budget with its monotonic clock.
        let deadline = tokio::time::Instant::now() + PROOF;
        let challenge = Challenge {
            id: random()?,
            nonce: random()?,
            expires_at_ms: (now() + (PROOF + CLOCK_SKEW).as_millis() as u64) as i64,
        };
        let sent = machine_wire::encode(&MachineFrame::Challenge {
            challenge_id: challenge.id.clone(),
            nonce: challenge.nonce.clone(),
            expires_at_ms: challenge.expires_at_ms,
            proof_version: 3,
        })
        .map_err(|_| anyhow::anyhow!("challenge"))?;
        let (mut ws, text) = tokio::time::timeout_at(deadline, hello_frame(io, &sent)).await??;
        let (tx, mut rx) = mpsc::channel(96);
        let keys = self.keys.clone();
        let MachineFrame::Hello { hello, .. } = machine_wire::decode_from(FromPeer::Machine, &text)
            .map_err(|_| anyhow::anyhow!("bad hello"))?
        else {
            anyhow::bail!("expected hello")
        };
        let peer = self
            .peers
            .get(&hello.machine_id)
            .context("unknown Machine")?
            .clone();
        let (session, access) = spawn_blocking(move || {
            // An unproven challenger must never evict the live connection.
            let access = keys.check(&challenge, &hello)?;
            ensure!(
                hello.connection_mode == machine_wire::ConnectionMode::OutboundTls,
                "remote mode required"
            );
            let mut state = peer.presence.lock().unwrap();
            ensure!(
                tokio::time::Instant::now() < deadline && (now() as i64) < challenge.expires_at_ms,
                "expired challenge"
            );
            if let Some(old) = state.active.take() {
                state.away = Some(now());
                let _ = peer.link.disconnect(old);
            }
            let id = peer
                .link
                .connect(
                    Controls {
                        challenge: Some(sent),
                        tx,
                    },
                    challenge,
                    now() as i64,
                )
                .map_err(|_| anyhow::anyhow!("link unavailable"))?;
            peer.link
                .receive(id, &text, now() as i64)
                .map_err(|_| anyhow::anyhow!("proof refused"))?;
            state.active = Some(id);
            drop(state);
            Ok::<_, anyhow::Error>((Session { peer, id }, access))
        })
        .await??;
        let revoked = access.revoked();
        tokio::pin!(revoked);
        let mut deadline = tokio::time::Instant::now() + SILENCE;
        loop {
            tokio::select! {
                biased;
                _=&mut revoked=>break,
                _=tokio::time::sleep_until(deadline)=>break,
                output=rx.recv()=>{
                    let Some(text)=output else { break };
                    timeout(HANDSHAKE,ws.send(Message::Text(text.into()))).await??;
                }
                frame=ws.next()=>{
                    match frame {
                        Some(Ok(Message::Text(text)))=>{
                            deadline=tokio::time::Instant::now()+SILENCE;
                            let peer=session.peer.clone();
                            let id=session.id;
                            spawn_blocking(move||{
                                peer.link.receive(id,&text,now() as i64)?;
                                if matches!(machine_wire::decode(&text),Ok(MachineFrame::Runtime{frame:machine_wire::Frame::Welcome{..}})){
                                    let mut state=peer.presence.lock().unwrap();
                                    if state.active==Some(id){state.away=None;}
                                }
                                Ok::<_,Error>(())
                            }).await?.map_err(|_|anyhow::anyhow!("link closed"))?;
                        }
                        Some(Ok(Message::Ping(_) | Message::Pong(_)))=>{},
                        _=>break,
                    }
                }
            }
        }
        Ok(())
    }
}

struct Session<L: Ledger> {
    peer: Arc<Peer<L>>,
    id: Connection,
}
impl<L: Ledger> Drop for Session<L> {
    fn drop(&mut self) {
        let mut state = self.peer.presence.lock().unwrap();
        if state.active == Some(self.id) {
            let _ = self.peer.link.disconnect(self.id);
            state.active = None;
            state.away.get_or_insert_with(now);
        }
    }
}
async fn enroll<L: Ledger + 'static>(
    State(host): State<Arc<Machines<L>>>,
    text: String,
) -> Result<Json<MachineEnrollResponse>, StatusCode> {
    let req = machine_wire::decode_enroll_request(&text).map_err(|_| StatusCode::BAD_REQUEST)?;
    spawn_blocking(move || {
        if host.db.needs_review() || *host.stop.borrow() {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        host.keys
            .clone()
            .enroll(req)
            .map(Json)
            .map_err(|_| StatusCode::FORBIDDEN)
    })
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
}

// Check the first frame header before tungstenite reserves its declared
// payload. Replay the header to the normal decoder, preserving read-ahead.
async fn hello_frame(io: Socket, challenge: &str) -> Result<(WebSocket, String)> {
    let mut ws = WebSocket::from_raw_socket(
        io,
        Role::Server,
        Some(WebSocketConfig::default().read_buffer_size(4096)),
    )
    .await;
    ws.send(Message::Text(challenge.to_owned().into())).await?;
    let mut io = ws.into_inner();
    let mut prefix = vec![0; 2];
    io.read_exact(&mut prefix).await?;
    // FIN, text, no extensions, masked. A 64-bit length cannot be a small hello.
    ensure!(
        prefix[0] == 0x81 && prefix[1] & 0x80 != 0,
        "expected one text frame"
    );
    match prefix[1] & 0x7f {
        // A canonical 64-bit length starts at 65536. Refuse on the
        // length marker alone, even if the peer withholds the payload.
        127 => {
            eprintln!("{TOO_LARGE}");
            let mut ws = WebSocket::from_raw_socket(io, Role::Server, None).await;
            ws.close(Some(CloseFrame {
                code: CloseCode::Size,
                reason: TOO_LARGE.into(),
            }))
            .await?;
            anyhow::bail!(TOO_LARGE)
        }
        126 => {
            let length = io.read_u16().await?;
            prefix.extend(length.to_be_bytes());
        }
        _ => {}
    }
    let config = WebSocketConfig::default()
        .read_buffer_size(4096)
        .max_frame_size(Some(MAX_FRAME_BYTES))
        .max_message_size(Some(MAX_FRAME_BYTES));
    let mut ws = WebSocket::from_partially_read(io, prefix, Role::Server, Some(config)).await;
    let Some(Ok(Message::Text(text))) = ws.next().await else {
        anyhow::bail!("expected hello")
    };
    Ok((ws, text.to_string()))
}

async fn connect<L: Ledger + 'static>(
    State(host): State<Arc<Machines<L>>>,
    mut request: Request,
) -> impl IntoResponse {
    if host.db.needs_review() || *host.stop.borrow() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let Ok(response) = create_response_with_body(&request, axum::body::Body::empty) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let upgrade = hyper::upgrade::on(&mut request);
    tokio::spawn(async move {
        let mut stop = host.stop.clone();
        tokio::select! {
            _=stop.wait_for(|v|*v)=>{},
            _=async {
                if let Ok(Ok(io))=timeout(PROOF,upgrade).await{
                    let _=host.serve(TokioIo::new(io)).await;
                }
            }=>{},
        }
    });
    response
}
