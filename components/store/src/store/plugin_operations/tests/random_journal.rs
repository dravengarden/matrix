//! Random commands on both journals. The answers in `random_journal.txt` were
//! recorded while the next state of an operation was still decided in SQL. Every
//! step is also compared with the rules alone.
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use serde::Serialize;

use super::*;
use crate::machine_protocol::plugin_install::{
    InstallOutcome, InstallPhase as Step, InstallReceipt, InstallRejection, InstallTarget,
    InstallUncertainty,
};
use crate::operation_budget::{OperationBudget, TimeSample};
use crate::plugin_operation::installation::{
    InstallIntent, InstallOperation, InstallPhase, InstallProblem, InstallStagingResolutionIntent,
    InstallStagingResolutionPermit, fixture as old_install, machine_fixture as install,
};
use crate::plugin_operation::{Actor, Change};

const CASES: usize = 60;
const STEPS: usize = 36;
const PLUGINS: [&str; 4] = ["victoria", "grafana", "tempo", "loki"];
const INSTALL_PHASES: [InstallPhase; 8] = [
    InstallPhase::Prepared,
    InstallPhase::SyncingAuthentication,
    InstallPhase::Installing,
    InstallPhase::MachineAcknowledged,
    InstallPhase::Completed,
    InstallPhase::AuthenticationPending,
    InstallPhase::Aborted,
    InstallPhase::NeedsAttention,
];
const INSTALL_PROBLEMS: [InstallProblem; 7] = [
    InstallProblem::Interrupted,
    InstallProblem::PreconditionsChanged,
    InstallProblem::AuthenticationSyncFailed,
    InstallProblem::TransportNotSent,
    InstallProblem::MachineRejected,
    InstallProblem::UnknownMachineOutcome,
    InstallProblem::StorageFailure,
];
const PHASES: [Phase; 10] = [
    Phase::Prepared,
    Phase::StoppingSessions,
    Phase::Uninstalling,
    Phase::MachineUninstalled,
    Phase::RestoringMachine,
    Phase::RestoringSessions,
    Phase::Completed,
    Phase::Compensated,
    Phase::Aborted,
    Phase::NeedsAttention,
];
const PROBLEMS: [Problem; 4] = [
    Problem::Interrupted,
    Problem::MachineRejected,
    Problem::UnknownMachineOutcome,
    Problem::StorageFailure,
];

/// The same numbers on every machine.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).unwrap() % limit
    }

    fn percent(&mut self, share: usize) -> bool {
        self.below(100) < share
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())]
    }

    fn outcome(&mut self) -> InstallOutcome {
        let phase = self.pick(&[Step::Prepared, Step::Staging, Step::Activating]);
        match self.below(6) {
            0 | 1 => InstallOutcome::Applied {
                revision: format!("installation-{}", "d".repeat(64))
                    .try_into()
                    .unwrap(),
            },
            2 => InstallOutcome::Rejected {
                reason: InstallRejection::TargetChanged,
            },
            3 => InstallOutcome::Pending { phase },
            4 => InstallOutcome::Unknown {
                phase: Step::Staging,
                reason: InstallUncertainty::Expired,
            },
            _ => InstallOutcome::Unknown {
                phase,
                reason: InstallUncertainty::EffectFailure,
            },
        }
    }
}

fn word(value: impl Serialize) -> String {
    match serde_json::to_value(value).unwrap() {
        serde_json::Value::Null => "-".into(),
        serde_json::Value::String(text) => text,
        other => other.to_string(),
    }
}

/// Both backends name the same refusal, except when the database itself refuses.
fn answer<T>(result: Result<T>) -> String {
    match result {
        Ok(_) => "ok".into(),
        Err(error) => {
            let text = error.to_string();
            let database = error.is::<sqlx::Error>()
                || text.contains("UNIQUE constraint")
                || text.contains("duplicate key");
            if database {
                "the database refused".into()
            } else {
                text
            }
        }
    }
}

fn outcome(receipt: &InstallReceipt) -> String {
    match &receipt.outcome {
        InstallOutcome::Applied { .. } => "applied".into(),
        InstallOutcome::Rejected { .. } => "rejected".into(),
        InstallOutcome::Pending { phase } => format!("pending:{}", word(phase)),
        InstallOutcome::Unknown { phase, .. } => format!("unknown:{}", word(phase)),
    }
}

fn budget() -> (i64, OperationBudget) {
    let expires = chrono::Utc::now().timestamp_millis() + 60_000;
    let budget = OperationBudget::new(expires, Duration::from_mins(1), TimeSample::now());
    (expires, budget)
}

struct Journal<'a> {
    store: &'a Store,
    numbers: Numbers,
    machine: String,
    case: usize,
    installs: Vec<InstallIntent>,
    uninstalls: Vec<UninstallIntent>,
    out: String,
}

impl Journal<'_> {
    fn id(&self, kind: &str) -> String {
        let number = self.installs.len() + self.uninstalls.len();
        format!("{kind}{:03}-{number:03}", self.case)
    }

    async fn install_state(&self, intent: &InstallIntent) -> (InstallOperation, bool) {
        let id = &intent.operation_id;
        let operation = self.store.plugin_install_operation(id).await.unwrap();
        let resolution = self.store.plugin_install_staging_resolution(id).await;
        (operation.unwrap(), resolution.unwrap().is_some())
    }

    async fn uninstall_state(&self, intent: &UninstallIntent) -> Operation {
        let id = &intent.operation_id;
        let operation = self.store.plugin_uninstall_operation(id).await.unwrap();
        operation.unwrap()
    }

    async fn note_install(&mut self, intent: &InstallIntent, command: &str, answer: &str) {
        let (operation, resolved) = self.install_state(intent).await;
        writeln!(
            self.out,
            "  {} {command}: {answer} => {} {} {} {}{}",
            &intent.operation_id[intent.operation_id.len() - 7..],
            operation.phase.as_str(),
            word(operation.problem),
            word(operation.attention_from),
            operation
                .machine_receipt
                .as_ref()
                .map_or("-".into(), outcome),
            if resolved { " resolved" } else { "" },
        )
        .unwrap();
    }

    async fn slot_is_held(&self, plugin: &str) -> bool {
        self.held_slots().await.contains(plugin)
    }

    /// The slots that the rules alone call held.
    async fn held_slots(&self) -> BTreeSet<String> {
        let mut held = BTreeSet::new();
        for intent in &self.installs {
            let (operation, resolved) = self.install_state(intent).await;
            if operation.holds_slot(resolved) {
                held.insert(intent.plugin_id.clone());
            }
        }
        for intent in &self.uninstalls {
            if self.uninstall_state(intent).await.holds_slot() {
                held.insert(intent.plugin_id.clone());
            }
        }
        held
    }

    async fn begin_install(&mut self) {
        let plugin = self.numbers.pick(&PLUGINS);
        let again = !self.installs.is_empty() && self.numbers.percent(10);
        let mut intent = if again {
            let known = self.numbers.below(self.installs.len());
            self.installs[known].clone()
        } else if self.numbers.percent(20) {
            old_install(&self.id("i"))
        } else {
            install(&self.id("i"))
        };
        intent.machine_id.clone_from(&self.machine);
        intent.plugin_id = plugin.into();
        let free = !again && !self.slot_is_held(plugin).await;
        let result = self.store.begin_plugin_install(&intent).await;
        let begun = result.is_ok();
        assert_eq!(begun, free);
        writeln!(
            self.out,
            "  install {plugin}{}: {}",
            if again { " again" } else { "" },
            answer(result)
        )
        .unwrap();
        if begun {
            self.installs.push(intent);
        }
    }

    async fn begin_uninstall(&mut self) {
        let plugin = self.numbers.pick(&PLUGINS);
        let mut intent = fixture(&self.id("u"));
        intent.machine_id.clone_from(&self.machine);
        intent.plugin_id = plugin.into();
        let free = !self.slot_is_held(plugin).await;
        let result = self.store.begin_plugin_uninstall(&intent).await;
        let begun = result.is_ok();
        assert_eq!(begun, free);
        writeln!(self.out, "  uninstall {plugin}: {}", answer(result)).unwrap();
        if begun {
            self.uninstalls.push(intent);
        }
    }

    async fn advance_install(&mut self, intent: &InstallIntent) {
        let before = self.install_state(intent).await.0;
        let now = before.phase;
        let from = if self.numbers.percent(90) {
            now
        } else {
            self.numbers.pick(&INSTALL_PHASES)
        };
        let next: Vec<_> = INSTALL_PHASES
            .into_iter()
            .filter(|to| from.permits(*to))
            .filter(|to| *to != InstallPhase::NeedsAttention || self.numbers.percent(20))
            .collect();
        let to = if next.is_empty() || self.numbers.percent(15) {
            self.numbers.pick(&INSTALL_PHASES)
        } else {
            self.numbers.pick(&next)
        };
        let wanted = matches!(
            to,
            InstallPhase::Aborted
                | InstallPhase::NeedsAttention
                | InstallPhase::AuthenticationPending
        );
        let problem =
            (wanted != self.numbers.percent(10)).then(|| self.numbers.pick(&INSTALL_PROBLEMS));
        let result = self
            .store
            .advance_plugin_install(intent, from, to, problem)
            .await;
        if result.is_ok() {
            let after = self.install_state(intent).await.0;
            let next = before.advanced(to, problem, after.updated_at_ms);
            assert_eq!(next.unwrap(), after);
        }
        let command = format!("{}>{} {}", from.as_str(), to.as_str(), word(problem));
        self.note_install(intent, &command, &answer(result)).await;
    }

    async fn receive(&mut self, intent: &InstallIntent, reconcile: bool) {
        let before = self.install_state(intent).await.0;
        // Only schema two has a Machine step. An old install cannot get a receipt.
        let Ok(step) = intent.machine_step() else {
            return;
        };
        let receipt = InstallReceipt {
            request_digest: step.request_digest().unwrap(),
            step,
            outcome: self.numbers.outcome(),
        };
        let result = if reconcile {
            self.store
                .reconcile_plugin_install_receipt(&before, &receipt)
                .await
        } else {
            self.store
                .record_plugin_install_receipt(intent, &receipt)
                .await
        };
        if let Ok(saved) = &result {
            assert_eq!(*saved, self.install_state(intent).await.0);
            let next = if reconcile {
                before.reconciled(receipt.clone(), saved.updated_at_ms)
            } else {
                before.received(receipt.clone(), saved.updated_at_ms)
            };
            assert_eq!(next.unwrap(), *saved);
        }
        let command = format!(
            "{} {}",
            if reconcile { "reconcile" } else { "receipt" },
            outcome(&receipt)
        );
        self.note_install(intent, &command, &answer(result)).await;
    }

    async fn abort_install(&mut self, intent: &InstallIntent) {
        let (before, resolved) = self.install_state(intent).await;
        let result = self.store.abort_unsent_plugin_install(intent).await;
        match (&result, before.unsent_aborted(resolved, 0)) {
            (Ok(saved), Ok(next)) => {
                assert_eq!(*saved, self.install_state(intent).await.0);
                let updated_at_ms = saved.updated_at_ms;
                assert_eq!(
                    *saved,
                    InstallOperation {
                        updated_at_ms,
                        ..next
                    }
                );
            }
            (Err(error), Err(refused)) => assert_eq!(error.to_string(), refused.to_string()),
            (result, next) => panic!("{result:?} is not {next:?}"),
        }
        self.note_install(intent, "abort unsent", &answer(result))
            .await;
    }

    async fn resolve_install(&mut self, intent: &InstallIntent) {
        let before = self.install_state(intent).await.0;
        let number = self.numbers.below(1_000_000);
        let resolution = InstallStagingResolutionIntent {
            schema: 1,
            resolution_id: format!("resolution-{:03}-{number:06}", self.case),
            operation_id: intent.operation_id.clone(),
            service_id: intent.service_id.clone(),
            actor: Actor::Admin {
                account: "local-operator".into(),
            },
            machine_id: intent.machine_id.clone(),
            plugin_id: intent.plugin_id.clone(),
            operation_digest: crate::machine_protocol::plugin_step::digest(
                &serde_json::to_vec(&before).unwrap(),
            ),
            observed_target: InstallTarget::Vacant {},
        };
        let permit = InstallStagingResolutionPermit::new(resolution, budget().1);
        let result = self
            .store
            .resolve_plugin_install_staging(&permit, &before)
            .await;
        self.note_install(intent, "resolve staging", &answer(result))
            .await;
    }

    async fn note_uninstall(&mut self, intent: &UninstallIntent, command: &str, answer: &str) {
        let operation = self.uninstall_state(intent).await;
        writeln!(
            self.out,
            "  {} {command}: {answer} => {} {} {} {}",
            &intent.operation_id[intent.operation_id.len() - 7..],
            operation.phase.as_str(),
            word(operation.problem),
            word(operation.cause),
            word(operation.attention_from),
        )
        .unwrap();
    }

    async fn advance_uninstall(&mut self, intent: &UninstallIntent) {
        let before = self.uninstall_state(intent).await;
        let now = before.phase;
        let from = if self.numbers.percent(90) {
            now
        } else {
            self.numbers.pick(&PHASES)
        };
        let next: Vec<_> = PHASES
            .into_iter()
            .filter(|to| from.permits(*to))
            .filter(|to| *to != Phase::NeedsAttention || self.numbers.percent(20))
            .collect();
        let to = if next.is_empty() || self.numbers.percent(15) {
            self.numbers.pick(&PHASES)
        } else {
            self.numbers.pick(&next)
        };
        let problem = self
            .numbers
            .percent(50)
            .then(|| self.numbers.pick(&PROBLEMS));
        let result = self
            .store
            .advance_plugin_uninstall(&intent.operation_id, from, to, problem)
            .await;
        if result.is_ok() {
            let after = self.uninstall_state(intent).await;
            let change = Change::of(from, to, problem);
            assert_eq!(before.changed(change, after.updated_at_ms), after);
        }
        let command = format!("{}>{} {}", from.as_str(), to.as_str(), word(problem));
        self.note_uninstall(intent, &command, &answer(result)).await;
    }

    async fn resolve_uninstall(&mut self, intent: &UninstallIntent) {
        let before = self.uninstall_state(intent).await;
        let number = self.numbers.below(1_000_000);
        let actor = Actor::Admin {
            account: "local-operator".into(),
        };
        let id = format!("resolution-{:03}-{number:06}", self.case);
        let result = match ResolutionIntent::new(id, actor, &before, budget().0) {
            Ok(resolution) => self
                .store
                .resolve_plugin_uninstall(&ResolutionPermit::for_test(resolution))
                .await
                .map(|receipt| receipt.resolved_at_ms),
            Err(error) => Err(error),
        };
        self.note_uninstall(intent, "resolve", &answer(result))
            .await;
    }

    /// What a start does. Every open slot gets a fence.
    async fn restart(&mut self) {
        let held = self.held_slots().await;
        let mut fences = BTreeSet::new();
        for operation in self
            .store
            .recover_plugin_installs("service-test")
            .await
            .unwrap()
        {
            if operation.intent.machine_id == self.machine {
                assert_eq!(
                    self.install_state(&operation.intent).await,
                    (operation.clone(), false)
                );
                fences.insert(operation.intent.plugin_id);
            }
        }
        for operation in self
            .store
            .recover_plugin_uninstalls("service-test")
            .await
            .unwrap()
        {
            if operation.intent.machine_id == self.machine {
                assert_eq!(self.uninstall_state(&operation.intent).await, operation);
                fences.insert(operation.intent.plugin_id);
            }
        }
        assert_eq!(fences, held);
        let mut unfinished: Vec<_> = self
            .store
            .unfinished_plugin_uninstalls()
            .await
            .unwrap()
            .into_iter()
            .filter(|(machine, _)| *machine == self.machine)
            .map(|(_, plugin)| plugin)
            .collect();
        unfinished.sort();
        writeln!(
            self.out,
            "  restart: fences {fences:?}, unfinished uninstalls {unfinished:?}"
        )
        .unwrap();
        for intent in self.installs.clone() {
            self.note_install(&intent, "after", "").await;
        }
        for intent in self.uninstalls.clone() {
            self.note_uninstall(&intent, "after", "").await;
        }
    }

    async fn step(&mut self) {
        match self.numbers.below(100) {
            0..=15 => self.begin_install().await,
            16..=25 => self.begin_uninstall().await,
            26..=30 => self.restart().await,
            31..=72 if !self.installs.is_empty() => {
                // The newest one is the most likely to be open.
                let newest = self.installs.len() - 1;
                let index = if self.numbers.percent(70) {
                    newest
                } else {
                    self.numbers.below(newest + 1)
                };
                let intent = self.installs[index].clone();
                let now = self.install_state(&intent).await.0;
                // Mostly the command that fits, so that the long paths are reached.
                let command = match (now.phase, now.attention_from) {
                    _ if self.numbers.percent(30) => self.numbers.below(5),
                    (InstallPhase::Installing, _) if intent.schema == 2 => 1,
                    (InstallPhase::NeedsAttention, Some(InstallPhase::Prepared)) => 3,
                    (InstallPhase::NeedsAttention, _) => 2 + 2 * self.numbers.below(2),
                    _ => 0,
                };
                match command {
                    0 => self.advance_install(&intent).await,
                    1 => self.receive(&intent, false).await,
                    2 => self.receive(&intent, true).await,
                    3 => self.abort_install(&intent).await,
                    _ => self.resolve_install(&intent).await,
                }
            }
            _ if !self.uninstalls.is_empty() => {
                let index = self.numbers.below(self.uninstalls.len());
                let intent = self.uninstalls[index].clone();
                let now = self.uninstall_state(&intent).await.phase;
                let command = match now {
                    _ if self.numbers.percent(30) => self.numbers.below(3),
                    Phase::MachineUninstalled => self.numbers.below(2),
                    Phase::NeedsAttention => 2,
                    _ => 0,
                };
                match command {
                    0 => self.advance_uninstall(&intent).await,
                    1 => {
                        let result = self.store.commit_plugin_uninstall(&intent).await;
                        self.note_uninstall(&intent, "commit", &answer(result))
                            .await;
                    }
                    _ => self.resolve_uninstall(&intent).await,
                }
            }
            _ => {}
        }
    }
}

async fn answers(store: &Store) -> String {
    store.migrate().await.unwrap();
    let mut journal = Journal {
        store,
        numbers: Numbers(20_261_224),
        machine: String::new(),
        case: 0,
        installs: Vec::new(),
        uninstalls: Vec::new(),
        out: String::new(),
    };
    for case in 0..CASES {
        journal.case = case;
        journal.machine = format!("machine-{case}");
        journal.installs.clear();
        journal.uninstalls.clear();
        writeln!(journal.out, "{case}").unwrap();
        for _ in 0..STEPS {
            journal.step().await;
        }
        journal.restart().await;
    }
    journal.out
}

async fn check(url: &str) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect(url, root.path().join("artifacts"))
        .await
        .unwrap();
    let answers = answers(&store).await;
    if answers != include_str!("random_journal.txt") {
        let path = std::env::temp_dir().join("random-journal.txt");
        std::fs::write(&path, &answers).unwrap();
        panic!(
            "the answers differ from the recorded ones: {}",
            path.display()
        );
    }
}

#[tokio::test]
async fn sqlite_random_journal_is_as_recorded() {
    check("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_random_journal_is_as_recorded() {
    let (_, url) = std::env::vars()
        .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
        .expect("the PostgreSQL gate names an isolated empty database");
    check(&url).await;
}

fn files_with(directory: &Path, statements: &[String], found: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            if !path.ends_with("tests") {
                files_with(&path, statements, found);
            }
        } else if path.extension().is_some_and(|extension| extension == "rs")
            && !path.ends_with("tests.rs")
        {
            let text = std::fs::read_to_string(&path).unwrap();
            if statements.iter().any(|statement| text.contains(statement)) {
                found.insert(path.file_name().unwrap().to_string_lossy().into_owned());
            }
        }
    }
}

/// A move closes the tables. Whatever reads them elsewhere would then see an old
/// state without an error.
#[test]
fn the_statements_on_the_journals_are_in_known_files() {
    let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
    let statements: Vec<_> = ["FROM", "INTO", "UPDATE", "JOIN", "TABLE"]
        .iter()
        .flat_map(|verb| ["install", "uninstall"].map(|kind| format!("{verb} plugin_{kind}_")))
        .collect();
    let mut found = BTreeSet::new();
    for directory in ["components", "src"] {
        files_with(&root.join(directory), &statements, &mut found);
    }
    let known = [
        // The journals.
        "fill.rs",
        "plugin_installations.rs",
        "plugin_operations.rs",
        // Admission of an Agent's next session.
        "advance.rs",
        // The guards of the purge.
        "queries.rs",
        "session_work.rs",
        // Only their tests.
        "pg.rs",
        "prompt_dispatches.rs",
        "upgrade_api.rs",
    ];
    assert_eq!(found, known.map(str::to_owned).into());
}
