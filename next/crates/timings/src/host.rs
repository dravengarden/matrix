//! What the service tells about itself. Names and words are part of the
//! program, so nothing that a person wrote can come through here.
use crate::{Row, Timings, lock, ms, now_ms, ship::Sender};
use serde_json::{Map, Value, json};
use std::time::Duration;

const SAMPLE: Duration = Duration::from_secs(60);

/// Left on a response that was compressed, for the record of its request.
#[derive(Clone, Copy)]
pub struct Packed {
    /// Bytes before.
    pub raw: u64,
    pub took: Duration,
}

impl Timings {
    /// Something that happened once.
    pub fn note(
        &self,
        event: &'static str,
        bad: bool,
        words: &[(&'static str, &'static str)],
        numbers: &[(&'static str, u64)],
    ) {
        let words = words.iter().map(|(k, v)| ((*k).into(), json!(v)));
        let numbers = numbers.iter().map(|(k, v)| ((*k).into(), json!(v)));
        self.emit(event, bad, words.chain(numbers).collect());
    }

    fn emit(&self, event: &'static str, bad: bool, attributes: Map<String, Value>) {
        self.out.put(Row {
            service: "matrix-next",
            event,
            at_ms: now_ms(),
            trace: None,
            span: None,
            bad,
            attributes,
        });
    }

    /// Once a minute: memory, processor time and the longest pause of the one
    /// thread, with what `more` knows. `more` may block.
    pub fn sample(&self, more: impl Fn() -> Vec<(&'static str, u64)> + Clone + Send + 'static) {
        let (out, thread) = (self.clone(), self.thread.clone());
        let weak = std::sync::Arc::downgrade(&thread);
        drop(thread);
        tokio::spawn(async move {
            let mut cpu = cpu_ms();
            loop {
                tokio::time::sleep(SAMPLE).await;
                let Some(thread) = weak.upgrade() else { return };
                let late = std::mem::take(&mut lock(&thread).worst);
                let Ok(more) = tokio::task::spawn_blocking(more.clone()).await else {
                    continue;
                };
                let mut all: Map<_, _> = more
                    .into_iter()
                    .map(|(k, v)| (k.to_owned(), json!(v)))
                    .collect();
                all.insert("thread_late_ms".into(), ms(late));
                if let (Some(before), Some(now)) = (cpu, cpu_ms()) {
                    all.insert("cpu_ms".into(), json!(now.saturating_sub(before)));
                    cpu = Some(now);
                }
                if let Some(bytes) = memory_bytes() {
                    all.insert("memory_bytes".into(), json!(bytes));
                }
                out.emit("service.sample", false, all);
            }
        });
    }

    /// Whether records arrive, for the page of settings.
    pub fn status(&self) -> Value {
        self.out.status()
    }
}

impl Sender {
    fn status(&self) -> Value {
        let [arrived, batches, lost, last] = self.told();
        let last = (last > 0).then_some(last);
        json!({"arrived": arrived, "batches": batches, "lost": lost, "last_ms": last})
    }
}

/// Processor time of this process. The kernel counts in hundredths.
fn cpu_ms() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/stat").ok()?;
    // The name of the program can hold spaces, and ends with the last bracket.
    let mut fields = text.rsplit_once(')')?.1.split_whitespace().skip(11);
    let (user, system) = (fields.next()?, fields.next()?);
    Some((user.parse::<u64>().ok()? + system.parse::<u64>().ok()?) * 10)
}

fn memory_bytes() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix("VmRSS:"))?;
    Some(line.split_whitespace().next()?.parse::<u64>().ok()? * 1024)
}

/// Which build this is: the start of the digest in the name of its directory.
/// `unknown` outside of an installation.
pub(crate) fn version() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|path| of_path(path.to_str()?))
        .unwrap_or_else(|| "unknown".into())
}

fn of_path(path: &str) -> Option<String> {
    let name = path.strip_prefix("/nix/store/")?.split('/').next()?;
    let digest = name.get(..12)?;
    digest
        .bytes()
        .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
        .then(|| digest.to_owned())
}

#[test]
fn a_build_is_named_by_its_directory_only() {
    let path = "/nix/store/pw7fj1z39g2j2z8fwpwh4ilz6r2p5nzn-next-workspace-0.1.0/bin/service";
    assert_eq!(of_path(path).as_deref(), Some("pw7fj1z39g2j"));
    assert_eq!(of_path("/home/draven/private/service"), None);
}
