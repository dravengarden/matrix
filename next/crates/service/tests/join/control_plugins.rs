// An agent removes an extension as the person does in the page, once.
use super::*;

fn digest(v: &Value) -> String {
    format!("sha256:{:x}", Sha256::digest(v.to_string()))
}
fn generation() -> String {
    format!("sha256:{}", "1".repeat(64))
}
fn revision() -> String {
    format!("installation-{}", "a".repeat(64))
}

/// The Machine has `demo`. It says what became of a removal once the test tells it.
pub fn answer(c: &Value, seen: &mut Vec<String>) -> Option<Value> {
    let id = &c["request_id"];
    if c["command"] == "observe_plugin_installation" {
        let q = &c["query"];
        // In the order of the fields of the query.
        let text = format!(
            r#"{{"schema":1,"service_id":{},"machine_id":{},"plugin_id":{}}}"#,
            q["service_id"], q["machine_id"], q["plugin_id"]
        );
        let query = format!("sha256:{:x}", Sha256::digest(text));
        let target =
            json!({"state":"installed","revision":revision(),"generation_digest":generation()});
        return Some(json!({"event":"plugin_installation_target","request_id":id,
            "observation":{"state":"observed","query_digest":query,"admission_enabled":true,"target":target}}));
    }
    let asks = c["command"] == "query_plugin_uninstall_step";
    if !asks {
        seen.push(format!("uninstall {}", c["step"]["operation_id"]));
    }
    let outcome = match asks {
        true if seen.iter().any(|s| s == "refused") => {
            json!({"state":"rejected","reason":"target_changed"})
        }
        false if seen.iter().any(|s| s == "refused") => json!({"state":"applied"}),
        _ => return None,
    };
    let step: machine_wire::removal::UninstallStep =
        serde_json::from_value(c["step"].clone()).ok()?;
    let digest = format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(&step).ok()?)
    );
    let receipt = json!({"step":step,"request_digest":digest,"outcome":outcome});
    Some(
        json!({"event":"plugin_uninstall_step","request_id":id,"observation":{
        "admission_enabled":true,"result":{"state":"found","receipt":receipt}}}),
    )
}

impl Rig {
    async fn has(&mut self) -> Result<()> {
        let row = |id: &str, kind: &str| {
            json!({"plugin_id":id,"plugin_version":"1","plugin_kind":kind,"generation_digest":generation(),
            "installation_revision":revision(),"contract_fingerprint":digest(&json!("c")),"state":"active",
            "active_session_leases":0,"replica_state":"absent","materialization_state":"not_installed"})
        };
        let plugins = [
            row("demo", "workspace_extension"),
            row("codex", "agent_provider"),
        ];
        let event = json!({"event":"plugin_inventory","observed_at_ms":1,"plugins":plugins});
        let event = json!({"type":"event","event":event});
        self.ws
            .send(Message::Text(event.to_string().into()))
            .await?;
        self.pump(300).await
    }
    async fn plugin(&mut self, op: &str, name: &str, plugin: &str, body: Value) -> Result<Value> {
        let mut input = json!({"machine":"fixture","plugin":plugin});
        if !body.is_null() {
            input["body"] = body;
        }
        self.apply(op, json!({"name":name,"input":input})).await
    }
    async fn history(&mut self, name: &str) -> Result<Value> {
        let input = json!({"machine":"fixture","plugin":"demo"});
        let args = json!({"name":name,"input":input,"selection":{"describe":false}});
        Ok(self.ask("n-a", "", "control.read", args).await?["value"]["page"]["data"].clone())
    }
}

#[tokio::test]
#[ignore = "staged service"]
async fn an_agent_removes_an_extension_once_and_only_from_a_machine_that_reaches_all() -> Result<()>
{
    for reach in [json!([]), json!(["fixture"])] {
        let root = tempfile::tempdir()?;
        let pin = crate::extension_start::package(root.path(), false, false)?;
        let mut r = ready(root.path(), |v| {
            v["extension_catalog"] = json!([pin]);
            v["agent_reach"] = reach.clone();
        })
        .await?;
        r.has().await?;
        let plan = "plugins.uninstall_plan";
        let plan_of = plan;
        if reach == json!([]) {
            let far = r.plugin("far", plan, "demo", Value::Null).await?;
            assert_eq!(far["error"]["code"], "machine_scope_denied", "{far}");
            r.host.stop().await?;
            continue;
        }
        let own = r.plugin("own", plan, "codex", Value::Null).await?;
        assert_eq!(own["error"]["code"], "provider_refused", "{own}");
        let input =
            json!({"machine":"fixture","plugin":"demo","version":"1","digest":generation()});
        let install = json!({"name":"plugins.install","input":input});
        let install = r.apply("install", install).await?;
        assert_eq!(install["error"]["code"], "capability_disabled", "{install}");

        let plan = r.plugin("plan", plan, "demo", Value::Null).await?;
        let id = plan["value"]["result"]["plan_id"].clone();
        ensure!(id.is_string(), "{plan}");
        // The Machine gets the command and its answer is lost with the service.
        let body = json!({"plan_id":id});
        let input = json!({"machine":"fixture","plugin":"demo","body":body});
        let mut action = invoke(
            "control.apply",
            json!({"name":"plugins.uninstall","input":input}),
        );
        action["operation"] = json!("remove");
        let g = r.grants["n-a"].clone();
        let ask = json!({"event":"managed_call","request_id":"lost","grant":g,"action":action});
        let ask = json!({"type":"event","event":ask});
        r.ws.send(Message::Text(ask.to_string().into())).await?;
        let sent = format!("uninstall {id}");
        r.until("no removal", |r| r.other.contains(&sent)).await?;
        r.host.child.kill().await?;
        r.host = Process::start_with(&r.cfg, Path::new(BIN)).await?;
        r.join(&["n-a"]).await?;
        r.granted().await?;
        r.has().await?;
        let again = r
            .plugin("remove", "plugins.uninstall", "demo", body)
            .await?;
        assert_eq!(again["value"]["status"], "pending", "{again}");
        let rows = r.history("plugins.operations").await?;
        assert_eq!(rows["operations"][0]["operation_id"], id, "{rows}");
        assert_eq!(rows["operations"][0]["phase"], "needs_attention", "{rows}");
        // Nothing else happens to it before the end of the first is known.
        let next = r.plugin("next", plan_of, "demo", Value::Null).await?;
        let body = json!({"plan_id":next["value"]["result"]["plan_id"]});
        let early = r.plugin("early", "plugins.uninstall", "demo", body).await?;
        assert_eq!(early["error"]["code"], "conflict", "{early}");
        r.other.push("refused".into());
        r.pump(12_000).await?;
        let end = r.control_receipt("remove").await?;
        assert_eq!(end["status"], "rejected", "{end}");
        let rows = r.history("plugins.operations").await?;
        assert_eq!(rows["operations"][0]["phase"], "aborted", "{rows}");
        assert_eq!(rows["requires_reconciliation"], false, "{rows}");
        ensure!(r.other.iter().filter(|c| **c == sent).count() == 1);
        let next = r.plugin("last", plan_of, "demo", Value::Null).await?;
        let body = json!({"plan_id":next["value"]["result"]["plan_id"]});
        let done = r.plugin("done", "plugins.uninstall", "demo", body).await?;
        assert_eq!(done["value"]["status"], "accepted", "{done}");
        r.host.stop().await?;
    }
    Ok(())
}
