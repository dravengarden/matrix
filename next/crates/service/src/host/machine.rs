use super::{Config, now, trust::Keys};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
};
use ledger::Journal;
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

    async fn serve(&self, mut ws: WebSocket) -> Result<()> {
        let random = || -> Result<String> {
            let mut bytes = [0; 32];
            getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("no randomness"))?;
            Ok(super::trust::digest(&format!("{bytes:?}")))
        };
        let challenge = Challenge {
            id: random()?,
            nonce: random()?,
            expires_at_ms: (now() + 15000) as i64,
        };
        let sent = machine_wire::encode(&MachineFrame::Challenge {
            challenge_id: challenge.id.clone(),
            nonce: challenge.nonce.clone(),
            expires_at_ms: challenge.expires_at_ms,
            proof_version: 3,
        })
        .map_err(|_| anyhow::anyhow!("challenge"))?;
        ws.send(Message::Text(sent.clone().into())).await?;
        let Some(Ok(Message::Text(text))) = timeout(HANDSHAKE, ws.recv()).await? else {
            anyhow::bail!("expected hello")
        };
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
                (now() as i64) < challenge.expires_at_ms,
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
                frame=ws.recv()=>{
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

async fn connect<L: Ledger + 'static>(
    State(host): State<Arc<Machines<L>>>,
    upgrade: WebSocketUpgrade,
) -> impl IntoResponse {
    if host.db.needs_review() || *host.stop.borrow() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    upgrade
        .max_frame_size(MAX_FRAME_BYTES)
        .max_message_size(MAX_FRAME_BYTES)
        .on_upgrade(move |ws| async move {
            let mut stop = host.stop.clone();
            tokio::select! {
                _=stop.wait_for(|v|*v)=>{},
                _=host.serve(ws)=>{},
            }
        })
}
