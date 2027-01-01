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
