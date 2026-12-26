//! Immutable records joined by one attempt ID. No outcome means interrupted
//! or uncertain. Inspect selection and signed receipts before acting again.
use super::*;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) fn durable(dir: &Path, name: &str, value: &Value) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(&serde_json::to_vec(value)?)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(dir.join(name))?;
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

fn time() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .try_into()?)
}

pub(super) struct Attempt {
    dir: PathBuf,
    id: String,
    event: Value,
    previous: Option<Release>,
    pub stage: &'static str,
}

impl Attempt {
    pub fn begin(dir: &Path, action: &str, generation: Option<u64>, reason: &str) -> Result<Self> {
        let id = format!("attempt-{:032x}", rand::random::<u128>());
        let event = json!({"id":id,"started_ms":time()?,"uid":crate::local_operator::uid(),
            "login_uid":fs::read_to_string("/proc/self/loginuid").ok().and_then(|s|s.trim().parse::<u32>().ok()).filter(|v|*v!=u32::MAX),
            "action":action,"expected_generation":generation,"reason":reason});
        durable(dir, &format!("{id}.intent"), &event)?;
        Ok(Self {
            dir: dir.into(),
            id,
            event,
            previous: None,
            stage: "input",
        })
    }
    pub fn previous(&mut self, record: &Record, baseline: &Release, policy: &Policy) -> Result<()> {
        let old = record.selected(baseline)?;
        self.previous = Some(old.clone());
        self.event["previous"] = json!({"selection":record.selected,"generation":record.generation,
            "artifact":hex_sha256(old.artifact.as_bytes()),"claims":policy.verify(old).ok().map(|v|v.claims)});
        self.event["generation"] = json!(record.generation);
        Ok(())
    }
    pub fn candidate(&mut self, release: &Release, claims: &Claims, generation: u64) -> Result<()> {
        self.event["generation"] = json!(generation);
        self.event["candidate"] = json!(claims);
        durable(
            &self.dir,
            &format!("{}.candidate", self.id),
            &json!({"attempt":self.event,"release":release,"previous_release":self.previous}),
        )
    }
    pub fn end(&self, outcome: &str, detail: &Value) -> Result<Value> {
        let mut event = self.event.clone();
        event["finished_ms"] = json!(time()?);
        event["outcome"] = json!(outcome);
        event["stage"] = json!(self.stage);
        event["detail"] = detail.clone();
        durable(&self.dir, &format!("{}.outcome", self.id), &event)?;
        eprintln!("{}", event);
        Ok(event)
    }
}
