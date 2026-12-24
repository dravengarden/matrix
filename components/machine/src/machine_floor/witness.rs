use super::{observation::*, *};
use crate::machine_auth::MachineIdentity;
use parking_lot::Mutex;
use std::{
    fs,
    net::UdpSocket,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::mpsc::UnboundedSender;
use tokio_tungstenite::tungstenite::Message;
type Writer = UnboundedSender<Message>;
// The connection and its monitor must both remain alive. A late probe on
// a replaced socket can update only its own permit.
struct Permit {
    writer: Writer,
    observed: Mutex<Option<Instant>>,
}
static ACTIVE: Mutex<Weak<Permit>> = Mutex::new(Weak::new());
impl Permit {
    fn valid(&self) -> bool {
        !self.writer.is_closed()
            && self
                .observed
                .lock()
                .is_some_and(|at| at.elapsed() < Duration::from_secs(90))
    }
    fn clear(&self) {
        *self.observed.lock() = None;
    }
}
pub(super) fn capable() -> bool {
    ACTIVE.lock().upgrade().is_some_and(|p| p.valid())
}
struct Monitor(Weak<Permit>);
impl Drop for Monitor {
    fn drop(&mut self) {
        if let Some(p) = self.0.upgrade() {
            p.clear();
        }
    }
}
// UDP connect performs a kernel route lookup without transmitting a packet.
pub(super) fn address() -> Result<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0")?;
    s.connect("1.1.1.1:443")?;
    match s.local_addr()?.ip() {
        std::net::IpAddr::V4(ip) => Ok(ip),
        _ => anyhow::bail!("unknown route"),
    }
}
type RouteSnapshot = (Ipv4Addr, bool, String);

/// Decide whether a netlink line (or EOF/error) from `ip monitor` represents
/// real route/floor drift and/or requires invalidating the current egress proof.
/// Harmless IPv6 RA lifetime renewals emit netlink address lines without changing
/// the observed IPv4 egress, global IPv6 route presence, boot ID, or floor file;
/// ignoring those avoids periodic invalidation blackouts while still failing
/// closed on monitor exit/error or any unreadable/changed route state.
fn monitor_event_outcome(
    monitor_alive: bool,
    previous: Option<&RouteSnapshot>,
    current: Option<&RouteSnapshot>,
) -> (bool, bool) {
    let drifted = previous.is_none() || current != previous;
    (drifted, !monitor_alive || drifted)
}

fn routes() -> Result<RouteSnapshot> {
    Floor::current()?;
    let v6 = fs::read_to_string("/proc/net/ipv6_route")?;
    let global = v6.lines().any(|line| {
        let fields: Vec<_> = line.split_whitespace().collect();
        fields.len() == 10
            && fields[9] != "lo"
            && (fields[1] == "00" || fields[0].starts_with(['2', '3']))
    });
    Ok((
        address()?,
        global,
        fs::read_to_string("/proc/sys/kernel/random/boot_id")?
            .trim()
            .into(),
    ))
}
pub(super) async fn probe() -> Result<()> {
    ensure!(cfg!(target_os = "linux"), "unsupported confinement");
    let status = tokio::time::timeout(
        Duration::from_secs(8),
        tokio::process::Command::new("systemd-run")
            .args([
                "--user",
                "--quiet",
                "--collect",
                "--wait",
                "--service-type=exec",
                PROPERTY,
                UNSET,
                "--",
            ])
            .arg(std::env::current_exe()?)
            .arg("__matrix-floor-probe")
            .kill_on_drop(true)
            .status(),
    )
    .await??;
    ensure!(status.success(), "machine_floor_failed_confinement");
    Ok(())
}
fn send(tx: &Writer, raw: &str) {
    let _ = tx.send(Message::Text(format!("{PREFIX}{raw}").into()));
}
// Serialize challenges per socket. Neither a failed probe nor a late reply
// from a retired writer can refresh the next connection.
pub(crate) struct Witness(
    Option<(
        tokio::sync::mpsc::Sender<String>,
        Arc<Permit>,
        Arc<AtomicBool>,
    )>,
);
impl Drop for Witness {
    fn drop(&mut self) {
        if let Some((_, permit, _)) = &self.0 {
            let mut active = ACTIVE.lock();
            if active.ptr_eq(&Arc::downgrade(permit)) {
                *active = Weak::new();
            }
        }
    }
}
impl Witness {
    pub(crate) fn start(identity: &MachineIdentity, epoch: &str, writer: &Writer) -> Self {
        if !configured() {
            return Self(None);
        }
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let permit = Arc::new(Permit {
            writer: writer.clone(),
            observed: Mutex::new(None),
        });
        let allow_google_refresh = Arc::new(AtomicBool::new(false));
        let weak = Arc::downgrade(&permit);
        *ACTIVE.lock() = weak.clone();
        super::p10_runtime::ensure_resident_watchdog_started();
        tokio::spawn(serve(
            identity.clone(),
            epoch.into(),
            writer.clone(),
            rx,
            Monitor(weak),
            Arc::clone(&allow_google_refresh),
        ));
        Self(Some((tx, permit, allow_google_refresh)))
    }
    pub(crate) fn respond(&self, value: &[u8]) {
        if let Some((tx, _, allow_google_refresh)) = &self.0 {
            if value == GOOGLE_REFRESH_CAP.as_bytes() {
                allow_google_refresh.store(true, Ordering::Relaxed);
                return;
            }
            if let Some(nonce) = value.strip_prefix(PREFIX.as_bytes())
                && nonce.len() == 32
                && nonce.iter().all(u8::is_ascii_hexdigit)
            {
                let _ = tx.try_send(String::from_utf8_lossy(nonce).into_owned());
            }
        }
    }
}

async fn observe(
    key: MachineIdentity,
    epoch: String,
    challenge: String,
) -> Result<(bool, bool, String)> {
    let capable = probe().await.is_ok();
    tokio::task::spawn_blocking(move || {
        let (ipv4_egress, global_ipv6_route, boot_id) = routes()?;
        let floor = Floor::current()?;
        let facts = Facts {
            authorized: floor.policy.authorization(ipv4_egress),
            ipv4_egress,
            global_ipv6_route,
            boot_id,
            observed_at_ms: chrono::Utc::now().timestamp_millis(),
            confinement_capable: capable,
            floor_file_digest: floor.digest.clone(),
        };
        let signature = key.sign(&facts.proof(&epoch, &challenge)?)?;
        Ok((
            capable,
            facts.authorized.google,
            serde_json::to_string(&Reply {
                challenge,
                facts,
                signature,
            })?,
        ))
    })
    .await?
}

async fn serve(
    key: MachineIdentity,
    epoch: String,
    tx: Writer,
    mut challenges: tokio::sync::mpsc::Receiver<String>,
    lifetime: Monitor,
    allow_google_refresh: Arc<AtomicBool>,
) {
    use tokio::io::{AsyncBufReadExt, BufReader};
    // A legacy Controller never requests this extension. Do not send it
    // unsolicited invalidations, including when the local policy is missing.
    while let Some(challenge) = challenges.recv().await {
        if let Some(p) = lifetime.0.upgrade() {
            p.clear();
        }
        let Ok(mut monitor) = tokio::process::Command::new("ip")
            .args(["monitor", "route", "address", "rule"])
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
        else {
            send(&tx, "");
            continue;
        };
        let Some(stdout) = monitor.stdout.take() else {
            send(&tx, "");
            continue;
        };
        let mut events = BufReader::new(stdout).lines();
        let mut changes = tokio::time::interval(Duration::from_millis(500));
        let previous = routes().ok();
        let mut next = challenge;
        let mut google = false;
        loop {
            let response = observe(key.clone(), epoch.clone(), next);
            tokio::pin!(response);
            let mut pending = true;
            let change = loop {
                tokio::select! {
                    biased;
                    _ = tx.closed() => return,
                    line = events.next_line() => {
                        let monitor_alive = matches!(line, Ok(Some(_)));
                        let current = routes().ok();
                        let (drifted, invalidate) =
                            monitor_event_outcome(monitor_alive, previous.as_ref(), current.as_ref());
                        if drifted {
                            let current_ip = address().ok();
                            let current_digest = super::current_floor_digest();
                            super::p10_runtime::on_local_drift_or_probe_failure(
                                true,
                                current_ip,
                                current_digest.as_deref(),
                            );
                        }
                        if invalidate {
                            break None;
                        }
                    }
                    _ = changes.tick() => {
                        let current = routes().ok();
                        let (drifted, _) =
                            monitor_event_outcome(true, previous.as_ref(), current.as_ref());
                        if drifted {
                            let current_ip = address().ok();
                            let current_digest = super::current_floor_digest();
                            super::p10_runtime::on_local_drift_or_probe_failure(
                                true,
                                current_ip,
                                current_digest.as_deref(),
                            );
                            break None;
                        }
                        if allow_google_refresh.load(Ordering::Relaxed)
                            && !pending
                            && let Some((ip, _, _)) = current.as_ref()
                            && let Some(authorized) = egress::google_authorized(*ip)
                            && google != authorized
                        {
                            google = authorized;
                            // A health transition never revokes the shared route permit.
                            // Only emit after the Controller advertised GOOGLE_REFRESH_CAP.
                            if tx.send(Message::Text(GOOGLE_REFRESH.into())).is_err() {
                                return;
                            }
                        }
                    }
                    value = &mut response, if pending => {
                        pending = false;
                        let Ok((capable, authorized_google, raw)) = value else {
                            let current_ip = address().ok();
                            let current_digest = super::current_floor_digest();
                            super::p10_runtime::on_local_drift_or_probe_failure(
                                false,
                                current_ip,
                                current_digest.as_deref(),
                            );
                            break None;
                        };
                        if !capable {
                            let current_ip = address().ok();
                            let current_digest = super::current_floor_digest();
                            super::p10_runtime::on_local_drift_or_probe_failure(
                                false,
                                current_ip,
                                current_digest.as_deref(),
                            );
                        }
                        let Some(p) = lifetime.0.upgrade() else { return };
                        if tx.send(Message::Text(format!("{PREFIX}{raw}").into())).is_err() { return; }
                        google = authorized_google;
                        *p.observed.lock() = capable.then(Instant::now);
                    }
                    challenge = challenges.recv() => {
                        let Some(challenge) = challenge else { return };
                        break Some(challenge);
                    }
                }
            };
            let Some(challenge) = change else { break };
            next = challenge;
        }
        if let Some(p) = lifetime.0.upgrade() {
            p.clear();
        }
        send(&tx, "");
    }
}

#[cfg(test)]
#[test]
fn witness_lifetime_and_monitor_fence_dispatch() {
    let (writer, rx) = tokio::sync::mpsc::unbounded_channel();
    let permit = Arc::new(Permit {
        writer,
        observed: Mutex::new(None),
    });
    assert!(!permit.valid());
    let monitor = Monitor(Arc::downgrade(&permit));
    *permit.observed.lock() = Some(Instant::now());
    assert!(permit.valid());
    drop(monitor);
    assert!(!permit.valid());
    *permit.observed.lock() = Some(Instant::now());
    drop(rx);
    assert!(!permit.valid());
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let allow = Arc::new(AtomicBool::new(false));
    let witness = Witness(Some((tx, permit.clone(), Arc::clone(&allow))));
    assert!(!allow.load(Ordering::Relaxed));
    witness.respond(GOOGLE_REFRESH_CAP.as_bytes());
    assert!(allow.load(Ordering::Relaxed));
    *ACTIVE.lock() = Arc::downgrade(&permit);
    drop(witness);
    assert!(ACTIVE.lock().upgrade().is_none());
}

#[cfg(test)]
#[test]
fn monitor_event_ignores_noop_ra_churn_but_fails_closed_on_drift_or_eof() {
    let base: RouteSnapshot = ("192.168.1.10".parse().unwrap(), true, "boot-1".into());
    let same: RouteSnapshot = ("192.168.1.10".parse().unwrap(), true, "boot-1".into());
    let new_ip: RouteSnapshot = ("192.168.1.12".parse().unwrap(), true, "boot-1".into());
    let v6_change: RouteSnapshot = ("192.168.1.10".parse().unwrap(), false, "boot-1".into());

    // Live monitor with identical route/floor snapshot (e.g. IPv6 RA valid_lft renewal).
    assert_eq!(
        monitor_event_outcome(true, Some(&base), Some(&same)),
        (false, false)
    );
    // Real IPv4 egress or global IPv6 route change drifts and invalidates.
    assert_eq!(
        monitor_event_outcome(true, Some(&base), Some(&new_ip)),
        (true, true)
    );
    assert_eq!(
        monitor_event_outcome(true, Some(&base), Some(&v6_change)),
        (true, true)
    );
    // Unreadable current or missing baseline fails closed.
    assert_eq!(monitor_event_outcome(true, Some(&base), None), (true, true));
    assert_eq!(monitor_event_outcome(true, None, Some(&same)), (true, true));
    assert_eq!(monitor_event_outcome(true, None, None), (true, true));
    // Monitor EOF/error invalidates without falsely claiming route drift when snapshot matches.
    assert_eq!(
        monitor_event_outcome(false, Some(&base), Some(&same)),
        (false, true)
    );
}
