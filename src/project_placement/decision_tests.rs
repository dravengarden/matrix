//! What the placement answers to its readers, over random edits. The answers in
//! `decision_answers.txt` were recorded before the placement had a source of its own.
use super::*;
use std::fmt::Write as _;

const CASES: u32 = 400;
const MACHINES: [&str; 5] = ["ovh", "hawk", "falcon", "sparrow", "never-named"];

/// The same numbers on every machine.
pub(super) struct Numbers(pub(super) u64);

impl Numbers {
    pub(super) fn below(&mut self, limit: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).unwrap() % limit
    }

    pub(super) fn percent(&mut self, share: usize) -> bool {
        self.below(100) < share
    }

    pub(super) fn policy(&mut self) -> Policy {
        Policy {
            agent_mode: [Mode::Disabled, Mode::Local, Mode::Remote, Mode::Either][self.below(4)],
            hosts_projects: self.percent(70),
            remote_targets: self.percent(60).then(|| {
                MACHINES
                    .iter()
                    .filter(|_| self.percent(40))
                    .map(|id| (*id).to_owned())
                    .collect()
            }),
        }
    }
}

fn bit(value: bool) -> char {
    if value { '1' } else { '0' }
}

/// Everything a reader takes from a snapshot, except the random revision.
pub(super) fn answers(placement: &Configuration) -> String {
    let mut line = String::new();
    for runtime in MACHINES {
        line.extend(MACHINES.map(|target| bit(placement.allows(runtime, target))));
        line.push(' ');
    }
    line.extend(MACHINES.map(|id| bit(placement.policy(id).hosts_projects)));
    let default = placement.default_runtime_machine_id.as_deref();
    write!(line, " default={}", default.unwrap_or("-")).unwrap();
    line
}

#[test]
fn random_edits_give_the_recorded_answers() {
    let mut numbers = Numbers(20_261_223);
    let mut out = String::new();
    for case in 0..CASES {
        let dir = tempfile::tempdir().unwrap();
        let first = numbers.percent(70).then(|| "ovh".to_owned());
        let store = Store::new(dir.path(), first).unwrap();
        let mut results = String::new();
        for _ in 0..numbers.below(5) {
            let known = store.snapshot().revision;
            let stale = numbers.percent(15);
            let expected = if stale { "stale" } else { &known };
            let machine = MACHINES[numbers.below(4)].to_owned();
            let policy = numbers.policy();
            let preferred = numbers.percent(30);
            match store.update(expected, machine, policy, preferred) {
                Ok(saved) => {
                    assert_ne!(saved.revision, known);
                    assert_eq!(saved.revision, store.snapshot().revision);
                    results.push('s');
                }
                Err(error) => {
                    assert_eq!(
                        error.to_string(),
                        "Machine policies changed; reload before saving"
                    );
                    assert_eq!(store.snapshot().revision, known);
                    results.push('r');
                }
            }
        }
        let now = store.snapshot();
        let file = dir.path().join("project-placement.json");
        if results.contains('s') {
            // The file is the snapshot, byte for byte, and a restart reads it back.
            assert_eq!(
                std::fs::read(&file).unwrap(),
                serde_json::to_vec_pretty(&now).unwrap()
            );
            let restart = Store::new(dir.path(), Some("other".into())).unwrap();
            assert_eq!(
                serde_json::to_value(restart.snapshot()).unwrap(),
                serde_json::to_value(&now).unwrap()
            );
        } else {
            assert_eq!(now.revision, "bootstrap");
            assert!(!file.exists());
        }
        writeln!(out, "{case} {} [{results}]", answers(&now)).unwrap();
    }
    assert_recorded(&out);
}

#[test]
fn a_file_that_cannot_be_read_refuses_the_start() {
    for (text, message) in [
        ("", "EOF while parsing"),
        ("{}", "missing field `schema`"),
        (
            r#"{"schema":2,"revision":"a","default_runtime_machine_id":null,"machines":{}}"#,
            "invalid project placement configuration",
        ),
        (
            r#"{"schema":1,"revision":"","default_runtime_machine_id":null,"machines":{}}"#,
            "invalid project placement configuration",
        ),
        (
            r#"{"schema":1,"revision":"a","default_runtime_machine_id":null,"machines":{},"lost":true}"#,
            "unknown field `lost`",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("project-placement.json"), text).unwrap();
        let error = Store::new(dir.path(), None).err().unwrap().to_string();
        assert!(error.contains(message), "{text}: {error}");
    }
}

fn assert_recorded(out: &str) {
    if out != include_str!("decision_answers.txt") {
        let path = std::env::temp_dir().join("placement-decision-answers.txt");
        std::fs::write(&path, out).unwrap();
        panic!(
            "the answers differ from the recorded ones: {}",
            path.display()
        );
    }
}
