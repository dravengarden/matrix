//! Claim the operation before dispatch. A missing answer stays unknown even after restart.
use super::{
    reconcile::{End, Step},
    *,
};
use crate::join::control::plugins;
use rusqlite::OptionalExtension as _;
pub(crate) const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS service_extension_operations(
    id TEXT PRIMARY KEY, machine TEXT NOT NULL, plugin TEXT NOT NULL, kind TEXT NOT NULL,
    version TEXT NOT NULL, digest TEXT NOT NULL, started INTEGER NOT NULL,
    completed INTEGER, receipt TEXT) STRICT;
    CREATE INDEX IF NOT EXISTS service_extension_steps
        ON service_extension_operations(machine,plugin) WHERE kind='step'";

/// An open change keeps its command in a second row, `kind` 'step', until its
/// end is known. The release before reads the other two kinds only.
#[derive(Serialize, serde::Deserialize)]
struct Kept {
    step: Step,
    /// The session and the operation that wait for the end in their receipt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    asked: Option<(String, String)>,
}
/// No operation has a colon in its name.
fn kept(id: &str) -> String {
    format!("step:{id}")
}
pub(super) fn claim(db: &Journal, cmd: &Cmd) -> Result<String> {
    if db
        .write_with(|tx| claim_in(tx, cmd, None))
        .map_err(|_| UNKNOWN)?
    {
        Ok(match cmd {
            Cmd::InstallPluginStep { step, .. } => step.operation_id.clone(),
            Cmd::UninstallPluginStep { step, .. } => step.operation_id.clone(),
            _ => return Err(STALE),
        })
    } else {
        Err(STALE)
    }
}
/// The changes of this extension on this Machine without a known end.
fn steps(tx: &rusqlite::Transaction<'_>, machine: &str, plugin: &str) -> anyhow::Result<Vec<Kept>> {
    let mut rows = tx.prepare(
        "SELECT receipt FROM service_extension_operations
            WHERE machine=? AND plugin=? AND kind='step'",
    )?;
    let rows = rows.query_map([machine, plugin], |r| r.get::<_, String>(0))?;
    rows.map(|text| Ok(serde_json::from_str(&text?)?)).collect()
}
/// Whether such a change holds the next one. A person may go on once the Machine
/// can no longer start it, so a lost end never blocks an extension for good.
pub(super) fn held(
    tx: &rusqlite::Transaction<'_>,
    machine: &str,
    plugin: &str,
    person: bool,
) -> anyhow::Result<bool> {
    let steps = steps(tx, machine, plugin)?;
    Ok(steps.iter().any(|kept| !person || !kept.step.over()))
}
/// False if this operation was sent before, or if an earlier change of the same
/// extension holds it. `asked` is the receipt that waits for its end. Without
/// one a person wants it, and then the history keeps what stayed unknown.
pub(super) fn claim_in(
    tx: &rusqlite::Transaction<'_>,
    cmd: &Cmd,
    asked: Option<(&str, &str)>,
) -> anyhow::Result<bool> {
    let (kind, step) = match cmd {
        Cmd::InstallPluginStep { step, .. } => ("install", Step::Install(step.clone())),
        Cmd::UninstallPluginStep { step, .. } => ("uninstall", Step::Uninstall(step.clone())),
        _ => return Ok(false),
    };
    let asked = asked.map(|(session, operation)| (session.to_owned(), operation.to_owned()));
    let second = Kept { step, asked };
    let (step, text) = (&second.step, serde_json::to_string(&second)?);
    let (machine, plugin) = step.place();
    if held(tx, machine, plugin, second.asked.is_none())? {
        return Ok(false);
    }
    let lost = steps(tx, machine, plugin)?;
    let (version, generation) = match step {
        Step::Install(s) => (&s.plugin_version, &s.generation_digest),
        Step::Uninstall(s) => (&s.plugin_version, &s.generation_digest),
    };
    let mut insert = tx.prepare(
        "INSERT INTO service_extension_operations(id,machine,plugin,kind,version,digest,started,receipt)
            VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(id) DO NOTHING",
    )?;
    let (id, at, none) = (step.id(), now(), None::<String>);
    let row = rusqlite::params![id, machine, plugin, kind, version, generation, at, none];
    if insert.execute(row)? == 0 {
        return Ok(false);
    }
    let id = kept(id);
    let row = rusqlite::params![id, machine, plugin, "step", version, generation, at, text];
    insert.execute(row)?;
    // Nobody looks for these any more, and nothing sends them again.
    for old in lost {
        let id = kept(old.step.id());
        tx.execute("DELETE FROM service_extension_operations WHERE id=?", [id])?;
        if let Some((session, operation)) = old.asked {
            plugins::lost(tx, &session, &operation)?;
        }
    }
    Ok(true)
}
/// The commands whose end is not known.
pub(super) fn open(db: &Journal) -> anyhow::Result<Vec<Step>> {
    db.read_with(|tx| {
        let mut rows = tx.prepare(
            "SELECT receipt FROM service_extension_operations WHERE kind='step' ORDER BY rowid LIMIT 32",
        )?;
        let rows = rows.query_map([], |r| r.get::<_, String>(0))?;
        rows.map(|text| Ok(serde_json::from_str::<Kept>(&text?)?.step))
            .collect()
    })
}
/// Writes the end once. A change of an earlier release kept no command.
pub(super) fn close(db: &Journal, id: &str, end: &End) -> Result<()> {
    db.write_with(|tx| {
        let receipt = match end {
            End::Applied(receipt) | End::Rejected(receipt) => Some(receipt.to_string()),
            End::Never => None,
        };
        let count = tx.execute(
            "UPDATE service_extension_operations SET completed=max(started,?),receipt=?
                WHERE id=? AND completed IS NULL AND kind<>'step'",
            rusqlite::params![now(), receipt, id],
        )?;
        let text: Option<String> = tx
            .query_row(
                "DELETE FROM service_extension_operations WHERE id=? RETURNING receipt",
                [kept(id)],
                |r| r.get(0),
            )
            .optional()?;
        let Some(text) = text else {
            let known: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM service_extension_operations WHERE id=?)",
                [id],
                |r| r.get(0),
            )?;
            ensure!(known, "missing operation");
            return Ok(());
        };
        let row = serde_json::from_str::<Kept>(&text)?;
        if let (1, Step::Uninstall(step), Some((session, operation))) = (count, row.step, row.asked)
        {
            plugins::close(tx, &session, &operation, &step, end)?;
        }
        Ok(())
    })
    .map_err(|_| UNKNOWN)
}
/// `full` is for a session. It says more than the page can read: what the Machine
/// confirmed for a removal.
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
        let unresolved=held(tx,machine,plugin,!full)?;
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
                let receipt:Value=serde_json::from_str(row.get::<_,Option<String>>(5)?.as_deref().unwrap_or("null"))?;
                if end.is_some()&&receipt["state"]!="applied"{
                    op["phase"]=json!("aborted");
                    op["problem"]=json!(match (receipt.is_null(),kind){
                        (false,_)=>"machine_rejected",
                        (true,"install")=>"transport_not_sent",
                        (true,_)=>"machine_unavailable",
                    });
                }
                if end.is_none(){
                    op["phase"]=json!("needs_attention");
                    op["problem"]=json!("unknown_machine_outcome");
                    op["attention_from"]=json!(if kind=="install"{"installing"}else{"uninstalling"});
                }
                if kind=="install"{
                    op["plugin_kind"]=json!(plugin_kind);
                    op["machine_receipt"]=receipt;
                    entries.push(json!({"kind":kind,"operation":op}));
                }else{
                    if full{
                        op["machine_receipt"]=receipt;
                    }
                    op["affected_session_count"]=json!(0);
                    // No session ends with it. The page reads a time here.
                    op["purge_after_ms"]=json!(start);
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
        expires_at_ms: now() as i64 + 60_000,
    };
    let command = |step: &UninstallStep| Cmd::UninstallPluginStep {
        request_id: "request".into(),
        step: Box::new(step.clone()),
    };
    let cmd = command(&step);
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
    close(&db, &id, &End::Applied(json!({"state":"applied"}))).unwrap();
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

    // A lost end holds the next change while the Machine could still start it.
    // After that only a person goes on, and the old one stays unknown.
    let named = |id: &str, expires_at_ms: i64| {
        command(&UninstallStep {
            operation_id: id.into(),
            expires_at_ms,
            ..step.clone()
        })
    };
    let (late, next) = (
        named("ext-lost", 1234),
        named("ext-next", step.expires_at_ms),
    );
    claim(&db, &late).unwrap();
    assert!(!db.write_with(|tx| claim_in(tx, &next, Some(("session", "operation"))))?);
    claim(&db, &next).unwrap();
    assert_eq!(claim(&db, &late), Err(STALE));
    assert_eq!(claim(&db, &named("ext-more", 1234)), Err(STALE));
    let open = open(&db)?;
    assert_eq!(open.iter().map(Step::id).collect::<Vec<_>>(), ["ext-next"]);
    Ok(())
}
