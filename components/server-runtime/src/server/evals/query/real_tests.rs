//! The whole way of a fact with a real `vela`: from the ledger to a collector,
//! and back through each read. Run it with
//! `just test-rust-filter evals_with_a_real_vela --run-ignored all`.

use std::process::{Child, Command, Stdio};

use super::tests::{cache_registry, mean_registry, run_with};
use super::*;
use crate::server::Store;
use crate::server::evals::vela::{Answer, Copy, LANE, ask};
use crate::server::evals::{
    compare::Compare, drilldown::Drilldown, metric::Metric, overview::Overview,
};
use crate::store::eval_facts::{EVAL_DAY_MS, EvalFact, EvalLane, EvalsMode, Family};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn program() -> std::path::PathBuf {
    std::env::var_os("MATRIX_TEST_VELA_BIN").map_or_else(|| "vela".into(), Into::into)
}

async fn serve(dir: &std::path::Path) -> (Server, String) {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config = format!(
        "machine = \"test\"\n[server]\nhttp_listen = \"127.0.0.1:{port}\"\n\
         [storage]\ndata_dir = \"{}\"\n\
         [[streams]]\nservice = \"matrix-evals\"\nsignal = \"logs\"\nmax_age = \"365d\"\nsync_interval = \"0s\"\n",
        dir.join("data").display()
    );
    std::fs::write(dir.join("vela.toml"), config).unwrap();
    let mut server = Server(
        Command::new(program())
            .arg("serve")
            .arg("--config")
            .arg(dir.join("vela.toml"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    for _ in 0..200 {
        assert!(server.0.try_wait().unwrap().is_none(), "vela serve ended");
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return (server, format!("http://127.0.0.1:{port}"));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("vela serve did not listen");
}

/// The same turns as in the other fixtures, and one that names no session.
fn turns(day: i64, count: i64) -> Vec<EvalFact> {
    let turn = |n: i64| {
        let mut fact =
            EvalFact::new(Family::Turn, EvalLane::Projector, day + 100, &(day, n)).unwrap();
        let origin = if n % 3 == 2 {
            "automation"
        } else {
            "interactive"
        };
        fact.envelope.session_id = Some(format!("fixture-{n}"));
        fact.envelope.session_created_at_ms = Some(1);
        fact.envelope.session_origin = Some(origin.into());
        fact.envelope.provider = Some(if n % 2 == 0 { "codex" } else { "claude" }.into());
        let read = if n % 3 == 0 { 3 } else { 1 };
        fact.measures.insert("cache_read".into(), read);
        fact.measures.insert("uncached_input".into(), 4 - read);
        fact
    };
    let mut all: Vec<_> = (0..count).map(turn).collect();
    let mut nobody = turn(count);
    nobody.envelope.session_id = None;
    all.push(nobody);
    all
}

#[tokio::test]
#[ignore = "requires a vela program; MATRIX_TEST_VELA_BIN names one that is not in PATH"]
async fn evals_with_a_real_vela() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let dir = tempfile::tempdir().unwrap();
    let (_server, url) = serve(dir.path()).await;
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    store.set_evals_mode(EvalsMode::Monitor);
    let day = crate::store::eval_facts::eval_day_start(chrono::Utc::now().timestamp_millis());
    for at in [day, day - 7 * EVAL_DAY_MS] {
        store.insert_eval_facts(&turns(at, 12)).await.unwrap();
    }
    let copy = Copy::new(&url).unwrap();
    assert!(!copy.step(&store, i64::MAX).await.unwrap());
    assert_eq!(store.eval_unsent_facts(LANE).await.unwrap().facts, 0);

    let vela = Reader::new(program(), dir.path().join("data"));
    let later = chrono::Utc::now().timestamp_millis() + 120_000;
    let (fact_id, observed_at_ms) = store.eval_sent_fact(LANE, later).await.unwrap().unwrap();
    let mut anchor = Anchor {
        fact_id,
        observed_at_ms,
    };
    let registry = std::sync::Arc::new(cache_registry());
    let hit = "metric=evals-cache/cache_hit_ratio";

    let all = run_with::<Overview>(&registry, "", &vela, Some(&anchor)).await;
    let all = all.unwrap();
    let metrics = all["domains"][0]["metrics"].as_array().unwrap();
    let row = metrics
        .iter()
        .find(|row| row["metric"] == "evals-cache/cache_hit_ratio")
        .unwrap();
    assert_eq!(
        (&row["estimate"], &row["n_units"]),
        (&json!(0.5), &json!(8))
    );
    assert_eq!(row["delta"]["estimate"], 0.0);
    assert_eq!(row["excluded"]["no_session_identity"], 1);

    let query = format!("{hit}&window=1d&granularity=hour&by=provider&include=all");
    let one = run_with::<Metric>(&registry, &query, &vela, Some(&anchor)).await;
    let one = one.unwrap();
    assert_eq!(one["summary"]["estimate"], 0.5);
    assert_eq!(one["series"].as_array().unwrap().len(), 2);

    let query = format!("{hit}&window=1d&dim=provider&a=codex&b=claude");
    let two = run_with::<Compare>(&registry, &query, &vela, Some(&anchor)).await;
    assert_eq!(two.unwrap()["a"]["n_units"], 4);
    let query = format!("{hit}&window=1d&dim=provider");
    let rows = run_with::<Drilldown>(&registry, &query, &vela, Some(&anchor)).await;
    assert_eq!(rows.unwrap()["rows"].as_array().unwrap().len(), 2);

    let mean = std::sync::Arc::new(mean_registry());
    let metric = mean.metric("evals-cache/cache_read_per_session").unwrap();
    let bounds = Bounds::new(day, day + EVAL_DAY_MS);
    let term = &metric.declaration.numerator;
    let statement = matching_sessions(metric, term, &Filters::default(), None, bounds).unwrap();
    let deadline = Instant::now() + DEADLINE;
    let Answer::Complete(rows) = ask(&vela, &statement, deadline).await.unwrap() else {
        panic!("eight sessions fit into one answer");
    };
    assert_eq!(rows.len(), 8);
    assert_eq!(rows[0][2..], [json!(1), json!(day + 100), json!(day + 100)]);

    // The buckets of the histogram are those of `u64::bit_width`.
    let values = [0_i64, 1, 2, 3, 4, 281_474_976_710_655, 281_474_976_710_656];
    let all = values
        .map(|value| format!("SELECT {value} AS v"))
        .join(" UNION ALL ");
    let statement = format!(
        "SELECT v, {} FROM (SELECT v, {} AS e FROM ({all}))",
        sql::BITS,
        sql::EXPONENT
    );
    let Answer::Complete(rows) = ask(&vela, &statement, deadline).await.unwrap() else {
        panic!("seven rows fit into one answer");
    };
    assert_eq!(rows.len(), values.len());
    for row in rows {
        let value = row[0].as_u64().unwrap();
        assert_eq!(row[1], value.bit_width(), "{value}");
    }

    // An empty store, and one that lost a fact, do not count as zero.
    anchor.fact_id = "0".repeat(32);
    let lost = run_with::<Overview>(&registry, "", &vela, Some(&anchor)).await;
    assert_eq!(lost.unwrap_err(), Failure::VELA_INCOMPLETE);
}
