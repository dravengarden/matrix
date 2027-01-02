//! Native generation and editing only. A child has one immutable binding and
//! one round per call, never a project checkout. Only the Machine copies its
//! input files and delivers a verified artifact.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use machine_wire::execution::{ImageArtifact, ImageChild, ImageDelivery, ImageProfile, ImageRound};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "Kept", into = "Kept")]
pub struct Pin {
    pub binding: ImageChild,
    pub generation: String,
    pub account: String,
}
/// As the ledger has it. The release before knows only the profile of a picture,
/// and must still be able to clear the folder. A child that reads has no
/// generation: nothing starts it there.
#[derive(Serialize, Deserialize)]
struct Kept {
    binding: ImageChild,
    generation: String,
    account: String,
}
impl From<Kept> for Pin {
    fn from(mut kept: Kept) -> Self {
        if kept.generation.is_empty() {
            kept.binding.profile = ImageProfile::ReadOnlyV1;
        }
        Self {
            binding: kept.binding,
            generation: kept.generation,
            account: kept.account,
        }
    }
}
impl From<Pin> for Kept {
    fn from(mut pin: Pin) -> Self {
        pin.binding.profile = ImageProfile::ImageV1;
        Self {
            binding: pin.binding,
            generation: pin.generation,
            account: pin.account,
        }
    }
}
impl Pin {
    /// Only a picture stays with its release. A reading child resumes with
    /// the release of its account, like any other session.
    pub(in crate::join) fn runs(&self, generation: &str) -> bool {
        self.binding.profile == ImageProfile::ReadOnlyV1 || self.generation == generation
    }
}
/// The signed-in account on the caller's Machine whose worker draws.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub account: String,
    pub generation: String,
}

pub(in crate::join) fn is_image(purpose: &str) -> bool {
    matches!(purpose, "image_generate" | "image_edit")
}

/// What one call wants drawn. The files are paths in the caller's checkout.
pub struct Ask<'a> {
    pub operation: &'a str,
    pub child: Option<&'a str>,
    pub files: &'a [String],
}

pub enum Preparation {
    Round(Box<ImageRound>),
    /// The earlier worker of the child still holds its folder. It was asked to rest.
    Resting,
    /// This child can take no further round.
    Closed,
}

fn caller_root(
    tx: &Transaction<'_>,
    worker: &machine_link::Session,
    machine: &str,
) -> Result<String> {
    let parent = &worker.launch.session_id;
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
}

/// The last round of this child, when it is a picture of this caller.
fn previous(tx: &Transaction<'_>, parent: &str, child: &str) -> Result<Option<(Row, Pin)>> {
    let row = tx
        .query_row(
            &format!("{SELECT}AND child=? ORDER BY rowid DESC LIMIT 1"),
            (parent, child),
            Row::read,
        )
        .optional()?
        .filter(|row| is_image(row.managed_purpose()));
    let Some(row) = row else { return Ok(None) };
    Ok(pin(tx, child)?.map(|pin| (row, pin)))
}

impl Joined {
    /// Whether this Codex account has the project of the session.
    pub(crate) fn draws_for(&self, session: &str, account: &str) -> bool {
        let Ok(reg) = self.registration(session) else {
            return false;
        };
        let Some(project) = reg.project() else {
            return false;
        };
        self.members.values().any(|(provider, s)| {
            provider == "codex" && s.scope == account && s.has_project(project)
        })
    }
}

/// The call whose pictures must be on the Machine before the next round.
pub fn last_call(root: &Joined, parent: &str, child: &str) -> Result<Option<String>> {
    root.db
        .read_with(|tx| Ok(previous(tx, parent, child)?.map(|(row, _)| row.id)))
}

pub fn prepare(
    root: &Joined,
    worker: &machine_link::Session,
    machine: &str,
    target: &Target,
    ask: &Ask<'_>,
) -> Result<Preparation> {
    let parent = &worker.launch.session_id;
    let reg = root.registration(parent)?;
    let service = route(root, &reg)?;
    ensure!(
        reg.owner.signed_in() && service.execution.is_none() && service.scope == worker.account,
        "unsupported placement"
    );
    allowed(service, parent)?;
    let source = service
        .db
        .read_with(|tx| caller_root(tx, worker, machine))?;
    let call = call_id(parent, ask.operation)?;
    let round = ImageRound {
        parent_session_id: parent.clone(),
        child_session_id: ask.child.map_or_else(|| format!("n-{call}"), str::to_owned),
        call_id: call,
        workspace_id: service.workspace_id(&source)?,
        source_cwd: worker.launch.cwd.clone(),
        profile: ImageProfile::ImageV1,
        files: ask.files.to_vec(),
        output_schema: None,
        documents: vec![],
    };
    let Some(child) = ask.child else {
        service.db.write_with(|tx| {
            caller_root(tx, worker, machine)?;
            image_cleanup::remember(tx, parent, &round.child_session_id, machine)
        })?;
        return Ok(Preparation::Round(Box::new(round)));
    };
    let reg = root.registration(child)?;
    let drawing = route(root, &reg)?;
    allowed(drawing, child)?;
    let prepared = root.db.write_with(|tx| {
        caller_root(tx, worker, machine)?;
        let Some((row, pin)) = previous(tx, parent, child)? else {
            return Ok(Preparation::Closed);
        };
        // Another Codex release or account cannot continue its conversation.
        if !matches!(row.state.as_str(), "finished" | "failed" | "stopped")
            || pin.generation != target.generation
            || pin.account != target.account
            || row.account != target.account
            || pin.binding.machine_id != machine
            || pin.binding.workspace_id != round.workspace_id
            || manage::resting(tx, child)?
        {
            return Ok(Preparation::Closed);
        }
        let Some(view) =
            machine::view(tx, child)?.filter(|view| !view.exited && view.binding.worker.is_some())
        else {
            return Ok(Preparation::Round(Box::new(round)));
        };
        if !drawing.host_idle(&reg) {
            return Ok(Preparation::Closed);
        }
        // The Machine replaces the folder of this worker. End it first, the
        // way a long idle one ends, so the next prompt resumes the conversation.
        tx.execute(
            "INSERT OR REPLACE INTO service_rest VALUES(?,?)",
            (child, view.binding.epoch),
        )?;
        Ok(Preparation::Resting)
    })?;
    if matches!(prepared, Preparation::Resting) {
        drawing.wake_dispatch();
    }
    Ok(prepared)
}

pub(super) fn save(
    tx: &Transaction<'_>,
    pin: &Pin,
    scope: &str,
    parent: &str,
    child: &str,
    id: &str,
    create: bool,
) -> Result<()> {
    let b = &pin.binding;
    ensure!(
        b.accepts(child, &b.machine_id, &b.cwd)
            && b.parent_session_id == parent
            && scope == pin.account
            && (!create || child == format!("n-{id}")),
        "wrong image child"
    );
    let caller = machine::view(tx, parent)?
        .context("missing parent")?
        .binding;
    ensure!(
        caller.launch.provider != "codex"
            || (caller.launch.provider_generation_digest == pin.generation
                && caller.account == pin.account),
        "generation changed"
    );
    if !create {
        ensure!(
            self::pin(tx, child)?.as_ref() == Some(pin),
            "image child cannot change"
        );
    }
    tx.execute(
        "INSERT INTO agent_image_rounds(call,binding) VALUES(?,?)",
        (id, serde_json::to_vec(pin)?),
    )?;
    Ok(())
}

/// The task and the file names only, in the words of the old system.
pub fn prompt(purpose: &str, files: &[String], instruction: &str) -> String {
    format!(
        "Use native image generation to {} the requested image. Return the generated image through the native tool, with a brief final caption. Do not substitute code, an SVG, a URL or a claim of success. Input image paths relative to this workspace: {}.\n{instruction}",
        if purpose == "image_edit" {
            "edit"
        } else {
            "generate"
        },
        json!(files),
    )
}

pub(in crate::join) fn pin(tx: &Transaction<'_>, child: &str) -> Result<Option<Pin>> {
    let bytes = tx
        .query_row(
            "SELECT binding FROM agent_image_rounds JOIN agent_calls c USING(call) WHERE child=?
             ORDER BY c.rowid LIMIT 1",
            [child],
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()?;
    bytes.map(|v| Ok(serde_json::from_slice(&v)?)).transpose()
}
pub fn operation(args: &Value, purpose: &str, notify: bool) -> String {
    format!(
        "{}:{purpose}:{}",
        if notify { "notify" } else { "silent" },
        digest(("calls.start", args)).expect("JSON")
    )
}
pub enum Receipt {
    New,
    Accepted(Value),
    /// The operation belongs to another request.
    Conflict,
}
/// An error says nothing about admission.
pub fn replay(root: &Joined, parent: &str, op: &str, hash: &str) -> Result<Receipt> {
    Ok(match receipt(root, parent, op)? {
        None => Receipt::New,
        Some(row) if row.digest != hash => Receipt::Conflict,
        Some(row) => Receipt::Accepted(row.summary(root)?),
    })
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

fn generated_update(update: &Value) -> bool {
    matches!(
        update["sessionUpdate"].as_str(),
        Some("tool_call" | "tool_call_update")
    ) && matches!(update["status"].as_str(), Some("completed" | "failed"))
        && (update["rawOutput"][ARTIFACT_MARKER] == true || update[ARTIFACT_MARKER] == true)
}

fn quota_failure(update: &Value) -> Option<Value> {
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

pub struct Batch {
    pub pin: Pin,
    pub items: Vec<ImageDelivery>,
}
pub fn batch(root: &Joined, worker: &machine_link::Session, id: &str) -> Result<Batch> {
    let parent = &worker.launch.session_id;
    let row = lookup(root, parent, id)?.context("not found")?;
    ensure!(
        row.state == "finished" && is_image(row.managed_purpose()),
        "not ready"
    );
    let attempt = row.attempt(root)?.context("no attempt")?;
    let (pin,frames)=root.db.read_with(|tx|{
        let pin=pin(tx,&row.child)?.context("not image")?;
        ensure!(pin.binding.parent_session_id==*parent && pin.binding.session_id==row.child && pin.account==row.account,"wrong parent");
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
pub fn delivered(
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

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(provider: &str, generation: &str) -> Result<machine_link::Session> {
        Ok(serde_json::from_value(json!({
            "account":"test","epoch":1,"worker":"worker","launch":{
                "session_id":"n-parent","provider":provider,"provider_account_id":"default",
                "provider_version":"1","provider_generation_digest":generation,"cwd":"/trees/n-parent",
                "system":false,"generation":"test","adopt_only":false}
        }))?)
    }
    fn place(tx: &Transaction<'_>, binding: &machine_link::Session) -> Result<()> {
        let view = machine_link::View::new(binding.clone())
            .map_err(|_| anyhow::anyhow!("invalid fixture"))?;
        tx.execute(
            "INSERT OR REPLACE INTO link_views VALUES(?,?)",
            (&binding.launch.session_id, serde_json::to_vec(&view)?),
        )?;
        Ok(())
    }

    /// An Antigravity session has no Codex of its own. Another account of the
    /// same Machine draws, and only this account goes on with the picture.
    #[test]
    fn another_agent_draws_with_the_codex_account_of_its_machine() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Journal::create(&dir.path().join("db"), &dir.path().join("stamp"))?;
        Joined::install_events(&db)?;
        let caller = worker("antigravity", "google")?;
        db.write_with(|tx| {
            tx.execute("INSERT INTO service_sessions VALUES('n-parent',?)",
                [serde_json::to_vec(&json!({"owner":{"Person":"me"},"provider":"antigravity","creation":"start","digest":"test"}))?])?;
            tx.execute("INSERT INTO service_projects(session,machine,root,cwd) VALUES('n-parent','here','/source','/trees/n-parent')", [])?;
            place(tx, &caller)
        })?;
        let root = Joined::new(db.clone(), Arc::default(), "test".into())
            .with_admission(|_| StartGate::Open);
        root.advertise(
            "/trees",
            &serde_json::from_value::<Vec<_>>(
                json!([{"id":"demo","display_name":"demo","canonical_path":"/source"}]),
            )?,
        );
        let target = Target {
            account: "drawer".into(),
            generation: "codex-1".into(),
        };
        let files = ["a.png".to_owned()];
        let ask = Ask {
            operation: "paint",
            child: None,
            files: &files,
        };
        let Preparation::Round(round) = prepare(&root, &caller, "here", &target, &ask)? else {
            bail!("no round")
        };
        assert_eq!(round.files, files);
        assert_eq!(round.workspace_id, "demo");
        let child = round.child_session_id.clone();
        let pin = Pin {
            binding: ImageChild {
                schema: 1,
                phase: "managed_child".into(),
                session_id: child.clone(),
                parent_session_id: "n-parent".into(),
                machine_id: "here".into(),
                workspace_id: "demo".into(),
                cwd: format!("/state/managed/{child}/workspace"),
                profile: ImageProfile::ImageV1,
            },
            generation: target.generation.clone(),
            account: target.account.clone(),
        };
        let keep = |pin: &Pin, scope: &str, call: &str, create: bool| {
            db.write_with(|tx| save(tx, pin, scope, "n-parent", &child, call, create))
        };
        db.write_with(|tx| {
            tx.execute("INSERT INTO service_sessions VALUES(?,?)",
                (&child, serde_json::to_vec(&json!({"owner":{"Agent":"n-parent"},"provider":"codex","creation":"start","digest":"test"}))?))?;
            tx.execute("INSERT INTO agent_calls(call,caller,operation,input_digest,purpose,account,child,prompt,text_digest,created_ms,state,ended_ms,notice_text,notice)
                VALUES(?1,'n-parent','paint','silent:image_generate:d','task','drawer',?2,?1,'d',1,'finished',2,'done','dropped')",
                (&round.call_id, &child))?;
            Ok(())
        })?;
        assert!(keep(&pin, "test", &round.call_id, true).is_err());
        keep(&pin, "drawer", &round.call_id, true)?;
        // A Codex caller never draws with another release or account.
        db.write_with(|tx| place(tx, &worker("codex", "codex-1")?))?;
        assert!(keep(&pin, "drawer", "c-2", false).is_err());
        db.write_with(|tx| place(tx, &caller))?;

        let ask = Ask {
            operation: "edit",
            child: Some(&child),
            files: &[],
        };
        let again = |target: &Target| prepare(&root, &caller, "here", target, &ask);
        assert!(matches!(again(&target)?, Preparation::Round(r) if r.child_session_id == child));
        for other in [
            Target {
                account: "second".into(),
                ..target.clone()
            },
            Target {
                generation: "codex-2".into(),
                ..target.clone()
            },
        ] {
            assert!(matches!(again(&other)?, Preparation::Closed));
        }
        db.write_with(|tx| {
            tx.execute(
                "UPDATE agent_calls SET state='open',ended_ms=NULL,notice_text=NULL,notice='none'",
                [],
            )?;
            Ok(())
        })?;
        assert!(matches!(again(&target)?, Preparation::Closed));
        Ok(())
    }
}
