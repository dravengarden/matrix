//! Claim the operation before dispatch. A missing answer stays unknown even after restart.
use super::*;
pub(crate) const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS service_extension_operations(
    id TEXT PRIMARY KEY, machine TEXT NOT NULL, plugin TEXT NOT NULL, kind TEXT NOT NULL,
    version TEXT NOT NULL, digest TEXT NOT NULL, started INTEGER NOT NULL,
    completed INTEGER, receipt TEXT) STRICT";
pub(super) fn claim(db: &Journal, cmd: &Cmd) -> Result<String> {
    if db.write_with(|tx| claim_in(tx, cmd)).map_err(|_| UNKNOWN)? {
        Ok(match cmd {
            Cmd::InstallPluginStep { step, .. } => step.operation_id.clone(),
            Cmd::UninstallPluginStep { step, .. } => step.operation_id.clone(),
            _ => return Err(STALE),
        })
    } else {
        Err(STALE)
    }
}
/// False if this operation was sent before.
pub(super) fn claim_in(tx: &rusqlite::Transaction<'_>, cmd: &Cmd) -> anyhow::Result<bool> {
    let (kind, id, machine, plugin, version, generation) = match cmd {
        Cmd::InstallPluginStep { step: s, .. } => (
            "install",
            &s.operation_id,
            &s.machine_id,
            &s.plugin_id,
            &s.plugin_version,
            &s.generation_digest,
        ),
        Cmd::UninstallPluginStep { step: s, .. } => (
            "uninstall",
            &s.operation_id,
            &s.machine_id,
            &s.plugin_id,
            &s.plugin_version,
            &s.generation_digest,
        ),
        _ => return Ok(false),
    };
    let count = tx.execute(
        "INSERT INTO service_extension_operations(id,machine,plugin,kind,version,digest,started)
            VALUES(?,?,?,?,?,?,?) ON CONFLICT(id) DO NOTHING",
        rusqlite::params![id, machine, plugin, kind, version, generation, now()],
    )?;
    Ok(count == 1)
}
/// The result that the Machine confirmed.
pub(super) fn outcome(db: &Journal, id: &str) -> anyhow::Result<Value> {
    db.read_with(|tx| {
        let receipt: String = tx.query_row(
            "SELECT receipt FROM service_extension_operations WHERE id=? AND completed IS NOT NULL",
            [id],
            |r| r.get(0),
        )?;
        Ok(serde_json::from_str(&receipt)?)
    })
}
pub(super) fn complete(db: &Journal, id: &str, receipt: Value) -> Result<()> {
    db.write_with(|tx|{
        ensure!(tx.execute("UPDATE service_extension_operations SET completed=max(started,?),receipt=? WHERE id=? AND completed IS NULL",
            rusqlite::params![now(),receipt.to_string(),id])?==1,"missing operation");
        Ok(())
    }).map_err(|_|UNKNOWN)
}
/// `full` says more than the page can read: what the Machine confirmed for a
/// removal.
pub(super) fn read(
    db: &Journal,
    machine: &str,
    plugin: &str,
    plugin_kind: &PluginKind,
    enabled: bool,
    full: bool,
) -> Result<Value> {
    db.read_with(|tx|{
        let mut entries=Vec::new();
        let mut unresolved=false;
        for kind in ["install","uninstall"]{
            let mut stmt=tx.prepare("SELECT id,version,digest,started,completed,receipt FROM service_extension_operations
                WHERE machine=? AND plugin=? AND kind=? ORDER BY started DESC,rowid DESC LIMIT 32")?;
            let mut rows=stmt.query([machine,plugin,kind])?;
            while let Some(row)=rows.next()?{
                let start:u64=row.get(3)?;
                let end:Option<u64>=row.get(4)?;
                let mut op=json!({"evidence_schema":2,"operation_id":row.get::<_,String>(0)?,"plugin_version":row.get::<_,String>(1)?,
                    "generation_digest":row.get::<_,String>(2)?,"created_at_ms":start,"updated_at_ms":end.unwrap_or(start),
                    "phase":"completed","problem":null,"attention_from":null});
                if end.is_none(){
                    unresolved=true;
                    op["phase"]=json!("needs_attention");
                    op["problem"]=json!("unknown_machine_outcome");
                    op["attention_from"]=json!(if kind=="install"{"installing"}else{"uninstalling"});
                }
                if kind=="install"{
                    op["plugin_kind"]=json!(plugin_kind);
                    op["machine_receipt"]=serde_json::from_str(row.get::<_,Option<String>>(5)?.as_deref().unwrap_or("null"))?;
                    entries.push(json!({"kind":kind,"operation":op}));
                }else{
                    if full{
                        op["machine_receipt"]=serde_json::from_str(row.get::<_,Option<String>>(5)?.as_deref().unwrap_or("null"))?;
                    }
                    op["affected_session_count"]=json!(0);
                    op["purge_after_ms"]=json!(0);
                    op["cause"]=Value::Null;
                    entries.push(json!({"kind":kind,"operation":op,"resolution":null}));
                }
            }
        }
        Ok(json!({"schema":"dravengarden.cowboy.plugin-lifecycle-history/v1","machine_id":machine,"plugin_id":plugin,
            "execution_authorized":false,"observation":"independent_durable_reads","window":"latest_per_kind","limit_per_kind":32,
            "admission":{"install":enabled,"uninstall":enabled},"requires_reconciliation":unresolved,"entries":entries}))
    }).map_err(|_|UNKNOWN)
}
pub(super) async fn list(
    State(m): State<Arc<Manager>>,
    Extension(caller): Extension<Caller>,
    Path((machine, plugin)): Path<(String, String)>,
) -> Result<Response> {
    person(caller)?;
    let enabled = m.target(&machine, &plugin).await.is_ok();
    let kind = m
        .releases
        .iter()
        .find(|r| r.desired.release.plugin_id == plugin)
        .map_or(PluginKind::WorkspaceExtension, |r| {
            r.desired.release.plugin_kind.clone()
        });
    let rows =
        tokio::task::spawn_blocking(move || read(&m.db, &machine, &plugin, &kind, enabled, false))
            .await
            .map_err(|_| UNKNOWN)??;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(rows)).into_response())
}

#[test]
fn lost_extension_reply_is_visible_and_cannot_be_dispatched_again() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("ledger"), &root.path().join("witness"))?;
    db.write_with(|tx| {
        tx.execute_batch(SCHEMA)?;
        Ok(())
    })?;
    let step = UninstallStep {
        schema: 2,
        operation_id: "ext-one-time-removal".into(),
        service_id: "service".into(),
        machine_id: "fixture".into(),
        plugin_id: "tools".into(),
        plugin_version: "1.0.0".into(),
        generation_digest: hash(b"one"),
        installation_revision: Some(
            format!("installation-{}", "a".repeat(64))
                .try_into()
                .unwrap(),
        ),
        contract_fingerprint: hash(b"contract"),
        plan_digest: hash(b"plan"),
        expires_at_ms: 1234,
    };
    let cmd = Cmd::UninstallPluginStep {
        request_id: "request".into(),
        step: Box::new(step),
    };
    let id = claim(&db, &cmd).unwrap();
    assert_eq!(claim(&db, &cmd), Err(STALE));
    let view = read(
        &db,
        "fixture",
        "tools",
        &PluginKind::WorkspaceExtension,
        true,
        false,
    )
    .unwrap();
    assert_eq!(view["requires_reconciliation"], true);
    assert_eq!(view["entries"][0]["operation"]["phase"], "needs_attention");
    complete(&db, &id, json!({"state":"applied"})).unwrap();
    assert_eq!(claim(&db, &cmd), Err(STALE));
    assert_eq!(
        read(
            &db,
            "fixture",
            "tools",
            &PluginKind::WorkspaceExtension,
            true,
            false
        )
        .unwrap()["entries"][0]["operation"]["phase"],
        "completed"
    );
    Ok(())
}
