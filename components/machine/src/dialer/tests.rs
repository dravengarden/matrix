use super::*;
use parking_lot::Mutex;
use tokio::time::advance;

const WIFI: NetworkContext = NetworkContext { on_cellular: false };
const CELL: NetworkContext = NetworkContext { on_cellular: true };
const EDGE: &str = "hawk-edge.stormbird.xyz";
const LAN: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(192, 168, 1, 1));

#[derive(Clone, Copy)]
enum Outcome {
    Healthy(u64),
    Failed,
    Silent,
    WrongPeer,
}
use Outcome::*;

struct Mock {
    start: Instant,
    attempts: Mutex<Vec<(Leg, u64)>>,
    lan: Outcome,
    tailnet: Outcome,
    edge: Outcome,
    silent_session: Option<Leg>,
}

impl DialConnector for Mock {
    type Connection = Leg;

    async fn connect(&self, node: &NodeId, target: Target<'_>) -> Result<Authenticated<Leg>> {
        assert_eq!(node.0, "hawk");
        let (connection, outcome) = match target {
            Target::Lan(LAN) => (Leg::Lan, self.lan),
            Target::Lan(_) => (Leg::Lan, Healthy(1)),
            Target::Tailnet(_) => (Leg::Tailnet, self.tailnet),
            Target::CloudflareEdge(host) => {
                assert_eq!(host, EDGE);
                (Leg::CloudflareEdge, self.edge)
            }
        };
        self.attempts
            .lock()
            .push((connection, self.start.elapsed().as_millis() as u64));
        let peer = match outcome {
            Healthy(ms) => {
                if ms > 0 {
                    sleep(Duration::from_millis(ms)).await;
                }
                node.clone()
            }
            Failed => anyhow::bail!("unreachable"),
            Silent => std::future::pending().await,
            WrongPeer => NodeId("falcon".into()),
        };
        Ok(Authenticated { peer, connection })
    }

    async fn probe(&self, connection: &Leg) -> Result<()> {
        if self.silent_session.as_ref() == Some(connection) {
            std::future::pending().await
        } else {
            Ok(())
        }
    }
}

fn fixture(lan: Outcome, tailnet: Outcome) -> MatrixDialer<Mock> {
    MatrixDialer::new(
        NodeId("hawk".into()),
        NodeEndpoints {
            lan_ips: vec![LAN],
            tailnet_ip: Some([100, 64, 1, 2].into()),
            edge_hostname: Some(EDGE.into()),
        },
        Mock {
            start: Instant::now(),
            attempts: Mutex::default(),
            lan,
            tailnet,
            edge: Healthy(0),
            silent_session: None,
        },
    )
    .unwrap()
}

#[tokio::test(start_paused = true)]
async fn wifi_lan_wins_in_under_five_ms_and_stays_active() {
    let mut d = fixture(Healthy(3), Healthy(0));
    assert_eq!(*d.dial(WIFI).await.unwrap(), Leg::Lan);
    assert!(d.connector.start.elapsed() < Duration::from_millis(5));
    assert!(!d.check_liveness(WIFI).await.unwrap());
    assert_eq!(*d.dial(WIFI).await.unwrap(), Leg::Lan);
    assert_eq!(d.probe_preferred(WIFI).await, None);
    assert_eq!(*d.connector.attempts.lock(), [(Leg::Lan, 0)]);
}

#[tokio::test(start_paused = true)]
async fn blackhole_or_ip_collision_yields_to_tailnet_at_200_ms() {
    for outcome in [Silent, WrongPeer] {
        let mut d = fixture(outcome, Healthy(0));
        assert_eq!(*d.dial(WIFI).await.unwrap(), Leg::Tailnet);
        assert_eq!(
            *d.connector.attempts.lock(),
            [(Leg::Lan, 0), (Leg::Tailnet, 200)]
        );
    }
}

#[tokio::test(start_paused = true)]
async fn lan_still_competes_after_head_start_and_races_all_hints() {
    for remote in [Healthy(100), Failed] {
        let mut d = fixture(Healthy(250), remote);
        d.connector.edge = Failed;
        assert_eq!(*d.dial(WIFI).await.unwrap(), Leg::Lan);
        assert_eq!(d.connector.attempts.lock()[1], (Leg::Tailnet, 200));
    }
    let mut d = fixture(Silent, Healthy(0));
    d.endpoints.lan_ips.push([192, 168, 1, 2].into());
    assert_eq!(*d.dial(WIFI).await.unwrap(), Leg::Lan);
    assert_eq!(*d.connector.attempts.lock(), [(Leg::Lan, 0); 2]);
}

#[tokio::test(start_paused = true)]
async fn cellular_never_touches_lan() {
    let mut d = fixture(Healthy(0), Healthy(0));
    assert_eq!(*d.dial(CELL).await.unwrap(), Leg::Tailnet);
    assert_eq!(*d.connector.attempts.lock(), [(Leg::Tailnet, 0)]);
}

#[tokio::test(start_paused = true)]
async fn absent_failed_or_silent_overlay_uses_only_the_home_edge() {
    use FallbackReason::*;
    for (route, reason, at) in [
        (None, TailnetAbsent, 0),
        (Some(Failed), TailnetFailed, 0),
        (Some(WrongPeer), TailnetFailed, 0),
        (Some(Silent), TailnetTimeout, 2000),
    ] {
        let mut d = fixture(Healthy(0), route.unwrap_or(Healthy(0)));
        if route.is_none() {
            d.endpoints.tailnet_ip = None;
        }
        assert_eq!(*d.dial(CELL).await.unwrap(), Leg::CloudflareEdge);
        assert_eq!(d.snapshot().fallback_reason, Some(reason));
        assert_eq!(
            d.connector.attempts.lock().last(),
            Some(&(Leg::CloudflareEdge, at))
        );
    }
}

#[tokio::test(start_paused = true)]
async fn wrong_or_unavailable_edge_never_becomes_active() {
    for outcome in [WrongPeer, Silent] {
        let mut d = fixture(Silent, Silent);
        d.connector.edge = outcome;
        assert!(d.dial(WIFI).await.is_err());
        assert_eq!(d.snapshot().active_leg, None);
        assert!(d.connector.start.elapsed() < Duration::from_secs(11));
    }
    let mut d = fixture(Failed, Failed);
    d.endpoints.edge_hostname = None;
    assert!(d.dial(WIFI).await.is_err());
    assert_eq!(d.connector.attempts.lock().len(), 2);
}

#[test]
fn only_exact_peer_edge_names_are_valid() {
    let hawk = NodeId("hawk".into());
    for host in [
        "wss://hawk-edge.stormbird.xyz",
        "hawk.stormbird.xyz",
        "127.0.0.1",
        "falcon-edge.stormbird.xyz",
        "hawk-edge.stormbird.xyz/path",
    ] {
        assert!(validate_edge(&hawk, host).is_err());
    }
    assert!(validate_edge(&NodeId("ovh".into()), EDGE).is_err());
    assert!(validate_edge(&NodeId("falcon".into()), "falcon-edge.stormbird.xyz").is_ok());
}

#[tokio::test(start_paused = true)]
async fn half_open_session_times_out_in_ten_seconds_and_recovers_inside_retention() {
    let mut d = fixture(Silent, Healthy(0));
    d.dial(WIFI).await.unwrap();
    d.connector.silent_session = Some(Leg::Tailnet);
    d.connector.tailnet = Silent;
    let start = Instant::now();
    assert!(d.check_liveness(WIFI).await.unwrap());
    assert!(start.elapsed() < Duration::from_secs(30));
    assert_eq!(d.connector.attempts.lock()[2], (Leg::Lan, 10200));
    assert_eq!(
        serde_json::to_value(d.snapshot()).unwrap(),
        serde_json::json!({
            "node_id": "hawk", "active_leg": "cloudflare_edge", "last_probe_latency_ms": 10000,
            "consecutive_healthy_probes": 0, "fallback_reason": "liveness_timeout"
        })
    );
}

#[tokio::test(start_paused = true)]
async fn direct_recovery_does_not_report_an_edge_fallback() {
    for (network, expected) in [(WIFI, Leg::Lan), (CELL, Leg::Tailnet)] {
        let mut d = fixture(Healthy(0), Failed);
        assert_eq!(*d.dial(CELL).await.unwrap(), Leg::CloudflareEdge);
        d.connector.silent_session = Some(Leg::CloudflareEdge);
        d.connector.tailnet = Healthy(0);
        assert!(d.check_liveness(network).await.unwrap());
        assert_eq!(d.snapshot().active_leg, Some(expected));
        assert_eq!(d.snapshot().fallback_reason, None);
    }
}

#[tokio::test(start_paused = true)]
async fn failed_redial_preserves_the_liveness_reason_until_reconnected() {
    let mut d = fixture(Failed, Healthy(0));
    d.dial(CELL).await.unwrap();
    d.connector.silent_session = Some(Leg::Tailnet);
    d.connector.tailnet = Failed;
    d.connector.edge = Failed;
    assert!(d.check_liveness(CELL).await.is_err());
    assert_eq!(d.snapshot().active_leg, None);
    assert_eq!(
        d.snapshot().fallback_reason,
        Some(FallbackReason::LivenessTimeout)
    );
    d.connector.tailnet = Healthy(0);
    d.dial(CELL).await.unwrap();
    assert_eq!(d.snapshot().fallback_reason, None);
}

#[tokio::test(start_paused = true)]
async fn custom_heartbeat_budget_leaves_room_for_redial() {
    let mut d = fixture(Silent, Healthy(0));
    assert!(d.set_probe_timeout(Duration::ZERO).is_err());
    assert!(d.set_probe_timeout(Duration::from_secs(30)).is_err());
    d.set_probe_timeout(Duration::from_secs(1)).unwrap();
    d.dial(CELL).await.unwrap();
    d.connector.silent_session = Some(Leg::Tailnet);
    d.connector.tailnet = Failed;
    assert!(d.check_liveness(CELL).await.unwrap());
    assert_eq!(d.connector.start.elapsed(), Duration::from_secs(1));
    assert_eq!(d.snapshot().active_leg, Some(Leg::CloudflareEdge));
}

#[tokio::test(start_paused = true)]
async fn failback_needs_three_successes_even_after_a_minute_and_only_signals() {
    let mut d = fixture(Healthy(0), Failed);
    d.dial(CELL).await.unwrap();
    d.connector.tailnet = Healthy(0);
    assert_eq!(d.probe_preferred(CELL).await, None);
    advance(Duration::from_secs(60)).await;
    assert_eq!(d.probe_preferred(CELL).await, None);
    assert!(!d.check_liveness(CELL).await.unwrap());
    assert_eq!(d.probe_preferred(CELL).await, Some(Leg::Tailnet));
    assert_eq!(d.snapshot().consecutive_healthy_probes, 3);
    assert_eq!(*d.dial(CELL).await.unwrap(), Leg::CloudflareEdge);
    d.disconnect();
    assert_eq!(*d.dial(CELL).await.unwrap(), Leg::Tailnet);
    assert_eq!(d.snapshot().consecutive_healthy_probes, 0);
}

#[tokio::test(start_paused = true)]
async fn flapping_and_changes_of_preferred_leg_restart_the_window() {
    let mut d = fixture(Healthy(0), Failed);
    d.dial(CELL).await.unwrap();
    d.connector.tailnet = Healthy(0);
    assert_eq!(d.probe_preferred(CELL).await, None);
    advance(STABILITY).await;
    d.connector.tailnet = Failed;
    assert_eq!(d.probe_preferred(CELL).await, None);
    assert_eq!(d.snapshot().consecutive_healthy_probes, 0);
    d.connector.tailnet = Healthy(0);
    assert_eq!(d.probe_preferred(CELL).await, None);
    advance(STABILITY).await;
    assert_eq!(d.probe_preferred(WIFI).await, None);
    assert_eq!(d.snapshot().consecutive_healthy_probes, 1);
    advance(Duration::from_secs(59)).await;
    assert_eq!(d.probe_preferred(WIFI).await, None);
    assert_eq!(d.probe_preferred(WIFI).await, None);
    advance(Duration::from_secs(1)).await;
    assert_eq!(d.probe_preferred(WIFI).await, Some(Leg::Lan));
}
