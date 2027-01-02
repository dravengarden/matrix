// What a session reads and changes through the routes of the page, in the
// name of its owner.
use super::*;

/// Every setting behind these operations.
fn offered(v: &mut Value) {
    for flag in [
        "settings_about",
        "settings_capacity",
        "settings_maintenance",
        "settings_observability",
        "settings_evals",
        "settings_upgrades",
    ] {
        v[flag] = json!(true);
    }
}

impl Rig {
    /// The whole answer of one old read.
    async fn page(&mut self, name: &str, input: Value) -> Result<Value> {
        let args = json!({"name":name,"input":input,"selection":{"limit":200,"chars":4000,"describe":false}});
        let answer = self.ask("n-a", "", "control.read", args).await?;
        ensure!(answer["state"] == "ok", "{name} {answer}");
        Ok(answer["value"]["page"]["data"].clone())
    }
    async fn page_code(&mut self, name: &str, input: Value) -> Result<String> {
        let args = json!({"name":name,"input":input,"selection":{"limit":200,"describe":false}});
        let answer = self.ask("n-a", "", "control.read", args).await?;
        Ok(answer["error"]["code"].as_str().unwrap_or("ok").to_owned())
    }
    /// The browser of the person.
    async fn browser(&self, path: &str, body: Option<Value>) -> Result<(u16, String)> {
        let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
        let body = body.map(|body| body.to_string());
        self.host.request(path, body.as_deref(), &headers).await
    }
}

#[tokio::test]
#[ignore = "staged service"]
async fn diagnostics_show_codes_and_states_and_no_text() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), offered).await?;
    let now = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis(),
    )?;
    let fault = |index: u64, code: &str| {
        json!({"index":index,"ts_ms":now - 1000 * index,
            "code":code.replace('.', "_dot_"),"level":"warning"})
    };
    let batch = json!({"digest":"a".repeat(64),"surface":"desktop","build":"v1","items":[
        fault(0, "network.http_failed"),fault(1, "network.http_failed"),
        fault(2, "delivery.anomaly.timeout")]});
    let (status, text) = r.browser("/v1/settings/ui-history", Some(batch)).await?;
    ensure!(status == 204, "{status} {text}");
    r.ledger("UPDATE service_activity SET title='secret plan'")?;

    let all = r.page("diagnostics.ui_anomalies", json!({})).await?;
    assert_eq!(all["items"].as_array().map(Vec::len), Some(3), "{all}");
    assert_eq!(all["items"][0]["code"], "network.http_failed");
    let query = json!({"query":{"code_prefix":"network.","limit":1}});
    let first = r.page("diagnostics.ui_anomalies", query).await?;
    assert_eq!(first["omitted_items"], 1, "{first}");
    let query = json!({"query":{"code_prefix":"network.","limit":1,"cursor":first["next_cursor"]}});
    let second = r.page("diagnostics.ui_anomalies", query).await?;
    assert_eq!(second["omitted_items"], 0, "{second}");
    assert_ne!(first["items"][0]["ts_ms"], second["items"][0]["ts_ms"]);

    let overview = r
        .page(
            "diagnostics.observability_overview",
            json!({"query":{"window":"2h"}}),
        )
        .await?;
    assert_eq!(overview["anomaly_rollups"][0]["count"], 2, "{overview}");
    assert_eq!(overview["coverage_status"], "incomplete");

    // All three are of today, and a digest is of a finished day.
    let today = now / 86_400_000;
    let digest = r.page("diagnostics.signal_digest", json!({})).await?;
    assert_eq!(digest["day"], today - 1, "{digest}");
    assert_eq!(digest["coverage_complete"], false);
    let early = json!({"query":{"day":today}});
    let early = r.page("diagnostics.signal_digest", early).await?;
    assert_eq!(early["status"], "no_digest", "{early}");
    let past = |index: u64, code: &str| {
        json!({"index":index,"ts_ms":(today - 1) * 86_400_000 + 1000 * index,
            "code":code.replace('.', "_dot_"),"level":"error"})
    };
    let batch = json!({"digest":"b".repeat(64),"surface":"desktop","build":"v1","items":[
        past(0, "network.http_failed"),past(1, "delivery.anomaly.timeout"),past(2, "delivery.anomaly.timeout")]});
    let (status, text) = r.browser("/v1/settings/ui-history", Some(batch)).await?;
    ensure!(status == 204, "{status} {text}");
    let query = json!({"query":{"day":today - 1,"limit":1}});
    let digest = r.page("diagnostics.signal_digest", query).await?;
    assert_eq!(digest["finding_count"], 2, "{digest}");
    assert_eq!(digest["findings"][0]["count"], 2, "{digest}");
    assert_eq!(digest["next_offset"], 1);
    let perf = json!({"query":{"kind":"catalog"}});
    let perf = r.page("diagnostics.perf", perf).await?;
    assert_eq!(perf["coverage"]["available"], false, "{perf}");

    // Without a fault from before the week nobody knows how complete it is.
    assert!(digest["findings"][0]["previous_7d"].is_null(), "{digest}");
    assert_eq!(
        digest["findings"][0]["flags"],
        json!(["new_in_retained_evidence"])
    );
    for (name, days) in [("c", 3), ("d", 9)] {
        let digest = name.repeat(64);
        let batch = json!({"digest":digest,"surface":"desktop","build":"v1",
            "items":[fault(0, "network.http_failed")]});
        let (status, text) = r.browser("/v1/settings/ui-history", Some(batch)).await?;
        ensure!(status == 204, "{status} {text}");
        let at = now - days * 86_400_000;
        rusqlite::Connection::open(root.path().join("ledger").join("ui-history.sqlite"))?.execute(
            "UPDATE ui SET at=?1,body=CAST(json_set(CAST(body AS TEXT),'$.item.ts_ms',?1) AS BLOB) WHERE digest=?2",
            (at, digest),
        )?;
    }
    let digest = r.page("diagnostics.signal_digest", json!({})).await?;
    let found = |code: &str| {
        let all = digest["findings"].as_array().into_iter().flatten();
        all.into_iter()
            .find(|f| f["code"] == code)
            .map(|f| (f["previous_7d"].clone(), f["flags"].clone()))
    };
    assert_eq!(
        found("network.http_failed"),
        Some((json!(1), json!([]))),
        "{digest}"
    );
    assert_eq!(
        found("delivery.anomaly.timeout"),
        Some((json!(0), json!(["new_code"])))
    );

    let metrics = r.page("diagnostics.metrics", json!({})).await?;
    assert_eq!(metrics["sessions_live"], 2, "{metrics}");
    assert_eq!(metrics["machines_online"], 1);
    ensure!(metrics["db_bytes"].as_u64().is_some_and(|n| n > 0));
    let release = r.page("diagnostics.upgrade_overview", json!({})).await?;
    assert_eq!(release["summary"]["machines_total"], 1, "{release}");
    assert_eq!(release["trailing_sessions"]["total"], 0);

    // Both sessions work, so none needs attention.
    for name in ["diagnostics.incidents", "diagnostics.logs"] {
        let quiet = r.page(name, json!({})).await?;
        let rows = quiet.as_array().or(quiet["items"].as_array());
        assert_eq!(rows.map(Vec::len), Some(0), "{quiet}");
    }
    assert_eq!(
        r.page_code("diagnostics.log", json!({"id":"n-a.1.start_held"}))
            .await?,
        "not_found"
    );
    let registry = r.page("evals.registry", json!({})).await?;
    assert_eq!(registry["metrics"][0]["id"], "session.start_attention");
    let metric = json!({"query":{"metric":"session.start_attention","dim":"provider"}});
    let drill = r.page("evals.drilldown", metric).await?;
    assert_eq!(drill["rows"][0]["n_units"], 2, "{drill}");
    let sides =
        json!({"query":{"metric":"session.start_attention","a_window":"1d","b_window":"7d"}});
    let compared = r.page("evals.compare", sides).await?;
    assert_eq!(compared["difference"]["estimate"], 0.0, "{compared}");
    for name in ["evals.overview", "evals.health"] {
        r.page(name, json!({})).await?;
    }
    for name in ["evals.metric", "evals.exemplars"] {
        r.page(name, json!({"query":{"metric":"session.start_attention"}}))
            .await?;
    }
    for answer in [&all, &overview, &metrics, &release, &drill] {
        ensure!(!answer.to_string().contains("secret plan"), "{answer}");
    }
    for (name, input) in [
        (
            "diagnostics.ui_anomalies",
            json!({"query":{"window":"40d"}}),
        ),
        ("diagnostics.ui_anomalies", json!({"query":{"text":"x"}})),
        ("diagnostics.logs", json!({"query":{"limit":0}})),
        ("diagnostics.perf", json!({"query":{"kind":"top"}})),
        (
            "diagnostics.signal_digest",
            json!({"query":{"day":"today"}}),
        ),
        ("evals.metric", json!({"query":{"metric":"other"}})),
    ] {
        assert_eq!(
            r.page_code(name, input).await?,
            "invalid_argument",
            "{name}"
        );
    }
    r.host.stop().await
}
