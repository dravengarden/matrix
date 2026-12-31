//! Native generation only. Each child has one immutable round, never
//! a project checkout. Only the Machine can deliver a verified artifact.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use machine_wire::execution::{ImageArtifact, ImageChild, ImageDelivery, ImageProfile, ImageRound};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Pin {
    pub binding: ImageChild,
    pub generation: String,
    pub account: String,
}
pub(crate) fn prepare(
    root: &Joined,
    worker: &machine_link::Session,
    machine: &str,
    op: &str,
) -> Result<ImageRound> {
    let parent = &worker.launch.session_id;
    let reg = root.registration(parent)?;
    let service = route(root, &reg)?;
    ensure!(
        reg.owner.signed_in()
            && reg.provider == "codex"
            && service.execution.is_none()
            && service.scope == worker.account,
        "unsupported placement"
    );
    allowed(service, parent)?;
    let source = service.db.read_with(|tx| {
        live(tx, parent, true)?;
        ensure!(
            machine::view(tx, parent)?.is_some_and(|v| &v.binding == worker),
            "wrong worker"
        );
        Ok(tx.query_row(
            "SELECT root FROM service_projects WHERE session=? AND machine=? AND cwd=?",
            (parent, machine, &worker.launch.cwd),
            |r| r.get::<_, String>(0),
        )?)
    })?;
    let roots = service.roots.read().unwrap();
    let ids = roots
        .iter()
        .flat_map(|r| &r.workspaces)
        .filter(|w| w.canonical_path == source)
        .collect::<Vec<_>>();
    let [workspace] = ids.as_slice() else {
        bail!("ambiguous workspace")
    };
    let call = call_id(parent, op)?;
    // A lost preparation response can leave a directory without a call row.
    // Record its exact destination before the first possible write to the line.
    let child = format!("n-{call}");
    service
        .db
        .write_with(|tx| remember(tx, parent, &child, machine))?;
    Ok(ImageRound {
        parent_session_id: parent.clone(),
        child_session_id: child,
        call_id: call,
        workspace_id: workspace.id.clone(),
        source_cwd: worker.launch.cwd.clone(),
        profile: ImageProfile::ImageV1,
        files: vec![],
    })
}
pub(super) fn save(
    tx: &Transaction<'_>,
    pin: &Pin,
    scope: &str,
    parent: &str,
    child: &str,
    id: &str,
) -> Result<()> {
    let b = &pin.binding;
    ensure!(
        b.accepts(child, &b.machine_id, &b.cwd)
            && b.parent_session_id == parent
            && scope == pin.account
            && child == format!("n-{id}"),
        "wrong image child"
    );
    let launch = machine::view(tx, parent)?
        .context("missing parent")?
        .binding
        .launch;
    ensure!(
        launch.provider == "codex" && launch.provider_generation_digest == pin.generation,
        "generation changed"
    );
    tx.execute(
        "INSERT INTO agent_image_rounds(call,binding) VALUES(?,?)",
        (id, serde_json::to_vec(pin)?),
    )?;
    Ok(())
}
pub(in crate::join) fn pin(tx: &Transaction<'_>, child: &str) -> Result<Option<Pin>> {
    let bytes = tx
        .query_row(
            "SELECT binding FROM agent_image_rounds JOIN agent_calls USING(call) WHERE child=?",
            [child],
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()?;
    bytes.map(|v| Ok(serde_json::from_slice(&v)?)).transpose()
}
pub(crate) fn operation(args: &Value, notify: bool) -> String {
    format!(
        "{}:image_generate:{}",
        if notify { "notify" } else { "silent" },
        digest(("calls.start", args)).expect("JSON")
    )
}
pub(crate) fn replay(root: &Joined, parent: &str, op: &str, hash: &str) -> Result<Option<Value>> {
    let Some(row) = receipt(root, parent, op)? else {
        return Ok(None);
    };
    ensure!(row.digest == hash, "operation conflict");
    Ok(Some(row.summary(root)?))
}
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_DECODED_BYTES: usize = 64 * 1024 * 1024;
const ARTIFACT_MARKER: &str = "cowboyGeneratedImage";
const ARTIFACT_FAILURE: &str = "cowboyImageFailure";
/// Decode the complete PNG, including its checksums, with explicit memory and
/// pixel bounds. A filename, model claim or savedPath is never sufficient.
fn inspect(bytes: &[u8]) -> std::result::Result<ImageArtifact, &'static str> {
    if bytes.len() > MAX_IMAGE_BYTES || bytes.is_empty() {
        return Err("artifact_too_large");
    }
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: MAX_DECODED_BYTES,
    });
    let mut reader = decoder.read_info().map_err(|_| "artifact_invalid")?;
    let info = reader.info();
    if info.width == 0
        || info.height == 0
        || u64::from(info.width) * u64::from(info.height) > 16 * 1024 * 1024
        || info.animation_control.is_some()
    {
        return Err("artifact_invalid");
    }
    let size = reader
        .output_buffer_size()
        .filter(|size| *size <= MAX_DECODED_BYTES)
        .ok_or("artifact_too_large")?;
    let mut buffer = vec![0; size];
    let output = reader
        .next_frame(&mut buffer)
        .map_err(|_| "artifact_invalid")?;
    reader.finish().map_err(|_| "artifact_invalid")?;
    let sha256 = format!("{:x}", Sha256::digest(bytes));
    let id = format!("{sha256}.png");
    Ok(ImageArtifact {
        url: format!("/api/artifacts/{id}"),
        id,
        sha256,
        mime_type: "image/png".into(),
        bytes: bytes.len(),
        width: output.width,
        height: output.height,
    })
}

pub fn generated_update(update: &Value) -> bool {
    matches!(
        update["sessionUpdate"].as_str(),
        Some("tool_call" | "tool_call_update")
    ) && matches!(update["status"].as_str(), Some("completed" | "failed"))
        && (update["rawOutput"][ARTIFACT_MARKER] == true || update[ARTIFACT_MARKER] == true)
}

pub fn quota_failure(update: &Value) -> Option<Value> {
    let failure = update
        .get(ARTIFACT_FAILURE)
        .unwrap_or(&update["rawOutput"]["failure"]);
    if !generated_update(update) || failure["type"] != "usageLimitExceeded" {
        return None;
    }
    let id = failure["limitId"].as_str().filter(|id| id.len() <= 128)?;
    Some(
        serde_json::json!({"type":"usageLimitExceeded", "limitId":id,
        "resetsAt":failure["resetsAt"].as_i64()}),
    )
}

fn collect(update: &Value, items: &mut Vec<(ImageArtifact, String)>) -> Result<()> {
    if !generated_update(update) || update["status"] != "completed" {
        return Ok(());
    }
    for block in update["content"].as_array().into_iter().flatten() {
        let image = &block["content"];
        ensure!(
            image.get("cowboyArtifactRejected").is_none(),
            "artifact_invalid"
        );
        if block["type"] != "content" || image["type"] != "image" {
            continue;
        }
        ensure!(
            image["mimeType"] == "image/png" && items.len() < 4,
            "artifact_invalid"
        );
        let data = image["data"].as_str().context("artifact_invalid")?;
        ensure!(
            data.len() <= MAX_IMAGE_BYTES.div_ceil(3) * 4,
            "artifact_too_large"
        );
        let raw = STANDARD
            .decode(data)
            .map_err(|_| anyhow::anyhow!("artifact_invalid"))?;
        let artifact = inspect(&raw).map_err(anyhow::Error::msg)?;
        ensure!(
            image.get("url").is_none_or(|url| *url == artifact.url),
            "artifact_invalid"
        );
        if !items.iter().any(|(old, _)| old == &artifact) {
            items.push((artifact, data.into()));
        }
    }
    Ok(())
}

pub(crate) struct Batch {
    pub pin: Pin,
    pub items: Vec<ImageDelivery>,
}
pub(crate) fn batch(root: &Joined, worker: &machine_link::Session, id: &str) -> Result<Batch> {
    let parent = &worker.launch.session_id;
    let row = lookup(root, parent, id)?.context("not found")?;
    ensure!(
        row.state == "finished" && row.account == worker.account,
        "not ready"
    );
    let attempt = row.attempt(root)?.context("no attempt")?;
    let (pin,frames)=root.db.read_with(|tx|{
        let pin=pin(tx,&row.child)?.context("not image")?;
        ensure!(pin.binding.parent_session_id==*parent && pin.binding.session_id==row.child,"wrong parent");
        live(tx,parent,true)?;
        ensure!(machine::view(tx,parent)?.is_some_and(|v|v.binding==*worker),"worker changed");
        let mut stmt=tx.prepare("SELECT e.frame FROM service_begin b JOIN service_end z USING(attempt,session,worker)
            JOIN transcript_events e ON e.session=b.session AND e.epoch=b.worker AND e.seq>b.position AND e.seq<z.position
            WHERE b.session=? AND b.attempt=? AND (instr(e.frame,'cowboyGeneratedImage')>0 OR instr(e.frame,'cowboyImageFailure')>0)
            ORDER BY e.seq LIMIT 17")?;
        let mut frames=Vec::new();
        let mut total=0;
        let mut rows=stmt.query((&row.child,&attempt))?;
        while let Some(r)=rows.next()?{
            let raw=r.get_ref(0)?.as_str()?;
            total+=raw.len();
            ensure!(total<=48*1024*1024 && frames.len()<16,"artifact_too_large");
            frames.push(raw.to_owned());
        }
        Ok((pin,frames))
    })?;
    let mut items = vec![];
    for raw in frames {
        let frame: Value = serde_json::from_str(&raw)?;
        let update = &frame["frame"]["event"]["update"];
        if let Some(q) = quota_failure(update) {
            bail!("{q}");
        }
        collect(update, &mut items)?;
    }
    ensure!(!items.is_empty(), "no_generated_image");
    Ok(Batch {
        pin,
        items: items
            .into_iter()
            .map(|(artifact, data)| ImageDelivery {
                artifact,
                data,
                call_id: id.into(),
                parent_session_id: parent.clone(),
                child_session_id: row.child.clone(),
            })
            .collect(),
    })
}
pub(crate) fn delivered(
    root: &Joined,
    worker: &machine_link::Session,
    batch: &Batch,
    paths: Vec<String>,
) -> Result<Value> {
    ensure!(
        !batch.items.is_empty() && batch.items.len() == paths.len(),
        "missing artifact"
    );
    let b = &batch.pin.binding;
    let base = std::path::Path::new(&b.cwd)
        .parent()
        .context("workspace")?
        .join("artifacts");
    let mut records = vec![];
    for (item, path) in batch.items.iter().zip(paths) {
        ensure!(
            base.join(&item.artifact.id).to_str() == Some(path.as_str()),
            "wrong delivery"
        );
        let mut v = json!(item.artifact);
        v["machine_id"] = json!(b.machine_id);
        v["path"] = json!(path);
        records.push(v);
    }
    let bytes = serde_json::to_vec(&records)?;
    root.db.write_with(|tx|{
        live(tx,&b.parent_session_id,true)?;
        ensure!(machine::view(tx,&b.parent_session_id)?.is_some_and(|v|v.binding==*worker),"worker changed");
        ensure!(tx.execute("UPDATE agent_image_rounds SET artifacts=?1 WHERE call=?2 AND failure IS NULL AND (artifacts IS NULL OR artifacts=?1) AND EXISTS(SELECT 1 FROM agent_calls WHERE call=?2 AND caller=?3 AND child=?4 AND state='finished')",
            (&bytes,&batch.items[0].call_id,&b.parent_session_id,&b.session_id))?==1,"delivery conflict");
        for item in &batch.items{
            tx.execute("INSERT INTO session_images VALUES(?1,?2,(SELECT max(position) FROM service_frames WHERE session=?1),'image/png',?3)
               ON CONFLICT(session,name) DO UPDATE SET position=excluded.position",(&b.session_id,&item.artifact.id,STANDARD.decode(&item.data)?))?;
        }
        Ok(())
    })?;
    Ok(json!(records))
}

pub(super) fn project(root: &Joined, call: &str, value: &mut Value) -> Result<()> {
    let raw = root.db.read_with(|tx| {
        Ok(tx.query_row(
            "SELECT artifacts FROM agent_image_rounds WHERE call=?",
            [call],
            |r| r.get::<_, Option<Vec<u8>>>(0),
        )?)
    })?;
    if let Some(raw) = raw {
        value["result"] = json!({"artifacts":serde_json::from_slice::<Value>(&raw)?});
    } else if value["state"] == "completed" {
        value["state"] = json!("delivery_pending");
    }
    Ok(())
}

#[test]
fn native_image_requires_provenance_complete_png_and_bounded_output() -> Result<()> {
    let mut bytes = vec![];
    {
        let mut enc = png::Encoder::new(&mut bytes, 1, 1);
        enc.set_color(png::ColorType::Rgb);
        enc.write_header()?.write_image_data(&[1, 2, 3])?;
    }
    let mut u = json!({"sessionUpdate":"tool_call_update","status":"completed","content":[{"type":"content","content":{"type":"image","mimeType":"image/png","data":STANDARD.encode(&bytes)}}]});
    let mut items = vec![];
    collect(&u, &mut items)?;
    assert!(items.is_empty());
    u["rawOutput"] = json!({"cowboyGeneratedImage":true});
    collect(&u, &mut items)?;
    collect(&u, &mut items)?;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].0.width, 1);
    bytes.truncate(bytes.len() - 10);
    u["content"][0]["content"]["data"] = json!(STANDARD.encode(bytes));
    assert!(collect(&u, &mut items).is_err());
    Ok(())
}

fn remember(tx: &Transaction<'_>, parent: &str, child: &str, machine: &str) -> Result<()> {
    ensure!(tx.prepare("SELECT 1 FROM service_sessions WHERE session=?")?.exists([parent])?
        && !tx.prepare("SELECT 1 FROM service_sessions WHERE session=? UNION ALL SELECT 1 FROM service_tree_names WHERE name=?")?.exists((child,child))?,
        "image session unavailable");
    tx.execute(
        "INSERT OR IGNORE INTO agent_image_cleanup(child,caller,machine) VALUES(?,?,?)",
        (child, parent, machine),
    )?;
    ensure!(
        tx.prepare("SELECT 1 FROM agent_image_cleanup WHERE child=? AND caller=? AND machine=?")?
            .exists((child, parent, machine))?,
        "image destination changed"
    );
    Ok(())
}

// The reserved names survive even after ordinary Machine cleanup, including
// permanent deletions made while running the rollback reader.
pub(crate) fn pending(db: &Journal) -> Result<Vec<(String, String)>> {
    db.read_with(|tx| {
        Ok(tx
            .prepare(
                "SELECT child,machine FROM agent_image_cleanup i
           WHERE NOT EXISTS(SELECT 1 FROM service_sessions WHERE session=i.child)
           AND (EXISTS(SELECT 1 FROM service_tree_names WHERE name=i.child)
             OR (EXISTS(SELECT 1 FROM service_tree_names WHERE name=i.caller)
             AND NOT EXISTS(SELECT 1 FROM service_sessions WHERE session=i.caller)))",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    })
}

pub(crate) fn outstanding(db: &Journal, child: &str, machine: &str) -> Result<bool> {
    db.read_with(|tx| {
        Ok(tx
            .prepare("SELECT 1 FROM agent_image_cleanup WHERE child=? AND machine=?")?
            .exists((child, machine))?)
    })
}

pub(crate) fn closed(db: &Journal, child: &str, machine: &str) -> Result<()> {
    db.write_with(|tx| {
        tx.execute(
            "DELETE FROM agent_image_cleanup WHERE child=? AND machine=?",
            (child, machine),
        )?;
        Ok(())
    })
}

#[test]
fn image_cleanup_survives_lost_preparation_and_offline_deletion() -> Result<()> {
    let shelf = Shelf::new()?;
    shelf.add("parent", &json!([]), &json!([]))?;
    let db = shelf.db();
    let reserve = |place: &str| db.write_with(|tx| remember(tx, "parent", "child", place));
    reserve("local")?;
    reserve("local")?;
    assert!(reserve("other").is_err());
    assert!(pending(&db)?.is_empty());
    shelf.erase(&["parent"])?;
    shelf.check_return()?;
    assert!(reserve("local").is_err());
    let expected = vec![("child".to_string(), "local".to_string())];
    assert_eq!(pending(&db)?, expected);
    Joined::install_events(&db)?;
    closed(&db, "child", "other")?;
    assert_eq!(pending(&db)?, expected);
    closed(&db, "child", "local")?;
    assert!(pending(&db)?.is_empty());
    Ok(())
}

#[test]
fn image_cleanup_requires_permanent_child_deletion() -> Result<()> {
    let shelf = Shelf::new()?;
    shelf.add("parent", &json!([]), &json!([]))?;
    let db = shelf.db();
    db.write_with(|tx| remember(tx, "parent", "child", "local"))?;
    shelf.add("child", &json!([]), &json!([]))?;
    shelf.run("INSERT INTO agent_calls VALUES('c','parent','op','d',NULL,NULL,'task','scope','child','c','t',1,'finished',2,'done','dropped');
        INSERT INTO agent_image_rounds(call,binding) VALUES('c',x'00')")?;
    assert!(pending(&db)?.is_empty());
    shelf.erase(&["child"])?;
    assert!(
        shelf
            .texts("SELECT call FROM agent_image_rounds")?
            .is_empty()
    );
    assert_eq!(pending(&db)?, vec![("child".into(), "local".into())]);
    assert!(
        db.write_with(|tx| remember(tx, "parent", "child", "local"))
            .is_err()
    );
    Ok(())
}
