use std::collections::BTreeSet;

use rand::{Rng as _, SeedableRng as _, rngs::StdRng, seq::SliceRandom as _};

use super::{
    super::ledger::{self as rows, Entry, Touches, WorkflowTables},
    *,
};
use crate::actor_ledger::{HomeWriter, Ledger, RecoveryEvidence, Startup, WriteClass};
use crate::store::{
    NoticeDeliveryState, Store,
    fixtures::{session, workflow, workflow_agent},
    workflows::types::{
        AdmitWorkflowOutcome as Admission, WorkflowAgentWorkspaceMode as Workspace,
        WorkflowNoticeRecord, completion_id_for_workflow,
    },
};

const BOOTS: [&str; 2] = ["boot-a", "boot-b"];
const SESSIONS: [&str; 3] = ["a", "b", "c"];

struct Both {
    store: Store,
    all: Vec<Run>,
    /// The rows of the same workflows, and what was last written to them.
    ledger: Ledger,
    written: Vec<Entry>,
    /// The step said it.
    event: Option<Event>,
    rng: StdRng,
    now_ms: i64,
    next: usize,
    /// A script that says very much.
    talks: bool,
    /// Every answer that was not simply "done".
    seen: BTreeSet<String>,
}

fn name(answer: &impl std::fmt::Debug) -> String {
    let text = format!("{answer:?}");
    let end = text.find(['(', '{', ' ']).unwrap_or(text.len());
    match text.split_once("reason: ") {
        Some((_, reason)) => reason.trim_end_matches([' ', '}']).to_owned(),
        None => text[..end].to_owned(),
    }
}

impl Both {
    async fn new(dir: &std::path::Path) -> Self {
        let url = format!("sqlite://{}?mode=rwc", dir.join("main.sqlite").display());
        let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
        store.migrate().await.unwrap();
        for id in SESSIONS {
            store.insert_session(&session(id)).await.unwrap();
        }
        std::fs::create_dir(dir.join("home")).unwrap();
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        let home = dir.join("home");
        let mut home = HomeWriter::open(&home, 10, 1024, Startup::Live, evidence).unwrap();
        home.install_core::<WorkflowTables>().unwrap();
        Self {
            store,
            all: Vec::new(),
            ledger: Ledger::start(home),
            written: Vec::new(),
            event: None,
            rng: StdRng::seed_from_u64(18),
            now_ms: 1_000,
            next: 0,
            talks: false,
            seen: BTreeSet::new(),
        }
    }

    fn number(&mut self) -> usize {
        self.next += 1;
        self.next
    }

    fn boot(&mut self) -> &'static str {
        BOOTS[self.rng.gen_range(0..2)]
    }

    /// Mostly the process whose caller waits for it.
    fn boot_of(&mut self, at: usize) -> String {
        match &self.all[at].record.sync_wait_owner {
            Some(owner) if self.rng.gen_bool(0.8) => owner.clone(),
            _ => self.boot().into(),
        }
    }

    async fn start(&mut self) {
        let n = self.number();
        let parent = SESSIONS[self.rng.gen_range(0..3)];
        let mut new = New {
            description: "é\0".repeat(400),
            script_path: Some("a\0b".into()),
            ..workflow(&format!("wf-{n:04}"), parent, self.now_ms)
        };
        if self.rng.gen_bool(0.6) {
            new.sync_wait_reserved = true;
            new.sync_wait_owner = Some(self.boot().into());
            new.sync_wait_lease_until_ms = Some(self.now_ms + self.rng.gen_range(0..3_000));
        }
        let held = self.all.iter().filter(|run| run.record.is_held());
        let own = held
            .clone()
            .filter(|run| run.record.parent_session_id == parent);
        let counts = Counts {
            session: count(own.count()),
            machine: count(held.count()),
        };
        let main = self.store.admit_workflow(new.clone()).await.unwrap();
        match (main, over_limit(counts)) {
            (Admission::Admitted(main), None) => {
                self.all.push(admitted(new));
                assert_eq!(self.all.last().unwrap().record, *main);
                self.write(self.all.len() - 1);
            }
            (Admission::SessionConcurrencyLimit, Some(Full::Session))
            | (Admission::MachineConcurrencyLimit, Some(Full::Machine)) => {
                self.seen
                    .insert(format!("{:?}", over_limit(counts).unwrap()));
            }
            other => panic!("{other:?}"),
        }
    }

    fn load(&self) -> Load {
        let agents = || self.all.iter().flat_map(|run| &run.agents);
        Load {
            active: count(agents().filter(|agent| agent.works()).count()),
            total: count(agents().filter(|agent| agent.is_held()).count()),
            progressing: agents().any(Agent::progresses),
        }
    }

    fn room(&self, new: bool) -> Room {
        self.load().room(Load::default(), new)
    }

    /// Write what the step changed, as the actor does.
    fn write(&mut self, at: usize) {
        let entry = Entry {
            run: self.all[at].clone(),
            asked: true,
            told: false,
            clear_generation: 0,
        };
        let (event, before) = (self.event.take(), self.written.get(at).cloned());
        let after = entry.clone();
        let write = move |home: &mut HomeWriter| {
            home.core::<WorkflowTables, _>(|tx| match &before {
                None => rows::begin(tx, &after),
                Some(before) => rows::update(tx, before, &after, event.as_ref()),
            })
        };
        self.ledger.write(WriteClass::Control, write).unwrap();
        match self.written.get_mut(at) {
            Some(written) => *written = entry,
            None => self.written.push(entry),
        }
    }

    /// Every question has the same answer on both sides.
    async fn compare_all(&self) {
        let (store, ledger) = (&self.store, &self.ledger);
        for entry in &self.written {
            let id = &entry.run.record.workflow_id;
            let own = ledger.read(|db| rows::one(db, id, Touches::All)).unwrap();
            assert_eq!(own.as_ref(), Some(entry));
            let main = store.list_workflow_events(id, 9).await.unwrap();
            assert_eq!(ledger.read(|db| rows::events(db, id, 9)).unwrap(), main);
        }
        for parent in SESSIONS {
            let main = store.list_workflows(parent).await.unwrap();
            assert_eq!(ledger.read(|db| rows::of_parent(db, parent)).unwrap(), main);
            for run in main {
                let operation = &run.operation_id;
                let own = ledger.read(|db| rows::by_operation(db, parent, operation));
                assert_eq!(own.unwrap(), Some(run));
            }
        }
        let mut main = store.non_terminal_or_unconfirmed_workflows().await.unwrap();
        main.sort_by(|a, b| a.workflow_id.cmp(&b.workflow_id));
        assert_eq!(ledger.read(rows::held).unwrap(), main);
        let main = store.list_workflows_pending_target_purge(9).await.unwrap();
        assert_eq!(ledger.read(|db| rows::purgeable(db, 9)).unwrap(), main);
        let mut main = store.non_confirmed_workflow_agents().await.unwrap();
        let mut own = ledger.read(rows::held_agents).unwrap();
        for agent in &own {
            let same = ledger.read(|db| rows::agent_in(db, &agent.session_id));
            assert_eq!(same.unwrap().as_ref(), Some(agent));
        }
        main.sort_by(|a, b| a.agent_id.cmp(&b.agent_id));
        own.sort_by(|a, b| a.agent_id.cmp(&b.agent_id));
        assert_eq!(own, main);
        let load = ledger.read(|db| rows::load(db, "host-a")).unwrap();
        assert_eq!(load, self.load());
    }

    /// The workflow of both is the same.
    async fn compare(&mut self, at: usize, step: &str) {
        self.write(at);
        let (run, store) = (&self.all[at], &self.store);
        let id = &run.record.workflow_id;
        let main = store.get_workflow_by_id(id).await.unwrap();
        assert_eq!(main.as_ref(), Some(&run.record), "{step}");
        assert_eq!(
            store.list_workflow_agents(id).await.unwrap(),
            run.agents,
            "{step}"
        );
        for (rpc, receipt) in &run.receipts {
            let main = store.workflow_rpc_receipt(id, rpc).await.unwrap();
            assert_eq!(main.as_ref(), Some(receipt), "{step}");
        }
        assert_eq!(count(run.receipts.len()), run.receipt_count);
        let notice = store
            .workflow_notice(
                &run.record.parent_session_id,
                &completion_id_for_workflow(id),
            )
            .await
            .unwrap();
        let held = notice.filter(|notice| notice.state == NoticeDeliveryState::PendingSync);
        assert_eq!(
            held.map(|notice| notice.notice_text),
            run.held_notice,
            "{step}"
        );
    }

    fn an_rpc(&mut self, at: usize) -> String {
        let known: Vec<_> = self.all[at].receipts.keys().cloned().collect();
        match known.choose(&mut self.rng) {
            Some(rpc) if self.rng.gen_bool(0.3) => rpc.clone(),
            _ => format!("rpc-{:05}", self.number()),
        }
    }

    fn an_agent(&mut self, at: usize) -> Option<Agent> {
        self.all[at].agents.choose(&mut self.rng).cloned()
    }

    fn args_hash(&mut self) -> &'static str {
        ["h", "h", "h", "other"][self.rng.gen_range(0..4)]
    }

    async fn workflow_step(&mut self, at: usize, step: usize) {
        let now_ms = self.now_ms;
        let id = self.all[at].record.workflow_id.clone();
        match step {
            0 => {
                let incarnation = if self.rng.gen_bool(0.9) {
                    self.all[at].record.run_incarnation.clone()
                } else {
                    "another".into()
                };
                let main = self.store.mark_workflow_running(&id, &incarnation, now_ms);
                let main = main.await.unwrap().is_some();
                assert_eq!(self.all[at].run(&incarnation, now_ms), main);
            }
            1 => {
                let long = self.rng.gen_bool(if self.talks { 1.0 } else { 0.2 });
                let new = NewEvent {
                    workflow_id: id,
                    rpc_id: self.an_rpc(at),
                    args_hash: self.args_hash().into(),
                    kind: [EventKind::Log, EventKind::Phase][self.rng.gen_range(0..2)],
                    phase_name: self.rng.gen_bool(0.5).then(|| "p\0é".repeat(200)),
                    body: "é\0x".repeat(if long { 9_000 } else { 3 }),
                    now_ms,
                };
                let main = self.store.record_workflow_event(new.clone()).await.unwrap();
                self.seen.insert(name(&main));
                assert_eq!(self.all[at].event(new), main);
                if let EventOutcome::Recorded(event) = main {
                    self.event = Some(event);
                }
            }
            2 => self.end(at, &id).await,
            3 => {
                let boot = self.boot_of(at);
                let main = self
                    .store
                    .try_consume_sync_wait_notice(&id, &boot, "{}", now_ms);
                let main = main.await.unwrap().is_some();
                assert_eq!(self.all[at].take(&boot, "{}", now_ms), main);
                self.seen.insert(format!("taken {main}"));
            }
            4 => {
                let boot = self.boot_of(at);
                let main = self.store.release_sync_wait_and_enqueue(&id, &boot, now_ms);
                let main = main.await.unwrap();
                assert_eq!(self.all[at].release(&boot, now_ms).is_some(), main);
                self.seen.insert(format!("released {main}"));
            }
            5 => {
                let plan = self.rng.gen_bool(0.3);
                let main = self.store.mark_workflow_cancelling(&id, plan, now_ms);
                let main = main.await.unwrap().is_some();
                assert_eq!(self.all[at].cancel(plan, now_ms), main);
            }
            6 => {
                let main = self
                    .store
                    .mark_workflow_target_cleanup_confirmed(&id, now_ms);
                main.await.unwrap().unwrap();
                self.all[at].target_clean(now_ms);
            }
            _ => {
                self.store
                    .mark_workflow_target_purged(&id, now_ms)
                    .await
                    .unwrap();
                self.all[at].purged(now_ms);
            }
        }
    }

    async fn end(&mut self, at: usize, id: &str) {
        let states = [
            State::Completed,
            State::Failed,
            State::Expired,
            State::Stopped,
            State::Interrupted,
        ];
        let end = End {
            workflow_id: id.into(),
            terminal_state: states[self.rng.gen_range(0..5)],
            exit_code: Some(1),
            error_line: None,
            error_message: Some("é\0".repeat(3_000)),
            output_tail: "é".repeat(40_000),
            output_total_bytes: 80_000,
            output_truncated: true,
            target_cleanup_confirmed: self.rng.gen_bool(0.5),
            notice_text: "n\0é".repeat(20_000),
            current_boot_id: self.boot_of(at),
            suppress_notice: self.rng.gen_bool(0.1),
            now_ms: self.now_ms,
        };
        let main = self
            .store
            .settle_workflow_terminal(end.clone())
            .await
            .unwrap();
        let ended = self.all[at].end(end, false);
        assert_eq!(ended.is_some(), main.is_some());
        let (Some(main), Some(ended)) = (main, ended) else {
            return;
        };
        let told = |notice: &WorkflowNoticeRecord| notice.state == NoticeDeliveryState::Enqueued;
        let tell = main.notice.filter(told).map(|notice| notice.notice_text);
        assert_eq!(ended.tell, tell);
        let mut stopped: Vec<_> = main
            .stopped_agents
            .into_iter()
            .map(|one| one.agent_id)
            .collect();
        stopped.sort();
        assert_eq!(ended.stopped, stopped);
        self.seen
            .insert(format!("{:?}", self.all[at].record.handoff_state));
    }

    /// What touches more than one workflow.
    async fn wide_step(&mut self, step: usize) {
        let now_ms = self.now_ms;
        let parent = SESSIONS[self.rng.gen_range(0..3)];
        match step {
            0 => {
                let boot = self.boot();
                let main = self
                    .store
                    .promote_orphaned_pending_sync_notices(boot, now_ms);
                let main = main.await.unwrap();
                let main: Vec<_> = main.into_iter().map(|one| one.notice_text).collect();
                let runs = self.all.iter_mut();
                let own: Vec<_> = runs
                    .filter_map(|run| run.release_lost(boot, now_ms))
                    .collect();
                self.seen.insert(format!("lost {}", !own.is_empty()));
                assert_eq!(own, main);
            }
            1 => {
                let main = self
                    .store
                    .mark_workflows_cancelling_for_parent(parent, true, now_ms);
                let main = main.await.unwrap().len();
                let runs = self.all.iter_mut();
                let own = runs.filter(|run| run.record.parent_session_id == parent);
                assert_eq!(
                    own.filter_map(|run| run.cancel(true, now_ms).then_some(()))
                        .count(),
                    main
                );
            }
            2 => {
                let main = self.store.mark_workflows_cancelling_for_account("", now_ms);
                let main = main.await.unwrap().len();
                let runs = self.all.iter_mut();
                assert_eq!(
                    runs.filter_map(|run| run.cancel(false, now_ms).then_some(()))
                        .count(),
                    main
                );
            }
            3 => {
                let mut tx = match &self.store.backend {
                    crate::store::StorageBackend::Sqlite(db) => db.pool.begin().await.unwrap(),
                    crate::store::StorageBackend::Postgres(_) => unreachable!(),
                };
                crate::store::workflows::clear_on_transcript_clear_sqlite(&mut tx, parent, now_ms)
                    .await
                    .unwrap();
                tx.commit().await.unwrap();
                let runs = self.all.iter_mut();
                for run in runs.filter(|run| run.record.parent_session_id == parent) {
                    run.clear(now_ms);
                }
            }
            _ => {
                let before = now_ms - self.rng.gen_range(0..40);
                let main = self
                    .store
                    .fail_orphaned_pending_rpc_receipts(before, now_ms);
                let main = main.await.unwrap();
                let own = self.all.iter_mut().map(|run| run.fail_lost(before, now_ms));
                assert_eq!(own.sum::<u64>(), main);
                self.seen.insert(format!("orphaned {}", main > 0));
            }
        }
    }

    async fn new_agent(&mut self, at: usize) {
        let (n, now_ms) = (self.number(), self.now_ms);
        let id = self.all[at].record.workflow_id.clone();
        let rpc = self.an_rpc(at);
        self.reserve(at, &id, &rpc, RpcKind::AgentRun).await;
        let of = workflow(&id, &self.all[at].record.parent_session_id, now_ms);
        let new = AdmitWorkflowAgentRun {
            phase_name: Some("p\0".into()),
            role: Some("é".repeat(200)),
            workspace_mode: Workspace::Branch,
            enable_write_tools: self.rng.gen_bool(0.3),
            system_prompt: Some("s\0".into()),
            single_shot: self.rng.gen_bool(0.3),
            schema_json: self.rng.gen_bool(0.3).then(|| "{}".into()),
            ..workflow_agent(&format!("agent-{n:05}"), &of, &rpc, now_ms)
        };
        let room = self.room(true);
        let main = self
            .store
            .admit_workflow_agent_run(new.clone())
            .await
            .unwrap();
        self.seen.insert(name(&main));
        assert_eq!(self.all[at].admit_agent(new, room), main);
    }

    async fn reserve(&mut self, at: usize, id: &str, rpc: &str, kind: RpcKind) {
        let (hash, now_ms) = (self.args_hash(), self.now_ms);
        let main = self
            .store
            .check_or_reserve_workflow_rpc(id, rpc, kind, hash, now_ms);
        let main = main.await.unwrap();
        self.seen.insert(name(&main));
        assert_eq!(self.all[at].reserve(rpc, kind, hash, now_ms), main);
    }

    async fn agent_step(&mut self, at: usize, step: usize) {
        let now_ms = self.now_ms;
        let id = self.all[at].record.workflow_id.clone();
        let Some(agent) = self.an_agent(at) else {
            return;
        };
        let agent_id = agent.agent_id.as_str();
        // Sometimes about a turn that is over.
        let turn = agent.active_turn_seq - i32::from(self.rng.gen_bool(0.1));
        match step {
            0 => {
                let rpc = self.an_rpc(at);
                self.reserve(at, &id, &rpc, RpcKind::AgentTurn).await;
                let new = AdmitWorkflowAgentTurn {
                    workflow_id: id,
                    agent_id: agent_id.into(),
                    rpc_id: rpc,
                    owner_user_id: String::new(),
                    provider_account_id: String::new(),
                    runtime_machine_id: "host-a".into(),
                    turn_token: format!("token-{}", self.number()),
                    schema_json: None,
                    now_ms,
                };
                let full = self.room(false).full.is_some();
                let main = self
                    .store
                    .admit_workflow_agent_turn(new.clone())
                    .await
                    .unwrap();
                self.seen.insert(name(&main));
                assert_eq!(self.all[at].admit_turn(new, full), main);
            }
            1 => {
                let branch = self.rng.gen_bool(0.5).then_some("branch");
                let main = self
                    .store
                    .mark_workflow_agent_running(agent_id, turn, branch, branch, now_ms);
                let main = main.await.unwrap().is_some();
                let own = self.all[at].agent_runs(agent_id, turn, branch, branch, now_ms);
                assert_eq!(own, main);
            }
            2 => {
                let epoch = self.rng.gen_bool(0.7).then_some("epoch");
                let who = (agent_id, agent.session_id.as_str());
                let main = self.store.record_workflow_agent_dispatch(
                    who,
                    turn,
                    "command",
                    epoch,
                    Some(7),
                    now_ms,
                );
                let main = main.await.unwrap();
                let own = self.all[at].dispatch(agent_id, turn, "command", epoch, 7, now_ms);
                assert_eq!(own, main);
                self.seen.insert(format!("dispatched {main}"));
            }
            3 => {
                let (child, seq) = (&agent.session_id, self.rng.gen_range(6..10));
                let main = self
                    .store
                    .stamp_workflow_agent_prompt_echo(child, seq, now_ms);
                let main = main.await.unwrap();
                assert_eq!(self.all[at].echo(child, seq, now_ms), main);
            }
            4 => self.finish_step(at, &agent, turn).await,
            5 => {
                let end = TurnEnd {
                    agent_id: agent_id.into(),
                    expected_turn_seq: turn,
                    turn_completed: self.rng.gen_bool(0.7),
                    fallback_text: self.rng.gen_bool(0.5).then(|| "text".into()),
                    error_message: self.rng.gen_bool(0.5).then(|| "é\0".repeat(3_000)),
                    now_ms,
                };
                let main = self.store.settle_workflow_agent_turn_end(end.clone());
                let main = main.await.unwrap();
                if let Some(main) = &main {
                    self.seen.insert(format!("turn {:?}", main.receipt_state));
                }
                assert_eq!(self.all[at].turn_end(&end), main);
            }
            _ => self.agent_end_step(at, step, &id, agent_id).await,
        }
    }

    async fn finish_step(&mut self, at: usize, agent: &Agent, turn: i32) {
        let finish = Finish {
            agent_id: agent.agent_id.clone(),
            turn_seq: turn,
            turn_token: agent.active_turn_token.clone().unwrap_or_default(),
            worker_epoch: self.rng.gen_bool(0.9).then(|| "epoch".into()),
            finish_json: ["{}", "no json"][self.rng.gen_range(0..2)].into(),
            head_commit: self.rng.gen_bool(0.7).then(|| "0a".repeat(20)),
            now_ms: self.now_ms,
        };
        let main = self.store.record_workflow_agent_finish(finish.clone());
        let main = main.await.unwrap();
        self.seen.insert(name(&main));
        assert_eq!(self.all[at].finish(finish.clone()), main);
        if matches!(main, Finished::Recorded(_)) && self.rng.gen_bool(0.5) {
            let main = self.store.record_workflow_agent_finish(finish.clone());
            let main = main.await.unwrap();
            self.seen.insert(name(&main));
            assert_eq!(self.all[at].finish(finish), main);
        }
    }

    async fn agent_end_step(&mut self, at: usize, step: usize, id: &str, agent: &str) {
        let now_ms = self.now_ms;
        let rpc = self.an_rpc(at);
        match step {
            6 => {
                let main = self
                    .store
                    .cancel_workflow_rpc(id, &rpc, now_ms)
                    .await
                    .unwrap();
                assert_eq!(self.all[at].cancel_rpc(&rpc, now_ms), main);
            }
            7 => {
                let hash = self.args_hash();
                let main = self
                    .store
                    .request_workflow_agent_close(id, agent, &rpc, hash, now_ms);
                let main = main.await.unwrap();
                self.seen.insert(name(&main));
                assert_eq!(self.all[at].close(agent, &rpc, hash, now_ms), main);
            }
            8 => {
                let main = self
                    .store
                    .settle_workflow_rpc_failure(id, &rpc, "code", "text", now_ms);
                let main = main.await.unwrap();
                assert_eq!(self.all[at].fail_rpc(&rpc, "code", "text", now_ms), main);
            }
            _ => {
                let gone = Gone {
                    runtime: self.rng.gen_bool(0.7),
                    target: self.rng.gen_bool(0.7),
                    session: self.rng.gen_bool(0.7),
                };
                let error = self.rng.gen_bool(0.1).then_some("bad\0");
                let main = self.store.update_workflow_agent_cleanup_flags(
                    agent,
                    gone.runtime,
                    gone.target,
                    gone.session,
                    error,
                    now_ms,
                );
                let main = main.await.unwrap().map(|main| main.workflow_confirmed);
                assert_eq!(self.all[at].agent_clean(agent, gone, error, now_ms), main);
                self.seen.insert(format!("all clean {main:?}"));
            }
        }
    }

    /// One of those that still change, mostly.
    fn pick(&mut self) -> Option<usize> {
        let held: Vec<_> = (0..self.all.len())
            .filter(|at| self.all[*at].record.is_held())
            .collect();
        match held.choose(&mut self.rng) {
            Some(at) if self.rng.gen_bool(0.95) => Some(*at),
            _ => (!self.all.is_empty()).then(|| self.rng.gen_range(0..self.all.len())),
        }
    }
}

/// Every answer but the plain ones.
const EXPECTED: [&str; 31] = [
    "\"machine_active_child_limit\"",
    "\"workflow_active_turn_limit\"",
    "Admitted",
    "AgentNotRunning",
    "AgentNotWaiting",
    "AgentSingleShot",
    "AlreadyFinished",
    "AsyncEnqueued",
    "BudgetExceeded",
    "Cancelled",
    "Closed",
    "Conflict",
    "InvalidTurnOrToken",
    "Pending",
    "ReceiptCancelled",
    "ReceiptSettled",
    "Recorded",
    "Replay",
    "Reserved",
    "Session",
    "Suppressed",
    "WorkflowNotRunning",
    "all clean Some(true)",
    "dispatched true",
    "lost true",
    "orphaned true",
    "released true",
    "taken true",
    "turn Cancelled",
    "turn Completed",
    "turn Failed",
];

/// What random steps rarely reach: a caller that waits until the end, a Machine
/// without room, and a result that is given twice.
async fn rare_steps(both: &mut Both) {
    for (answer, last) in [("taken true", 3), ("released true", 4), ("lost true", 0)] {
        for _ in 0..200 {
            if both.seen.contains(answer) {
                break;
            }
            both.start().await;
            let Some(at) = both.all.len().checked_sub(1) else {
                continue;
            };
            for step in [0, 2] {
                both.workflow_step(at, step).await;
                both.compare(at, answer).await;
            }
            if answer == "lost true" {
                both.wide_step(last).await;
            } else {
                both.workflow_step(at, last).await;
            }
            both.compare(at, answer).await;
            // Make room for the next one.
            both.workflow_step(at, 6).await;
            both.compare(at, answer).await;
        }
    }
    let first = both.all.len();
    for n in 0..400 {
        if both.seen.contains("\"machine_active_child_limit\"")
            && both.seen.contains("AlreadyFinished")
        {
            break;
        }
        both.start().await;
        let new = both.all.len() - first;
        if new == 0 {
            continue;
        }
        let at = first + n % new;
        both.workflow_step(at, 0).await;
        both.compare(at, "runs").await;
        both.new_agent(at).await;
        both.compare(at, "new agent").await;
        for step in [2, 4] {
            both.agent_step(at, step).await;
            both.compare(at, "finishes").await;
        }
    }
}

/// Every step of a workflow, in any order, also with a clock that stands still.
#[tokio::test]
async fn the_rules_do_what_the_statements_do() {
    let dir = tempfile::tempdir().unwrap();
    let mut both = Both::new(dir.path()).await;
    rare_steps(&mut both).await;
    for n in 0..6_000 {
        both.now_ms += both.rng.gen_range(0..3) * i64::from(both.rng.gen_bool(0.5));
        // Now and then the Machine fills up, a script talks very much, or a caller
        // waits for the end.
        let phase = n % 1_000;
        let mut kind = both.rng.gen_range(0..1_000);
        if (200..300).contains(&phase) && both.rng.gen_bool(0.8) {
            kind = 300;
        }
        both.talks = (600..680).contains(&phase);
        let first = |both: &Both, fits: fn(&Run) -> bool| both.all.iter().position(fits);
        let talks = first(&both, |run| runs(run.record.state)).filter(|_| both.talks);
        let waited = first(&both, |run| run.held_notice.is_some());
        let waits = waited.is_some();
        let at = both.pick().filter(|_| waits || kind >= 60);
        // The others wait until their process is gone.
        let waited = waited
            .filter(|_| (60..200).contains(&kind))
            .map(|at| (at, 4 - n % 2));
        if let Some((at, step)) = talks.map(|at| (at, 1)).or(waited) {
            both.workflow_step(at, step).await;
            both.compare(at, &format!("{n}: {step}")).await;
            continue;
        }
        let Some(at) = at else {
            both.start().await;
            continue;
        };
        let step = match kind {
            0..70 => {
                let step = if waits { 0 } else { both.rng.gen_range(0..5) };
                both.wide_step(step).await;
                // The others are compared with `compare_all`.
                let open: Vec<_> = (0..both.all.len())
                    .filter(|at| {
                        let run = &both.all[*at];
                        run.record.is_held() || both.written[*at].run != *run
                    })
                    .collect();
                for at in open {
                    both.compare(at, &format!("{n}: wide {step}")).await;
                }
                continue;
            }
            70..220 => {
                // The ends of a workflow are rare, so that its agents get far.
                let step = [0, 0, 0, 0, 1, 1, 1, 1, 1, 2, 3, 4, 5, 6, 7][both.rng.gen_range(0..15)];
                both.workflow_step(at, step).await;
                format!("{n}: workflow {step}")
            }
            220..350 => {
                both.new_agent(at).await;
                format!("{n}: new agent")
            }
            _ => {
                let step = both.rng.gen_range(0..11);
                both.agent_step(at, step).await;
                format!("{n}: agent {step}")
            }
        };
        both.compare(at, &step).await;
        if phase == 999 {
            both.compare_all().await;
        }
    }
    both.compare_all().await;
    let seen: Vec<_> = both.seen.iter().map(String::as_str).collect();
    let never: Vec<_> = (EXPECTED.iter())
        .filter(|answer| !seen.contains(answer))
        .collect();
    assert!(never.is_empty(), "never happened: {never:?}, only {seen:?}");
}
