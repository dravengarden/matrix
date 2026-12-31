//! Host policy and signals for one authenticated account placement.
use account_authority::{Extra, Login, Place, Policy, Signal};
use machine_link::{Error, Ledger, View};
use machine_wire::{Frame, MachineFrame, RuntimeEvent, WorkerSnapshot, WorkerState};
use provider_signals::{Decision, claude};
use std::collections::BTreeSet;

/// Both keys must come from private configuration, including explicit false.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrivatePlacement {
    pub places: BTreeSet<Place>,
    pub own_login_allowed: bool,
}

/// Apply trusted placement before the plugin narrows the host policy.
pub fn account_policy(
    mut host: Policy,
    plugin: &Extra,
    private: Option<PrivatePlacement>,
) -> Result<Policy, &'static str> {
    let private = private.ok_or("missing private account placement")?;
    host.places = private.places;
    host.own_login_allowed = private.own_login_allowed;
    let policy = host.with(plugin);
    if policy.places.is_empty()
        || policy.places.iter().any(|p| {
            [&p.machine, &p.exit, &p.network]
                .iter()
                .any(|s| s.trim().is_empty())
        })
    {
        return Err("missing account placement");
    }
    policy.check()?;
    Ok(policy)
}

#[must_use]
pub struct AccountRefusal {
    pub signal: Signal,
    pub stop_workers: bool,
}

/// Called by the link's refusal hook before the event is advanced.
/// A diagnostic can carry an account refusal even without a turn ending.
/// Binding and placement come from the authenticated channel and native ledger.
pub fn account_refusal(
    ledger: &impl Ledger,
    account: &str,
    placed_machine: &str,
    machine: &str,
    frame: &MachineFrame,
) -> Result<Option<AccountRefusal>, Error> {
    classify(
        ledger,
        account,
        placed_machine,
        machine,
        frame,
        Hooks {
            lookup: &|s, _| ledger.view(s),
            pause: &|_, _, _| Ok(()),
            crash: &|_, _, _, report| Ok(Some(report)),
            vault: false,
        },
    )
}

type Lookup<'a> = dyn Fn(&str, &str) -> Result<Option<View>, Error> + 'a;
type Pause<'a> = dyn Fn(&str, &str, u64) -> Result<(), Error> + 'a;

type Crash<'a> =
    dyn Fn(&View, &str, Option<&str>, AccountRefusal) -> Result<Option<AccountRefusal>, Error> + 'a;
pub(super) struct Hooks<'a> {
    pub lookup: &'a Lookup<'a>,
    pub pause: &'a Pause<'a>,
    pub crash: &'a Crash<'a>,
    /// The service keeps the newest credential of this account. One that is
    /// refused stops its own session and never the account.
    pub vault: bool,
}

pub(super) fn classify(
    ledger: &impl Ledger,
    account: &str,
    placed_machine: &str,
    machine: &str,
    frame: &MachineFrame,
    hooks: Hooks<'_>,
) -> Result<Option<AccountRefusal>, Error> {
    if machine != placed_machine {
        return Err(Error::Untrusted);
    }
    let MachineFrame::Runtime { frame } = frame else {
        return Ok(None);
    };
    let source = Source {
        ledger,
        hooks,
        account,
        machine,
    };
    match frame {
        Frame::WorkerEvent {
            session_id,
            worker_epoch,
            runtime_seq,
            agent_no,
            event:
                event @ (RuntimeEvent::TurnEnded { .. }
                | RuntimeEvent::Error { .. }
                | RuntimeEvent::Status {
                    state: WorkerState::Crashed,
                    ..
                }),
            ..
        } => {
            let Some(view) = source.view(session_id, worker_epoch)? else {
                return Ok(None);
            };
            let b = &view.binding;
            let bound = b.worker.as_ref() == Some(worker_epoch);
            if b.launch.agent_no != *agent_no
                || *runtime_seq == 0
                || (bound && *runtime_seq <= view.cursor())
                || worker_epoch.is_empty()
                || view.previous_worker.as_ref() == Some(worker_epoch)
            {
                return Ok(None);
            }
            if !bound && !source.starting(&view)? {
                return Ok(None);
            }
            let decision = source.decide(&b.launch.provider, event);
            if decision == Some(Decision::HoldSession) {
                (source.hooks.pause)(session_id, worker_epoch, *runtime_seq)?;
            }
            match (event, source.report(&view, decision, bound)) {
                (RuntimeEvent::Status { detail, .. }, Some(report)) => {
                    (source.hooks.crash)(&view, worker_epoch, detail.as_deref(), report)
                }
                (_, report) => Ok(report),
            }
        }
        Frame::CommandAck {
            session_id,
            command_id,
            accepted: false,
            reason,
            ..
        } if command_id == &format!("ensure:{session_id}") => {
            let Some(view) = source.view(session_id, "")? else {
                return Ok(None);
            };
            if !source.starting(&view)? {
                return Ok(None);
            }
            // No epoch on an Ensure ack. Never attribute it to a newer sign-in
            // or use it to settle delivery of the start.
            let provider = &view.binding.launch.provider;
            if source.hooks.vault
                && provider_signals::credential_failure(provider, reason.as_deref())
            {
                return Ok(None);
            }
            Ok(source.report(
                &view,
                provider_signals::failure(provider, reason.as_deref()),
                false,
            ))
        }
        Frame::Snapshot { worker } => source.snapshot(worker),
        Frame::Welcome { workers, .. } => {
            // Keep scanning for session holds even after an account refusal.
            // A stop obligation outranks a person hold, then a known login,
            // then a timed hold. A stale login cannot mask the newer one.
            let mut strongest = None;
            for worker in workers {
                if let Some(report) = source.snapshot(worker)? {
                    let generation = report
                        .signal
                        .login
                        .as_ref()
                        .map_or(u64::MAX, |login| login.generation);
                    let priority = (
                        report.stop_workers,
                        !matches!(
                            report.signal.name.as_str(),
                            "serverOverloaded" | "usageLimitExceeded"
                        ),
                        generation,
                    );
                    if strongest
                        .as_ref()
                        .is_none_or(|(_, prior)| priority > *prior)
                    {
                        strongest = Some((report, priority));
                    }
                }
            }
            Ok(strongest.map(|(report, _)| report))
        }
        _ => Ok(None),
    }
}

struct Source<'a, L> {
    ledger: &'a L,
    hooks: Hooks<'a>,
    account: &'a str,
    machine: &'a str,
}

impl<L: Ledger> Source<'_, L> {
    fn view(&self, id: &str, worker: &str) -> Result<Option<View>, Error> {
        Ok((self.hooks.lookup)(id, worker)?
            .filter(|v| v.binding.account == self.account && v.binding.launch.session_id == id))
    }

    fn decide(&self, provider: &str, event: &RuntimeEvent) -> Option<Decision> {
        if self.hooks.vault && provider_signals::credential_refused(provider, event) {
            return Some(Decision::HoldSession);
        }
        provider_signals::event(provider, event)
    }

    fn starting(&self, v: &View) -> Result<bool, Error> {
        let b = &v.binding;
        // A person's settlement closes delivery, not the failure channel.
        // End can install a synthetic worker and advance a local cursor.
        let unbound = b.worker.is_none()
            || (v.exited && b.worker.as_deref() == Some(&format!("unbound-start-{}", b.epoch)));
        Ok(unbound
            && self
                .ledger
                .start_for(b)?
                .is_some_and(|r| r.worker.is_none()))
    }

    fn snapshot(&self, w: &WorkerSnapshot) -> Result<Option<AccountRefusal>, Error> {
        if w.state != WorkerState::Crashed {
            return Ok(None);
        }
        let Some(v) = self.view(&w.session_id, &w.worker_epoch)? else {
            return Ok(None);
        };
        let launch = &v.binding.launch;
        if w.worker_epoch.is_empty()
            || v.previous_worker.as_ref() == Some(&w.worker_epoch)
            || !v.matches_launch(w)
        {
            return Ok(None);
        }
        if v.binding.worker.as_ref() != Some(&w.worker_epoch)
            && w.worker_epoch != format!("broker-{}", w.session_id)
            && !self.starting(&v)?
        {
            return Ok(None);
        }
        let Some(decision) = self.decide(
            &launch.provider,
            &RuntimeEvent::Status {
                state: w.state.clone(),
                detail: w.exit_detail.clone(),
            },
        ) else {
            return Ok(None);
        };
        if decision == Decision::HoldSession {
            (self.hooks.pause)(&w.session_id, &w.worker_epoch, w.last_runtime_seq)?;
        }
        let Some(report) = self.report(&v, Some(decision), true) else {
            return Ok(None);
        };
        (self.hooks.crash)(&v, &w.worker_epoch, w.exit_detail.as_deref(), report)
    }

    fn report(
        &self,
        v: &View,
        decision: Option<Decision>,
        identified: bool,
    ) -> Option<AccountRefusal> {
        let Decision::Account { name, stop_workers } = decision? else {
            return None;
        };
        let login = v
            .binding
            .launch
            .provider_auth_generation
            .filter(|g| identified && name == claude::LOGIN && *g != 0)
            .map(|generation| Login {
                machine: self.machine.into(),
                generation,
            });
        Some(AccountRefusal {
            signal: Signal {
                name: name.into(),
                login,
                group: None,
                for_ms: None,
            },
            stop_workers,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use machine_fake::Store;
    use machine_link::{Action, Request, Session};
    use machine_wire::StartSession;
    use serde_json::{Value, json};

    // Synthetic framing around claude_hold.rs and claude_safety_tests/cases.rs
    // samples from 68e580ad7ad79c634f211474a3e522253b27a265.
    const LOGIN: &str =
        "acp connection: Provider authentication required - Claude Code credentials expired";
    const VERIFY: &str = "Internal error: Claude cannot reply right now.: {\n  \"errorKind\": \"verification_required\"\n}";
    fn bind(db: &mut Store, id: &str, worker: Option<&str>, generation: Option<u64>) -> View {
        let mut v = View::new(Session {
            account: "fixture".into(),
            epoch: 2,
            worker: worker.map(Into::into),
            launch: StartSession {
                session_id: id.into(),
                provider: "claude-code".into(),
                provider_version: "1".into(),
                provider_generation_digest: "digest".into(),
                provider_auth_generation: generation,
                generation: "build".into(),
                cwd: "/".into(),
                ..Default::default()
            },
        })
        .unwrap();
        v.previous_worker = Some("prior".into());
        db.bind(&v, None, None).unwrap();
        v
    }
    fn report(db: &Store, frame: Value) -> Option<Signal> {
        let raw = json!({"type":"runtime","frame":frame}).to_string();
        let f = machine_wire::decode_from(machine_wire::FromPeer::Machine, &raw).unwrap();
        assert!(matches!(
            account_refusal(db, "fixture", "node", "other", &f),
            Err(Error::Untrusted)
        ));
        assert!(
            account_refusal(db, "other", "node", "node", &f)
                .unwrap()
                .is_none()
        );
        account_refusal(db, "fixture", "node", "node", &f)
            .unwrap()
            .map(|r| {
                assert!(!r.stop_workers);
                assert!(r.signal.for_ms.is_none() && r.signal.group.is_none());
                r.signal
            })
    }
    fn crash(v: &View, epoch: &str, detail: &str) -> Value {
        json!({"session_id":v.binding.launch.session_id,"worker_epoch":epoch,"generation":"build","launch":v.binding.launch,
            "state":"crashed","exit_detail":detail,"last_runtime_seq":1,"delivery_controls":{"version":1,"next_checkpoint":false},
            "pending_permissions":[],"pending_prompt_count":0,"supports_current_turn":true,"drain_requested":false})
    }
    fn status(epoch: &str, detail: &str) -> Value {
        json!({"type":"worker_event","session_id":"n-a","worker_epoch":epoch,"runtime_seq":1,
        "event":{"event":"status","state":"crashed","detail":detail}})
    }
    #[test]
    fn claude_start() {
        let mut db = Store::default();
        let v = bind(&mut db, "n-a", None, Some(4));
        let mut ack = json!({"type":"command_ack","session_id":"n-a","command_id":"ensure:n-a","accepted":false,"reason":LOGIN});
        assert!(report(&db, ack.clone()).is_none());
        let mut r = Request {
            action: Action::Start,
            attempt: actor_contract::Attempt {
                attempt_id: "start".into(),
                session: "n-a".into(),
                epoch: 2,
                number: 1,
            },
        };
        r.attempt = db.approve(r.clone());
        drop(db.claim(&r, &v).unwrap());
        let s = report(&db, ack.clone()).unwrap();
        assert_eq!(s.name, "login_rejected");
        assert!(s.login.is_none());
        ack["reason"] = Value::Null;
        assert_eq!(report(&db, ack.clone()).unwrap().name, "unknown_refusal");
        ack["command_id"] = json!("ensure:n-b");
        assert!(report(&db, ack).is_none());
        assert!(report(&db, status("prior", VERIFY)).is_none());
        assert_eq!(
            report(&db, status("new", VERIFY)).unwrap().name,
            "verification_required"
        );
        for epoch in ["broker-n-a", "new"] {
            assert_eq!(
                report(
                    &db,
                    json!({"type":"snapshot","worker":crash(&v,epoch,VERIFY)})
                )
                .unwrap()
                .name,
                "verification_required"
            );
        }
    }
    #[test]
    fn claude_crash() {
        let mut db = Store::default();
        bind(&mut db, "n-a", Some("current"), Some(4));
        assert!(report(&db, status("other", LOGIN)).is_none());
        let s = report(&db, status("current", LOGIN)).unwrap();
        assert_eq!(
            s.login,
            Some(Login {
                machine: "node".into(),
                generation: 4
            })
        );
        let mut f = status("current", LOGIN);
        f["event"] = json!({"event":"error","message":"Please run /login"});
        assert_eq!(report(&db, f.clone()).unwrap().name, "unknown_refusal");
        f["event"] = json!({"event":"turn_ended","turn_id":"t","stop_reason":"Refusal"});
        assert!(report(&db, f).is_none());
    }
    #[test]
    fn claude_inventory() {
        let mut db = Store::default();
        let a = bind(&mut db, "n-a", Some("current"), Some(4));
        let b = bind(&mut db, "n-b", Some("second"), Some(5));
        let c = bind(&mut db, "n-c", Some("third"), None);
        let welcome = |workers: Vec<Value>| {
            report(
                &db,
                json!({"type":"welcome","protocol":13,"controller_epoch":1,"workers":workers}),
            )
        };
        let login = crash(&a, "current", LOGIN);
        for other in [
            crash(&b, "second", VERIFY),
            crash(&c, "third", LOGIN),
            crash(&b, "broker-n-b", "unknown"),
        ] {
            for list in [
                vec![login.clone(), other.clone()],
                vec![other.clone(), login.clone()],
            ] {
                assert!(welcome(list).unwrap().login.is_none());
            }
        }
        assert_eq!(
            welcome(vec![crash(&b, "second", LOGIN), login.clone()])
                .unwrap()
                .login
                .unwrap()
                .generation,
            5
        );
        for (key, bad) in [
            ("state", "exited"),
            ("worker_epoch", "other"),
            ("generation", "other"),
        ] {
            let mut wrong = login.clone();
            wrong[key] = json!(bad);
            assert!(welcome(vec![wrong]).is_none());
        }
        let mut wrong = login;
        wrong["launch"]["provider"] = json!("other");
        assert!(welcome(vec![wrong]).is_none());
    }

    #[test]
    fn settled_start_still_reports_account_refusals() {
        for (provider, detail, name) in [
            ("claude-code", VERIFY, "verification_required"),
            (
                "codex",
                r#"Internal error: {"codexErrorInfo":"usageLimitExceeded"}"#,
                "usageLimitExceeded",
            ),
            (
                "antigravity",
                r#"antigravity_backend_refusal:verification_required: {"cowboy":{"antigravity_backend":{"class":"verification_required"}}}"#,
                "verification_required",
            ),
        ] {
            let mut db = Store::default();
            let old = bind(&mut db, "n-a", None, Some(4));
            let mut v = old.clone();
            v.binding.launch.provider = provider.into();
            db.bind(&v, Some(&old), None).unwrap();
            let mut r = Request {
                action: Action::Start,
                attempt: actor_contract::Attempt {
                    attempt_id: "start".into(),
                    session: "n-a".into(),
                    epoch: 2,
                    number: 1,
                },
            };
            r.attempt = db.approve(r.clone());
            drop(db.claim(&r, &v).unwrap());
            db.confirm_review(
                &r.attempt,
                (
                    "fixture".into(),
                    account_authority::Report {
                        session: "n-a".into(),
                        id: "start".into(),
                        number: r.attempt.number,
                        what: account_authority::Reported::Ended,
                    },
                ),
            )
            .unwrap();
            let mut closed = v.clone();
            closed.exited = true;
            closed.binding.worker = Some(closed.end_epoch());
            closed.position = 1;
            db.bind(&closed, Some(&v), None).unwrap();
            for frame in [
                json!({"type":"command_ack","session_id":"n-a","command_id":"ensure:n-a","accepted":false,"reason":detail}),
                status("new", detail),
                json!({"type":"snapshot","worker":crash(&v,"new",detail)}),
            ] {
                assert_eq!(
                    report(&db, frame).map(|s| s.name).as_deref(),
                    Some(name),
                    "{provider}"
                );
            }
        }
    }
}
