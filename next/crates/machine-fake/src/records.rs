//! In-memory owners used in the scripted tests. One row per attempt,
//! one append per worker position. No serialization of prior rows on commit.
use super::*;
use actor_contract::{
    Attempt, Outcome, Page, Unknown, UnknownTag, WorkerEvent, WorkerEventTag, Written, WrittenTag,
};
use machine_link::{Action, PendingReport, Receipt, Session, View};

pub(super) struct Row {
    pub request: Request,
    claimed: bool,
    worker: Option<String>,
    stop_turn: Option<String>,
    outcome: Outcome,
    proof: Option<String>,
    reviewed: bool,
}
impl Row {
    fn receipt(&self) -> Receipt {
        Receipt {
            request: self.request.clone(),
            worker: self.worker.clone(),
            outcome: self.outcome.clone(),
            reviewed: self.reviewed,
        }
    }
}
#[derive(Default)]
pub(super) struct Records {
    pub attempts: BTreeMap<String, Row>,
    views: BTreeMap<String, View>,
    // One high-water mark per current binding, retained across link replacement.
    observed: BTreeMap<String, u64>,
    events: BTreeMap<(String, String), Vec<(String, bool)>>,
    reports: std::collections::VecDeque<PendingReport>,
    inbox: Vec<(String, Outcome)>,
}
impl Records {
    pub fn approve(&mut self, request: Request) {
        self.attempts.insert(
            request.attempt.attempt_id.clone(),
            Row {
                request,
                claimed: false,
                worker: None,
                stop_turn: None,
                outcome: Outcome::Unknown(Unknown {
                    tag: UnknownTag::Unknown,
                }),
                proof: None,
                reviewed: false,
            },
        );
    }
    fn record(&mut self, a: &Attempt, outcome: &Outcome, proof: Option<&str>) -> Result<(), Error> {
        let r = self
            .attempts
            .get_mut(&a.attempt_id)
            .filter(|r| r.claimed && &r.request.attempt == a)
            .ok_or(Error::Stale)?;
        if r.outcome == *outcome {
            return Ok(());
        }
        if r.reviewed || !matches!(r.outcome, Outcome::Unknown(_)) {
            return Err(Error::Conflict);
        }
        r.outcome = outcome.clone();
        r.proof = proof.map(Into::into);
        self.inbox.push((a.attempt_id.clone(), outcome.clone()));
        Ok(())
    }
}
impl Store {
    /// The test rendezvous twice while a reader holds the link.
    pub fn hold_one_page(&self) -> Arc<std::sync::Barrier> {
        let barrier = Arc::new(std::sync::Barrier::new(2));
        self.0.lock().unwrap().page_barrier = Some(barrier.clone());
        barrier
    }
    /// Let a test hold an event commit while a heartbeat arrives.
    pub fn hold_one_commit(&self) -> Arc<std::sync::Barrier> {
        let barrier = Arc::new(std::sync::Barrier::new(2));
        self.0.lock().unwrap().commit_barrier = Some(barrier.clone());
        barrier
    }
    pub fn proof(&self, id: &str) -> Option<String> {
        self.0
            .lock()
            .unwrap()
            .records
            .attempts
            .get(id)?
            .proof
            .clone()
    }
    pub fn carry_once(&self, trace: machine_wire::TraceCarrier) {
        self.0.lock().unwrap().carrier = Some(trace);
    }
    /// From now on all questions are over. Returns how often that was asked.
    pub fn questions_over(&self) -> usize {
        self.0.lock().unwrap().over.replace(0).unwrap_or_default()
    }
    pub fn inbox(&self) -> Vec<(String, Outcome)> {
        self.0.lock().unwrap().records.inbox.clone()
    }
    fn transaction<T>(
        &self,
        change: impl FnOnce(&mut Durable) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut d = self.0.lock().unwrap();
        let fail = d.fail.take();
        if fail == Some(Edge::Before) {
            return Err(Error::Storage);
        }
        let result = change(&mut d)?;
        drop(d);
        if fail == Some(Edge::After) {
            return Err(Error::Storage);
        }
        Ok(result)
    }
}

impl Ledger for Store {
    fn independent_subscription(&self, account: &machine_wire::ProviderAccountId) -> bool {
        self.0
            .lock()
            .unwrap()
            .route
            .as_ref()
            .is_some_and(|(provider, id)| provider == "claude-code" && id == account)
    }
    fn one_sign_in(&self, provider: &str, account: &machine_wire::ProviderAccountId) -> bool {
        let state = self.0.lock().unwrap();
        let expected = if state.vendor == Some(machine_link::Vendor::Google) {
            "antigravity"
        } else {
            "codex"
        };
        provider == expected
            && state
                .one_sign_in
                .as_ref()
                .is_some_and(|(shared, _)| shared == account)
    }
    fn calls_allowed(&self, _: &machine_link::Session) -> bool {
        !self.0.lock().unwrap().paused
    }
    fn execution(&self) -> Option<std::sync::Arc<dyn machine_link::Execution>> {
        None
    }
    fn session_execution(
        &self,
        _: &Session,
    ) -> Result<Option<std::sync::Arc<dyn machine_link::Execution>>, Error> {
        Ok(None)
    }
    fn place(&self, _: &str, launch: &mut machine_wire::StartSession) -> Result<(), Error> {
        if launch.execution_binding.is_some() {
            return Err(Error::Untrusted);
        }
        Ok(())
    }
    fn plugin_vendor(&self, _session: &str) -> Result<Option<machine_link::Vendor>, Error> {
        Ok(self.0.lock().unwrap().vendor)
    }
    type Guard = Guard;
    type Accounts = account::ArcDisk;
    type Time = account::Time;
    fn authority(&self) -> Arc<Authority<Self::Accounts, Self::Time>> {
        self.1.clone()
    }
    fn accounts(&self, _: &str) -> Result<Vec<String>, Error> {
        Ok(vec![account::ACCOUNT.into()])
    }
    fn admission(&self, _: &Request) -> Result<Admission, Error> {
        let (provider, provider_account_id) = self
            .0
            .lock()
            .unwrap()
            .route
            .clone()
            .unwrap_or_else(|| ("fixture".into(), Default::default()));
        Ok(Admission {
            account: account::ACCOUNT.into(),
            provider,
            provider_account_id,
            place: account::place(),
            login: 1,
            first: 1,
            credential: self
                .0
                .lock()
                .unwrap()
                .one_sign_in
                .as_ref()
                .map_or(1, |(_, credential)| *credential),
            by: account_authority::By::Person,
            groups: None,
            write_ms: account::WRITE_MS,
        })
    }
    fn refusals(
        &self,
        _: &str,
        frame: &machine_wire::MachineFrame,
    ) -> Result<Vec<(String, Signal)>, Error> {
        let refused = matches!(frame,machine_wire::MachineFrame::Runtime{frame:machine_wire::Frame::WorkerEvent{event:machine_wire::RuntimeEvent::Update{update,..},..}} if update["signal"]=="hold");
        Ok(refused
            .then(|| {
                (
                    account::ACCOUNT.into(),
                    Signal {
                        name: "hold".into(),
                        group: None,
                        login: None,
                        for_ms: None,
                    },
                )
            })
            .into_iter()
            .collect())
    }
    fn pending_report(&self) -> Result<Option<PendingReport>, Error> {
        Ok(self.0.lock().unwrap().records.reports.front().cloned())
    }
    fn reported(&mut self, report: &PendingReport) -> Result<(), Error> {
        self.transaction(|d| {
            if d.records.reports.front() != Some(report) {
                return Err(Error::Stale);
            }
            d.records.reports.pop_front();
            Ok(())
        })
    }
    fn observe(&mut self, view: &View, position: u64) -> Result<(), Error> {
        let id = &view.binding.launch.session_id;
        self.transaction(|d| {
            if d.records.views.get(id) != Some(view) {
                return Err(Error::Stale);
            }
            let last = d.records.observed.entry(id.clone()).or_default();
            *last = (*last).max(position);
            Ok(())
        })
    }
    fn bind(
        &mut self,
        next: &View,
        prior: Option<&View>,
        report: Option<PendingReport>,
    ) -> Result<(), Error> {
        self.transaction(|d| {
            let id = &next.binding.launch.session_id;
            if d.records.views.get(id) != prior {
                return Err(Error::Stale);
            }
            if let Some(old) = prior
                && old.binding.epoch != next.binding.epoch
            {
                if d.records
                    .observed
                    .get(id)
                    .is_some_and(|last| *last > old.position)
                {
                    return Err(Error::Stale);
                }
                d.records.observed.remove(id);
            }
            d.records.reports.extend(report);
            d.records.views.insert(id.clone(), next.clone());
            Ok(())
        })
    }
    fn rejoined(&self, _: &machine_wire::WorkerSnapshot) -> Result<(), Error> {
        Ok(())
    }
    fn prompt_trace(&self, _: &Session, _: &str) -> Option<machine_wire::TraceCarrier> {
        self.0.lock().unwrap().carrier.take()
    }
    fn questions_ended(&self, _: &View, _: &[String]) -> Result<bool, Error> {
        // The scripted store has no accepted question index.
        let over = &mut self.0.lock().unwrap().over;
        Ok(over.as_mut().map(|asked| *asked += 1).is_some())
    }
    fn view(&self, session: &str) -> Result<Option<View>, Error> {
        Ok(self.0.lock().unwrap().records.views.get(session).cloned())
    }
    fn receipt(&self, id: &str) -> Result<Option<Receipt>, Error> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .records
            .attempts
            .get(id)
            .filter(|r| r.claimed)
            .map(Row::receipt))
    }
    fn unsent(&self, req: &Request) -> Result<Option<(View, machine_link::Hold)>, Error> {
        let mut d = self.0.lock().unwrap();
        if d.ended {
            return Ok(None);
        }
        d.held.get_or_insert_default();
        let rows = &d.records;
        let open = rows
            .attempts
            .get(&req.attempt.attempt_id)
            .is_some_and(|r| r.claimed && !r.reviewed && matches!(r.outcome, Outcome::Unknown(_)));
        let view = rows.views.get(&req.attempt.session).cloned();
        Ok(view.filter(|_| open).map(|v| {
            *d.held.get_or_insert_default() += 1;
            (v, Box::new(Held(self.clone())) as machine_link::Hold)
        }))
    }
    fn start_for(&self, binding: &Session) -> Result<Option<Receipt>, Error> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .records
            .attempts
            .values()
            .filter(|r| {
                r.claimed
                    && r.request.action == Action::Start
                    && r.request.attempt.session == binding.launch.session_id
                    && r.request.attempt.epoch == binding.epoch
            })
            .max_by_key(|r| r.request.attempt.number)
            .map(Row::receipt))
    }
    fn claim(&mut self, req: &Request, view: &View) -> Result<Guard, Error> {
        let mut fresh = false;
        let result = self.transaction(|d| {
            let a = &req.attempt;
            let rows = &mut d.records;
            if d.leased || rows.views.get(&a.session) != Some(view) {
                return Err(Error::Stale);
            }
            let row = rows.attempts.get(&a.attempt_id).ok_or(Error::Untrusted)?;
            if row.claimed {
                return Err(Error::Conflict);
            }
            if row.request != *req {
                return Err(Error::Untrusted);
            }
            for r in rows.attempts.values().filter(|r| r.claimed) {
                let prior = &r.request;
                if let (
                    Action::Permission {
                        answer, request, ..
                    },
                    Action::Permission {
                        answer: old,
                        request: other,
                        ..
                    },
                ) = (&req.action, &prior.action)
                    && (answer == old || (a.session == prior.attempt.session && request == other))
                {
                    return Err(Error::Conflict);
                }
                let same_stop = req.action == Action::Cancel
                    && prior.action == Action::Cancel
                    && prior.attempt.epoch == a.epoch
                    && r.worker == view.binding.worker
                    && r.stop_turn == view.turn;
                if a.session == prior.attempt.session
                    && !r.reviewed
                    && matches!(r.outcome, Outcome::Unknown(_))
                    && (same_stop
                        || matches!(
                            (&req.action, &prior.action),
                            (Action::Prompt(_), Action::Prompt(_))
                                | (Action::Start, Action::Start)
                                | (
                                    Action::Hibernate | Action::StopSession,
                                    Action::Hibernate | Action::StopSession
                                )
                        ))
                {
                    return Err(Error::Busy);
                }
            }
            let row = rows.attempts.get_mut(&a.attempt_id).unwrap();
            row.claimed = true;
            row.worker = view.binding.worker.clone();
            if req.action == Action::Cancel {
                row.stop_turn = view.turn.clone();
            }
            d.leased = true;
            fresh = true;
            Ok(Guard(self.clone()))
        });
        // The simulated store knows which side of the commit was cut. A real
        // adapter without that evidence must keep returning Storage.
        match result {
            Err(Error::Storage) if fresh => Err(Error::ClaimedUnsent),
            Err(Error::Storage) => Err(Error::Unclaimed),
            other => other,
        }
    }
    fn settle(
        &mut self,
        a: &Attempt,
        outcome: &Outcome,
        proof: &str,
        report: Option<PendingReport>,
    ) -> Result<(), Error> {
        self.transaction(|d| {
            d.records.record(a, outcome, Some(proof))?;
            d.records.reports.extend(report);
            Ok(())
        })
    }
    fn confirm_review(&mut self, a: &Attempt, report: PendingReport) -> Result<(), Error> {
        self.transaction(|d| {
            let r = d
                .records
                .attempts
                .get_mut(&a.attempt_id)
                .filter(|r| {
                    r.claimed && &r.request.attempt == a && matches!(r.outcome, Outcome::Unknown(_))
                })
                .ok_or(Error::Stale)?;
            r.reviewed = true;
            d.records.reports.push_back(report);
            Ok(())
        })
    }
    fn keep(&mut self, raw: &str) -> Result<(), Error> {
        self.0.lock().unwrap().lost.push(raw.into());
        Ok(())
    }
    fn duplicate(&self, s: &Source<'_>) -> Result<bool, Error> {
        let d = self.0.lock().unwrap();
        let i = usize::try_from(s.position - 1).map_err(|_| Error::Cursor)?;
        let (old, _) = d
            .records
            .events
            .get(&(s.session.into(), s.epoch.into()))
            .and_then(|e| e.get(i))
            .ok_or(Error::Cursor)?;
        Ok(old == s.raw
            || matches!((serde_json::from_str::<Value>(old),serde_json::from_str::<Value>(s.raw)),(Ok(a),Ok(b)) if a==b))
    }
    fn commit_with(
        &mut self,
        s: Source<'_>,
        prior: &View,
        next: &View,
        written: Option<&Attempt>,
        report: Option<PendingReport>,
    ) -> Result<(), Error> {
        self.transaction(|d| {
            if let Some(barrier) = d.commit_barrier.take() {
                barrier.wait();
                barrier.wait();
            }
            let key = (s.session.to_string(), s.epoch.to_string());
            if d.records.views.get(s.session) != Some(prior)
                || d.records.events.get(&key).map_or(0, Vec::len) as u64 + 1 != s.position
            {
                return Err(Error::Stale);
            }
            if let Some(a) = written {
                d.records.record(
                    a,
                    &Outcome::Written(Written {
                        tag: WrittenTag::Written,
                    }),
                    None,
                )?;
            }
            let usable = s.event.filter(|e| !matches!(e, RuntimeEvent::Malformed));
            d.records
                .events
                .entry(key)
                .or_default()
                .push((s.raw.into(), usable.is_none()));
            d.records.reports.extend(report);
            d.records.views.insert(s.session.into(), next.clone());
            if let Some(event) = usable {
                if matches!(
                    event,
                    RuntimeEvent::TurnStarted { .. }
                        | RuntimeEvent::TurnEnded { .. }
                        | RuntimeEvent::PermissionRequest { .. }
                        | RuntimeEvent::Status {
                            state: WorkerState::Exited,
                            ..
                        }
                ) {
                    let rows = d.transcript.entry(s.session.into()).or_default();
                    let number = rows.len() as u64 + 1;
                    rows.push((
                        s.position,
                        Accepted {
                            number,
                            event: event.clone(),
                        },
                    ));
                }
            } else {
                d.lost.push(s.raw.into());
            }
            Ok(())
        })
    }
    fn page(&self, session: &str, cursor: &str) -> Result<Page, Error> {
        let barrier = self.0.lock().unwrap().page_barrier.take();
        if let Some(barrier) = barrier {
            barrier.wait();
            barrier.wait();
        }
        let d = self.0.lock().unwrap();
        let view = d.records.views.get(session).ok_or(Error::Stale)?;
        let epoch = view.binding.worker.clone().unwrap_or_default();
        let all = d
            .records
            .events
            .get(&(session.into(), epoch))
            .map_or(&[][..], Vec::as_slice);
        let start = if cursor.is_empty() {
            0
        } else {
            cursor.parse::<usize>().map_err(|_| Error::Cursor)?
        };
        let rows = all.get(start..).ok_or(Error::Cursor)?;
        let mut budget = 1_048_576 - 128;
        let mut events = Vec::new();
        let mut next = start;
        for (raw, private) in rows {
            if *private {
                next += 1;
                continue;
            }
            if events.len() == 64 {
                break;
            }
            // The follow cursor is opaque. Source positions belong to the
            // private transcript input and cannot serve as session numbers.
            let mut value: serde_json::Value =
                serde_json::from_str(raw).map_err(|_| Error::Storage)?;
            value["frame"]
                .as_object_mut()
                .ok_or(Error::Storage)?
                .remove("runtime_seq")
                .ok_or(Error::Storage)?;
            let event = WorkerEvent {
                tag: WorkerEventTag::WorkerEvent,
                payload: value.to_string(),
            };
            let bytes = serde_json::to_vec(&event)
                .map_err(|_| Error::Storage)?
                .len()
                + 1;
            if bytes > budget {
                break;
            }
            budget -= bytes;
            events.push(event);
            next += 1;
        }
        if next == start && !rows.is_empty() {
            return Err(Error::Limit);
        }
        Ok(Page {
            cursor: next.to_string(),
            events,
        })
    }
}
