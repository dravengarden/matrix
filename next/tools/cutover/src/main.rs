//! Offline transfer of evidence and additive person holds. No network client.
use account_authority::Item;
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::PermissionsExt,
    path::Path,
};
mod import;
mod source;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    owner: String,
    account: String,
    machine: String,
    scope: String,
    number: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    version: u32,
    target: Target,
    registry: Value,
    global: Vec<Value>,
    metadata: Vec<Value>,
    controls: Vec<Value>,
    fences: Vec<Value>,
    stops: Vec<Value>,
    revocations: Vec<Value>,
    resets: Vec<Value>,
    generations: Vec<Value>,
    logins: Vec<Value>,
    sessions: Vec<Value>,
    guards: Vec<Value>,
    machine_sessions: Vec<Value>,
}

#[derive(Serialize, Deserialize)]
struct FileData {
    #[serde(flatten)]
    export: Export,
    uncertain: Vec<Item>,
    holds: Vec<String>,
}

impl Export {
    fn review(self) -> Result<FileData> {
        let t = &self.target;
        ensure!(
            self.version == 1
                && t.number > 0
                && t.account != "default"
                && [&t.owner, &t.account, &t.machine, &t.scope]
                    .iter()
                    .all(|x| !x.trim().is_empty()),
            "invalid version or target"
        );
        let mut holds = std::collections::BTreeSet::from([
            "cutover: person review required".to_owned(),
            "cutover: counters unproven, no automatic work".to_owned(),
        ]);
        if self.registry["enabled"] != 1
            || self.registry["revoking"] != 0
            || self.registry["portable"] == 1
            || self.metadata.len() != 1
            || self.metadata[0]["custody"] != "machine_native"
            || self.metadata[0]["credential_lifecycle"] != "ready"
        {
            holds.insert("cutover: account unavailable or unknown".into());
        }
        for row in &self.global {
            holds.insert(reason(row));
        }
        if self.controls.is_empty() {
            holds.insert("cutover: account controls unknown".into());
        }
        for control in &self.controls {
            if control["state"] != "ok" {
                let state = control["state"].as_str().unwrap_or("unknown");
                holds.insert(format!("cutover: {state}"));
                holds.insert(reason(control));
            }
        }
        if self
            .fences
            .iter()
            .any(|f| f["state"] != "confirmed" || f["action"] != "admit")
            || !self.revocations.is_empty()
            || self.stops.iter().any(|s| s["exit_recorded"] != 1)
        {
            holds.insert("cutover: check stop orders and fences".into());
        }
        if !self.resets.is_empty() {
            holds.insert("cutover: review scheduled limits".into());
        }
        let mut uncertain = vec![];
        for s in &self.sessions {
            let session = s["id"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("missing session"))?;
            let mut add = |id: String| {
                uncertain.push(Item {
                    session: session.into(),
                    id,
                })
            };
            let settings = &s["settings"];
            for flight in list(&settings["in_flight_prompts"]) {
                add(format!(
                    "flight:{}",
                    flight["command_id"].as_str().unwrap_or_default()
                ));
            }
            for key in [
                "delivery_hold",
                "steer_reservations",
                "pending_undelivered_notices",
                "stop_asked",
                "owner_turn_lost",
                "failure_hold",
            ] {
                if !settings[key].is_null() {
                    add(key.into());
                }
            }
            for input in list(&s["open_input"]) {
                add(format!("open-input:{}", input["seq"]));
            }
            if s["status"] != "exited" {
                add("worker".into());
            }
        }
        for lane in &self.guards {
            for h in list(&lane["holds"]) {
                holds.insert(reason(h));
            }
            for item in list(&lane["pending"]).iter().chain(list(&lane["effects"])) {
                let actor = item["session"]
                    .as_str()
                    .or_else(|| lane["lane"].as_str())
                    .unwrap_or_default();
                let id = item["effect"]
                    .as_str()
                    .or_else(|| item["effect_id"].as_str())
                    .unwrap_or_default();
                ensure!(!id.is_empty() && !actor.is_empty(), "invalid effect");
                uncertain.push(Item {
                    session: actor.strip_prefix("session:").unwrap_or(actor).into(),
                    id: format!("effect:{id}"),
                });
            }
        }
        uncertain.sort_by(|a, b| (&a.session, &a.id).cmp(&(&b.session, &b.id)));
        uncertain.dedup();
        if !uncertain.is_empty() {
            holds.insert("cutover: unresolved items require a person".into());
        }
        Ok(FileData {
            export: self,
            uncertain,
            holds: holds.into_iter().collect(),
        })
    }
}
fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn reason(v: &Value) -> String {
    let detail = v["reason"].as_str().unwrap_or_default();
    if detail.is_empty() {
        "cutover: missing hold reason".into()
    } else if detail.len() > 246 {
        format!("cutover: see full reason {:x}", Sha256::digest(detail))
    } else {
        format!("cutover: {detail}")
    }
}
fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path)?;
    File::open(dir)?.sync_all()?;
    Ok(())
}
fn checked(path: &Path, expected: &str) -> Result<FileData> {
    let m = path.symlink_metadata()?;
    ensure!(
        m.is_file() && m.permissions().mode() & 0o077 == 0,
        "private regular file required"
    );
    let bytes = fs::read(path)?;
    ensure!(digest(&bytes) == expected, "wrong file digest");
    let export: FileData =
        serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid file"))?;
    let validated = export.export.review()?;
    ensure!(
        serde_json::to_vec_pretty(&validated)? == bytes,
        "noncanonical or inconsistent review"
    );
    Ok(validated)
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn report(doc: &FileData, hash: &str) {
    let x = &doc.export;
    let count = |key: &str| {
        x.sessions
            .iter()
            .map(|s| list(&s[key]).len())
            .sum::<usize>()
    };
    println!(
        "{hash} sessions={} queue={} drafts={} wakeups={} approvals={} uncertain={} holds={} logins={} machine_not_exited={}",
        x.sessions.len(),
        count("queue"),
        count("drafts"),
        count("wakeups"),
        count("approvals"),
        doc.uncertain.len(),
        doc.holds.len(),
        x.logins.len(),
        x.machine_sessions
            .iter()
            .filter(|s| s["status"] != "exited")
            .count()
    );
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [
            "export",
            main,
            ledger,
            owner,
            account,
            machine,
            scope,
            number,
            path,
        ] => {
            let target = Target {
                owner: owner.to_string(),
                account: account.to_string(),
                machine: machine.to_string(),
                scope: scope.to_string(),
                number: number.parse()?,
            };
            let doc = source::read(Path::new(main), Path::new(ledger), target)?.review()?;
            let bytes = serde_json::to_vec_pretty(&doc)?;
            publish(Path::new(path), &bytes)?;
            report(&doc, &digest(&bytes));
        }
        ["check", path, hash] => report(&checked(Path::new(path), hash)?, hash),
        ["import", path, hash, scope, number, db, witness, policy] => {
            let doc = checked(Path::new(path), hash)?;
            import::holds(
                &doc,
                hash,
                scope,
                number.parse()?,
                Path::new(db),
                Path::new(witness),
                Path::new(policy),
            )?;
            report(&doc, hash);
        }
        _ => bail!(
            "export MAIN ACTORS OWNER ACCOUNT MACHINE SCOPE NUMBER FILE | check FILE SHA256 | import FILE SHA256 SCOPE NUMBER JOURNAL WITNESS POLICY"
        ),
    }
    Ok(())
}
