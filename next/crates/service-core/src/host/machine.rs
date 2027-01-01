use super::storage::{Adapter, Route, login::Shared};
use super::{Config, now, trust::Keys};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
};
use futures_util::{Sink, Stream};
use futures_util::{SinkExt, StreamExt};
use hyper_util::rt::TokioIo;
use ledger::Journal;
use std::{future::poll_fn, pin::Pin};
use tokio::io::AsyncReadExt;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::tungstenite::protocol::frame::{
    Frame,
    coding::{Data, OpCode},
};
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
use machine_link::{Challenge, Channel, Connection, Error, Link, Trust};
use machine_wire::{FromPeer, MAX_FRAME_BYTES, MachineEnrollResponse, MachineFrame};
use std::{
    collections::BTreeMap,
    io,
    sync::{Arc, Mutex},
    task::{Context as Task, Poll},
    time::Duration,
};
use tokio::{
    sync::{oneshot, watch},
    task::spawn_blocking,
    time::timeout,
};

const PROOF: Duration = Duration::from_secs(10);
const CLOCK_SKEW: Duration = Duration::from_secs(10);
const TOO_LARGE: &str = "Machine hello exceeds 65535 bytes";
const SILENCE: Duration = Duration::from_secs(30);

// The account lease covers the actual socket poll. A buffered Sink could
// accept a command before the first byte leaves. The rest of a short leased
// frame leaves only under the same lease, see wire.rs.
pub(super) mod browser;
mod floor;
mod memory;
mod rolling;
mod wire;
struct Controls<S = Socket> {
    floor: floor::Floor,
    challenge: Option<String>,
    socket: Arc<Mutex<wire::Wire<S>>>,
    /// Dropping the channel ends the serving task and with it the socket.
    _closed: oneshot::Sender<()>,
}
impl<S: AsyncRead + AsyncWrite + Unpin + Send> Channel for Controls<S> {
    fn floor(&self, vendor: machine_floor::Vendor) -> Result<(), String> {
        self.floor.check(vendor).map_err(|e| e.to_string())
    }
    fn floor_reply(&mut self, text: &str, unix_ms: i64) -> bool {
        self.floor.consume(text, unix_ms)
    }
    fn refresh_floor(&mut self) -> Result<Option<Duration>, Error> {
        let Some((bytes, delay)) = self.floor.refresh() else {
            return Ok(None);
        };
        if let Some(bytes) = bytes {
            // Its age counts from here, so it must not wait in the queue.
            let ping = OpCode::Control(
                tokio_tungstenite::tungstenite::protocol::frame::coding::Control::Ping,
            );
            match self.socket.lock().unwrap().now(&bytes, ping) {
                Poll::Ready(Ok(())) => {}
                Poll::Pending => {
                    self.floor.retry();
                    return Ok(Some(floor::SOON));
                }
                Poll::Ready(Err(_)) => return Err(Error::Closed),
            }
        }
        Ok(Some(delay))
    }
    fn queued(&self) -> bool {
        self.socket.try_lock().map_or(true, |s| s.queued())
    }
    fn control(&mut self, text: &str) -> Result<(), Error> {
        if let Some(sent) = self.challenge.take() {
            return if text == sent {
                Ok(())
            } else {
                Err(Error::Protocol)
            };
        }
        self.socket.lock().unwrap().control(text.as_bytes())
    }
    fn attempt(&mut self, text: &str) -> Result<bool, Error> {
        if self.challenge.is_some() {
            return Err(Error::Protocol);
        }
        let opcode = OpCode::Data(Data::Text);
        match self.socket.lock().unwrap().now(text.as_bytes(), opcode) {
            Poll::Ready(sent) => sent.map(|()| true).map_err(|_| Error::Closed),
            Poll::Pending => Ok(false),
        }
    }
}
impl<S: AsyncRead + AsyncWrite + Unpin + Send> account_authority::Stream for Controls<S> {
    fn poll_write(&mut self, cx: &mut Task<'_>, bytes: &[u8]) -> Poll<io::Result<usize>> {
        self.socket.lock().unwrap().leased(cx, bytes)
    }
}

mod documents;
pub(super) mod extensions;
mod reclaim;
mod search;
mod workspace;
pub use search::Refusal;

fn quiet_line(
    capable: bool,
    connected: bool,
    away: Option<u64>,
    preparing: bool,
    translating: bool,
) -> bool {
    capable && connected && away.is_none() && !preparing && !translating
}
fn quiet_worker(turn: bool, permissions: bool, prompts: u64, running: bool) -> bool {
    !turn && !permissions && prompts == 0 && running
}
#[test]
fn idle_renewal_needs_an_available_machine_and_idle_worker() {
    assert!(quiet_line(true, true, None, false, false));
    assert!(!quiet_line(true, true, Some(1), false, false));
    assert!(!quiet_line(false, true, None, false, false));
    assert!(!quiet_line(true, false, None, false, false));
    assert!(!quiet_line(true, true, None, true, false));
    assert!(!quiet_line(true, true, None, false, true));
    assert!(quiet_worker(false, false, 0, true));
    assert!(!quiet_worker(true, false, 0, true));
    assert!(!quiet_worker(false, true, 0, true));
    assert!(!quiet_worker(false, false, 1, true));
    assert!(!quiet_worker(false, false, 0, false));
}

struct Presence {
    idle_renewal: bool,
    extensions: extensions::Inventory,
    version: Option<String>,
    generation: Option<String>,
    maximum: Option<u32>,
    connected_since: u64,
    stable_since: Option<std::time::Instant>,
    preparing: workspace::Pending,
    searches: search::Searches,
    views: search::Searches,
    /// Its key from the proof, for the wipe of an account without a place here.
    recipient: Option<String>,
    programs: search::Searches,
    translation: Option<documents::Pending>,
    active: Option<Connection>,
    away: Option<u64>,
}
struct Peer {
    browsers: browser::Browsers,
    view_waiters: tokio::sync::Semaphore,
    policy: Option<super::config::FloorPolicy>,
    routes: Vec<Route>,
    link: Link<Adapter>,
    presence: Mutex<Presence>,
}
pub struct Machines {
    traces: Option<crate::join::traces::Traces>,
    service_id: String,
    memory: Arc<memory::Relay>,
    memory_home: Option<String>,
    peers: BTreeMap<String, Arc<Peer>>,
    keys: Keys,
    db: Journal,
    stop: watch::Receiver<bool>,
    pub(super) outgoing: tokio::sync::RwLock<()>,
    draining: std::sync::atomic::AtomicBool,
    shared: Vec<Arc<Shared>>,
    reclaims: Mutex<reclaim::Reclaims>,
}
impl Machines {
    pub(super) fn new(
        cfg: &Config,
        db: Journal,
        stop: watch::Receiver<bool>,
        shared: Vec<Arc<Shared>>,
        traces: Option<crate::join::traces::Traces>,
        make: impl Fn(&str) -> Adapter,
    ) -> Result<Arc<Self>> {
        let keys = Keys::open(cfg)?;
        let peers = cfg
            .machines
            .keys()
            .map(|id| {
                let adapter = make(id);
                let routes = adapter.routes.values().cloned().collect();
                (
                    id.clone(),
                    Arc::new(Peer {
                        browsers: Default::default(),
                        view_waiters: tokio::sync::Semaphore::new(search::WAITERS),
                        policy: cfg.floors.get(id).cloned(),
                        link: Link::new(id.clone(), adapter, keys.clone()),
                        routes,
                        presence: Mutex::new(Presence {
                            idle_renewal: false,
                            extensions: Default::default(),
                            version: None,
                            generation: None,
                            maximum: None,
                            connected_since: 0,
                            stable_since: None,
                            preparing: Default::default(),
                            searches: search::Searches::names(),
                            views: search::Searches::views(),
                            recipient: None,
                            programs: search::Searches::programs(),
                            translation: None,
                            active: None,
                            away: Some(now()),
                        }),
                    }),
                )
            })
            .collect();
        Ok(Arc::new(Self {
            traces,
            service_id: cfg.service_id.clone(),
            memory: Arc::default(),
            memory_home: cfg.memory_home.clone().filter(|_| cfg.session_memory),
            peers,
            keys,
            db,
            stop,
            outgoing: Default::default(),
            draining: false.into(),
            shared,
            reclaims: Default::default(),
        }))
    }

    pub(super) fn active_link(&self, id: &str) -> Option<&Link<Adapter>> {
        self.peers.get(id).map(|p| &p.link)
    }
    pub(super) fn link(&self, id: &str) -> &Link<Adapter> {
        &self.peers[id].link
    }
    /// Only the account's own places. Never fall back to another account on that Machine.
    pub(super) fn login_places<'a>(&'a self, scope: &'a str) -> impl Iterator<Item = &'a Route> {
        self.peers
            .values()
            .flat_map(|p| &p.routes)
            .filter(move |r| {
                r.login()
                    .is_some_and(|l| l.codex_place() && l.stands_for() == Some(scope))
            })
    }

    pub(super) fn login(
        &self,
        route: &Route,
        cmd: crate::account_client::generated::AccountCommand,
        who: &str,
    ) -> Result<Option<crate::account_client::generated::LoginView>> {
        let peer = self.peers.get(&route.machine).context("unknown Machine")?;
        let state = peer.presence.lock().unwrap();
        let active = state
            .active
            .filter(|_| state.away.is_none() && !*self.stop.borrow() && !self.db.needs_review());
        // Do not reserve a Google login while its connection lacks evidence.
        // Link checks again at the write itself. Status remains available.
        use crate::account_client::generated::AccountCommand;
        let login = route.login().context("login unavailable")?;
        let needs_floor = login.google()
            && matches!(
                cmd,
                AccountCommand::BeginLogin(_) | AccountCommand::SubmitLoginCode(_)
            );
        let online = active.is_some()
            && (!needs_floor || peer.link.floor_reader()(machine_link::Vendor::Google).is_ok());
        login.operate(route, cmd, who, online, &|c| {
            active.is_some_and(|id| peer.link.login(id, c).is_ok())
        })
    }
    /// Send the current credential of an account to each Machine that is there
    /// and does not have it. What fails concerns that Machine only. After a
    /// sign-out also to one that has no place for the account any more.
    pub(super) fn deliver(&self, account: &Shared) {
        let Ok(_permit) = self.outgoing.try_read() else {
            return;
        };
        let due = account.idle_due();
        if due || account.frozen() {
            let mut holders = false;
            let mut count = 0;
            let quiet = self
                .login_places(&account.scope)
                .filter(|r| account.place(&r.machine))
                .all(|r| {
                    count += 1;
                    let Some(peer) = self.peers.get(&r.machine) else {
                        return false;
                    };
                    let state = peer.presence.lock().unwrap();
                    quiet_line(
                        state.idle_renewal,
                        state.active.is_some(),
                        state.away,
                        !state.preparing.is_empty(),
                        state.translation.is_some(),
                    ) && !*self.stop.borrow()
                        && !self.db.needs_review()
                        && (!due || r.login().is_some_and(|l| l.idle_ready(r)))
                        && peer.link.rolling_workers().is_ok_and(|rows| {
                            rows.iter().all(|w| {
                                w.launch.as_ref().is_some_and(|launch| {
                                    holders |= launch.provider_account_id == account.account;
                                    launch.provider_account_id != account.account
                                        || quiet_worker(
                                            w.current_turn_id.is_some(),
                                            !w.pending_permissions.is_empty(),
                                            w.pending_prompt_count,
                                            w.state == machine_wire::WorkerState::Running,
                                        )
                                })
                            })
                        })
                });
            let quiet = quiet && account.all_places(count);
            account.idle_tick(quiet && !holders);
            account.request_sleep(due && quiet && holders);
            if due && quiet && !holders {
                let _ = account.prepare_idle();
            }
        } else {
            account.request_sleep(false);
        }

        for (machine, peer) in &self.peers {
            let state = peer.presence.lock().unwrap();
            let Some(id) = state.active.filter(|_| {
                state.away.is_none() && !*self.stop.borrow() && !self.db.needs_review()
            }) else {
                continue;
            };
            let send = |c| peer.link.login(id, c).is_ok();
            let mut places = peer
                .routes
                .iter()
                .filter_map(|route| Some((route, route.login()?)))
                .filter(|(_, login)| login.stands_for() == Some(&account.scope))
                .peekable();
            let sent = if places.peek().is_none() {
                let plugins = state.extensions.plugins();
                account.wipe(machine, plugins, state.recipient.as_deref(), &send)
            } else {
                // A reconnect can replace a capable line after the idle
                // scan. Do not even claim a launch on its replacement.
                if !state.idle_renewal && account.frozen() {
                    account.idle_tick(false);
                    continue;
                }
                places.try_for_each(|(route, login)| {
                    let sent = login.deliver(route, &|command| {
                        // Recheck the authenticated connection under its lock,
                        // including after downgrade and on collection.
                        if matches!(command, machine_wire::MachineCommand::IdleRenewal { .. })
                            && !state.idle_renewal
                        {
                            return false;
                        }
                        // Revocation must never obstruct the wipe.
                        if login.google()
                            && let machine_wire::MachineCommand::ApplyProviderAuth {
                                envelope, ..
                            } = &command
                            && envelope.action == machine_wire::ProviderAuthAction::Apply
                            && !super::storage::login::google_ready(route)
                        {
                            return false;
                        }
                        send(command)
                    });
                    if login.released() {
                        route.wake();
                    }
                    sent
                })
            };
            if sent.is_err() {
                eprintln!("Credential not delivered, tried again later");
            }
        }
    }
    /// Ask the Machine of a Google account for its limits, once. `None` says
    /// that the interval of this account is not over.
    pub(super) fn read_limits(
        &self,
        route: &Route,
        reserved: u64,
        reserve: &dyn Fn(u64) -> Result<bool>,
    ) -> Result<Option<tokio::sync::oneshot::Receiver<super::storage::login::Answer>>> {
        let peer = self.peers.get(&route.machine).context("unknown Machine")?;
        let state = peer.presence.lock().unwrap();
        let active = state
            .active
            .filter(|_| state.away.is_none() && !*self.stop.borrow() && !self.db.needs_review())
            .context("Machine offline")?;
        let login = route.login().context("login unavailable")?;
        // Skip an ineligible replica before reserving the account interval.
        if login.shared().is_some() && !super::storage::login::google_ready(route) {
            anyhow::bail!("Google proof unavailable")
        }
        login.read_limits(reserved, reserve, &|c| {
            route.send_login(&peer.link, active, c)
        })
    }
    pub(super) fn inventory(&self, generation: bool) -> Vec<crate::account_contract::MachineRow> {
        self.peers
            .iter()
            .map(|(machine, peer)| {
                let p = peer.presence.lock().unwrap();
                crate::account_contract::MachineRow {
                    machine: machine.clone(),
                    connected: p.away.is_none(),
                    since_ms: p.away.unwrap_or(p.connected_since),
                    version: p.version.clone(),
                    generation: generation.then(|| p.generation.clone()).flatten(),
                    maximum: p.maximum.map(u64::from),
                    used: 0,
                }
            })
            .collect()
    }

    /// No line. The proof that nothing runs there is somebody's look at the host.
    pub(super) fn stopped(&self, machine: &str) -> bool {
        self.peers
            .get(machine)
            .is_some_and(|p| p.presence.lock().unwrap().active.is_none())
    }
    pub(super) fn away(&self) -> BTreeMap<String, Option<u64>> {
        self.peers
            .iter()
            .map(|(id, p)| (id.clone(), p.presence.lock().unwrap().away))
            .collect()
    }

    pub(super) fn routes(self: Arc<Self>) -> Router {
        Router::new()
            .route(
                "/api/machine/enroll",
                post(enroll).layer(DefaultBodyLimit::max(16384)),
            )
            .route("/api/machine/connect", get(connect))
            .with_state(self)
    }

    pub fn stopping(&self) -> bool {
        self.draining.load(std::sync::atomic::Ordering::Acquire)
            || self.outgoing.try_read().is_err()
    }

    // Keep authorities and dispatch alive until admitted gateway requests
    // have sent their replies. Never wait indefinitely for a stuck program.
    pub(super) async fn drain_gateway(&self) {
        self.draining
            .store(true, std::sync::atomic::Ordering::Release);
        let until = tokio::time::Instant::now() + Duration::from_secs(1);
        while self.peers.values().any(|p| p.link.gateway_pending()) {
            if tokio::time::Instant::now() >= until {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn serve(self: &Arc<Self>, io: Socket, idle_renewal: bool) -> Result<()> {
        let connecting = std::time::Instant::now();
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
        let (ws, text) = tokio::time::timeout_at(deadline, hello_frame(io, &sent)).await??;
        let (tx, mut rx) = oneshot::channel();
        let ws = Arc::new(Mutex::new(wire::Wire::new(ws)));
        let socket = ws.clone();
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
        let name: Arc<str> = hello.machine_id.as_str().into();
        let (session, access) = spawn_blocking(move || {
            // An unproven challenger must never evict the live connection.
            let (access, key) = keys.check(&challenge, &hello)?;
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
                for r in &peer.routes {
                    r.clear_line();
                }
            }
            let id = peer
                .link
                .connect(
                    Controls {
                        floor: floor::Floor::open(peer.policy.as_ref(), &key, &challenge.id),
                        challenge: Some(sent),
                        socket,
                        _closed: tx,
                    },
                    challenge,
                    now() as i64,
                )
                .map_err(|_| anyhow::anyhow!("link unavailable"))?;
            peer.link
                .receive(id, &text, now() as i64)
                .map_err(|_| anyhow::anyhow!("proof refused"))?;
            for route in &peer.routes {
                route.workspaces(&hello.workspaces);
                if let Some(m) = route.memory_service().and_then(|s| s.memory.as_ref()) {
                    m.installed.store(
                        hello.plugins.iter().any(|p| {
                            p.plugin_id == "zion"
                                && p.plugin_kind == machine_wire::PluginKind::MemoryBackend
                                && p.state == machine_wire::PluginInstallationState::Active
                        }),
                        std::sync::atomic::Ordering::Relaxed,
                    );
                }
            }
            for login in peer.routes.iter().filter_map(Route::login) {
                login.disconnected();
                login.inventory(&hello.plugins);
                login.recipient(hello.encryption_public_key.as_deref());
            }
            state.recipient = hello.encryption_public_key.clone();
            state.extensions = extensions::Inventory::from_hello(&hello);
            state.preparing.clear();
            state.searches.disconnected();
            state.generation = hello
                .components
                .iter()
                .find(|c| {
                    c.id.kind == machine_wire::ComponentKind::AcpRuntime
                        && c.state == machine_wire::ComponentState::Active
                })
                .map(|c| &c.generation)
                .filter(|id| {
                    id.len() <= 128
                        && id.starts_with(|c: char| c.is_ascii_alphanumeric())
                        && id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
                })
                .cloned();
            state.version = Some(hello.host_build).filter(|v| {
                !v.is_empty()
                    && v.len() <= 64
                    && v.bytes().all(|b| b.is_ascii_digit() || b".-+".contains(&b))
            });
            state.maximum = Some(hello.capacity.max_sessions);
            state.views.disconnected();
            state.programs.disconnected();
            state.translation = None;
            peer.browsers.connected(id, hello.browser);
            state.idle_renewal = idle_renewal;
            state.active = Some(id);
            drop(state);
            Ok::<_, anyhow::Error>((Session { peer, id }, access))
        })
        .await??;
        if let Some(traces) = &self.traces {
            traces.emit(
                None,
                timings::runtime::Stage::Connect,
                timings::runtime::ResultCode::Ok,
                connecting,
            );
        }
        let mut refresh = session.refresh()?;
        let revoked = access.revoked();
        tokio::pin!(revoked);
        let mut deadline = tokio::time::Instant::now() + SILENCE;
        // A live Machine sends heartbeats, so this is looked at often enough.
        while !ws.lock().unwrap().stuck(SILENCE) {
            tokio::select! {
                biased;
                _=&mut revoked=>break,
                _=tokio::time::sleep_until(deadline)=>break,
                _=&mut rx=>break,
                _=async { if let Some(at)=refresh {tokio::time::sleep_until(at).await} else {std::future::pending::<()>().await} }=>{refresh=session.refresh()?},
                moved=poll_fn(|cx|ws.lock().unwrap().drain(cx))=>{if moved.is_err(){break}},
                frame=poll_fn(|cx|ws.lock().unwrap().next(cx))=>{
                    match frame {
                        Some(Ok(Message::Text(text)))=>{
                            deadline=tokio::time::Instant::now()+SILENCE;
                            let floor=text.starts_with(machine_link::FLOOR_PREFIX);
                            let peer=session.peer.clone();
                            let id=session.id;
                            let host=self.clone();let name=name.clone();
                            let relay=self.memory.clone();let home=self.memory_home.as_ref().and_then(|m|self.peers.get(m).cloned());
                            spawn_blocking(move||{
                                let mut state=peer.presence.lock().unwrap();
                                if state.active!=Some(id){return Err(Error::Stale)}
                                peer.link.receive(id,&text,now() as i64)?;
                                if floor {for route in &peer.routes {route.wake();}return Ok(())}
                                if host.reclaimed(&peer,id,&text)? {return Ok(())}
                                let decoded=machine_wire::decode(&text);
                                if let Ok(MachineFrame::Event{event:event @ (machine_wire::MachineEvent::MemoryRelayRequest{..}|machine_wire::MachineEvent::MemoryRelayResponse{..})})=decoded {
                                    drop(state);relay.event(home,peer,id,event); return Ok(())
                                }
                                if let Ok(MachineFrame::Event{event})=&decoded {
                                    if peer.browsers.received(event) {return Ok(())}
                                    if state.extensions.receive(event) {return Ok(())}
                                    if documents::answered(&mut state.translation,event){return Ok(())}
                                    if state.searches.answered(event) || state.views.answered(event) || state.programs.answered(event) {return Ok(())}
                                    if let Some(work)=workspace::response(&mut state.preparing,event)? {
                                        work.wake_dispatch();
                                        return Ok(())
                                    }
                                    for one in &host.shared {let _=one.wiped(&name,event);}
                                    for route in &peer.routes {
                                        if let Some(login)=route.login(){let _=login.receive(route,event,&text,&|c|route.send_login(&peer.link,id,c));}
                                    }
                                }
                                if let Ok(MachineFrame::Runtime{frame})=decoded{
                                    if let Some(traces)=&host.traces && let machine_wire::Frame::WorkerEvent{session_id,diagnostics,..}=&frame {
                                        traces.diagnostics(session_id,diagnostics);
                                    }
                                    if matches!(frame,machine_wire::Frame::Welcome{..}) {
                                        if state.away.is_some(){state.connected_since=now();state.stable_since=Some(std::time::Instant::now());}
                                        state.away=None;
                                        for one in &host.shared {one.reconnected(&name);}
                                        for login in peer.routes.iter().filter_map(Route::login){
                                            let _=login.reconnect(&|c|peer.link.login(id,c).is_ok());
                                        }
                                    }
                                    // The owning journal already scheduled the text. Do not
                                    // run recovery on every account for every word.
                                    if !matches!(&frame,machine_wire::Frame::WorkerEvent{event,..} if crate::join::chunk(event)) {
                                        for route in &peer.routes {route.wake();}
                                    }
                                }
                                Ok::<_,Error>(())
                            }).await?.map_err(|_|anyhow::anyhow!("link closed"))?;
                            if floor {refresh=session.refresh()?}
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

struct Session {
    peer: Arc<Peer>,
    id: Connection,
}
impl Session {
    fn refresh(&self) -> Result<Option<tokio::time::Instant>> {
        Ok(self
            .peer
            .link
            .refresh_floor(self.id)
            .map_err(|_| anyhow::anyhow!("floor channel closed"))?
            .map(|d| tokio::time::Instant::now() + d))
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let mut state = self.peer.presence.lock().unwrap();
        if state.active == Some(self.id) {
            let _ = self.peer.link.disconnect(self.id);
            for r in &self.peer.routes {
                r.clear_line();
            }
            for login in self.peer.routes.iter().filter_map(Route::login) {
                login.disconnected()
            }
            state.active = None;
            self.peer.browsers.disconnected();
            state.searches.disconnected();
            state.views.disconnected();
            state.programs.disconnected();
            state.translation = None;
            state.away.get_or_insert_with(now);
        }
    }
}
async fn enroll(
    State(host): State<Arc<Machines>>,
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
async fn hello_frame(
    io: Socket,
    challenge: &str,
) -> Result<(WebSocketStream<wire::Gated<Socket>>, String)> {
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
    let mut ws = WebSocketStream::from_partially_read(
        wire::Gated::new(io),
        prefix,
        Role::Server,
        Some(wire::config()),
    )
    .await;
    let Some(Ok(Message::Text(text))) = ws.next().await else {
        anyhow::bail!("expected hello")
    };
    Ok((ws, text.to_string()))
}

async fn connect(State(host): State<Arc<Machines>>, mut request: Request) -> impl IntoResponse {
    if host.db.needs_review() || *host.stop.borrow() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let idle_renewal = request
        .headers()
        .get("x-matrix-idle-renewal")
        .is_some_and(|h| h == "1");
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
                    let _=host.serve(TokioIo::new(io), idle_renewal).await;
                }
            }=>{},
        }
    });
    response
}
