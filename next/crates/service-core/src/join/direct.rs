//! A paid turn may be claimed only on the connection and worker of its
//! original interactive command. The ledger keeps the debit, never a permit.
use super::*;
use clock::Instant;
use rusqlite::Transaction;
use std::time::Duration;

pub(super) const PROVIDER: &str = "matrix-pi-anthropic";
const HOUR: u64 = 3_600_000;
const LIMIT: u64 = 12;

#[derive(PartialEq)]
pub(super) struct Permit {
    command: String,
    effect: String,
    worker: String,
    epoch: u64,
    session: String,
    issued: Instant,
}

impl Permit {
    fn consume(self, item: &str, attempt: &a::Attempt, worker: Option<&str>) -> Result<()> {
        ensure!(
            attempt.number == 1
                && self.command == item
                && self.effect == attempt.attempt_id
                && self.epoch == attempt.epoch
                && self.session == attempt.session
                && Some(self.worker.as_str()) == worker
                && self.issued.elapsed() < Duration::from_secs(5),
            "fresh person send required"
        );
        Ok(())
    }
}

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_direct_turns(
        scope TEXT NOT NULL, attempt TEXT PRIMARY KEY, at INTEGER NOT NULL
    ) STRICT;
    CREATE INDEX IF NOT EXISTS direct_hour ON service_direct_turns(scope,at);",
    )?;
    Ok(())
}

fn debit(tx: &Transaction<'_>, scope: &str, effect: &str, now: u64) -> Result<()> {
    ensure!(now > HOUR, "clock unavailable");
    let count: u64 = tx.query_row(
        "SELECT count(*) FROM service_direct_turns WHERE scope=? AND at>?",
        (scope, now - HOUR),
        |r| r.get(0),
    )?;
    ensure!(count < LIMIT, "hourly turn limit");
    tx.execute(
        "INSERT INTO service_direct_turns VALUES(?,?,?)",
        (scope, effect, now),
    )?;
    Ok(())
}

fn personal(caller: &Principal, owner: &Principal, automatic: bool) -> bool {
    caller.signed_in() && caller == owner && !automatic
}

impl Joined {
    pub(super) fn direct_send(
        &self,
        tx: &Transaction<'_>,
        session: &str,
        i: &Intake,
        link: Option<&(String, String)>,
    ) -> Result<()> {
        if i.registration.provider != PROVIDER {
            return Ok(());
        }
        let a::Input::Message(message) = &i.input else {
            bail!("person required")
        };
        let input: Value = serde_json::from_str(&message.payload)?;
        if input["tag"] != "submit" {
            ensure!(
                link.is_none() && input["first"].is_null(),
                "send separately"
            );
            return Ok(());
        }
        let (item, effect) = link.context("cannot queue a paid turn")?;
        ensure!(
            item == &i.id
                && personal(
                    &i.caller,
                    &i.registration.owner,
                    i.call.is_some()
                        || i.notice.is_some()
                        || i.restart.is_some()
                        || i.choice.is_some()
                        || i.edit.is_some()
                ),
            "direct send required"
        );
        let view = machine::view(tx, session)?.context("worker required")?;
        ensure!(
            view.turn.is_none()
                && !view.worker_fault
                && !view.worker_limit
                && view.ready.is_some()
                && !view.exited
                && !view.crashed
                && !view.unreachable
                && !view.held
                && !view.uncertain_effect,
            "worker not ready"
        );
        let worker = view.binding.worker.context("worker required")?;
        debit(tx, &self.scope, effect, (self.now)())?;
        self.runtime
            .try_lock()
            .ok()
            .context("connection busy")?
            .direct = Some(Permit {
            session: session.into(),
            command: item.clone(),
            effect: effect.clone(),
            worker,
            epoch: view.binding.epoch,
            issued: Instant::now(),
        });
        Ok(())
    }

    pub(super) fn take_direct(
        &self,
        item: &str,
        attempt: &a::Attempt,
        worker: Option<&str>,
    ) -> Result<()> {
        self.runtime
            .try_lock()
            .ok()
            .context("connection busy")?
            .direct
            .take()
            .context("person must retry")?
            .consume(item, attempt, worker)
    }
}

#[test]
fn direct_requires_original_worker_and_command() {
    let issue = || Permit {
        command: "send".into(),
        effect: "write".into(),
        worker: "one".into(),
        epoch: 2,
        session: "s".into(),
        issued: Instant::now(),
    };
    let mut a = a::Attempt {
        session: "s".into(),
        epoch: 2,
        attempt_id: "write".into(),
        number: 1,
    };
    assert!(issue().consume("send", &a, Some("one")).is_ok());
    assert!(issue().consume("send", &a, Some("two")).is_err());
    assert!(issue().consume("timer", &a, Some("one")).is_err());
    let mut old = issue();
    old.issued -= Duration::from_secs(6);
    assert!(old.consume("send", &a, Some("one")).is_err());
    a.number = 2;
    assert!(issue().consume("send", &a, Some("one")).is_err());
    a.number = 1;
    let root = tempfile::tempdir().unwrap();
    let db = Journal::create(&root.path().join("ledger"), &root.path().join("stamp")).unwrap();
    let service = Joined::new(db.clone(), Arc::new(Catalog::default()), "scope".into());
    let claim = || service.take_direct("send", &a, Some("one"));
    service.runtime.lock().unwrap().direct = Some(issue());
    assert!(claim().is_ok());
    assert!(claim().is_err());
    service.runtime.lock().unwrap().direct = Some(issue());
    service.disconnected();
    assert!(claim().is_err());
    service.runtime.lock().unwrap().direct = Some(issue());
    let fresh = Joined::new(db, Arc::new(Catalog::default()), "scope".into());
    assert!(fresh.take_direct("send", &a, Some("one")).is_err());
    a.epoch = 3;
    assert!(issue().consume("send", &a, Some("one")).is_err());
}
#[test]
fn direct_budget_survives_restart() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("test");
    {
        let mut db = rusqlite::Connection::open(&path)?;
        let tx = db.transaction()?;
        install(&tx)?;
        for n in 0..12 {
            debit(&tx, "account", &n.to_string(), 2 * HOUR)?;
        }
        tx.commit()?;
    }
    let mut db = rusqlite::Connection::open(&path)?;
    let tx = db.transaction()?;
    assert!(debit(&tx, "account", "later", 3 * HOUR - 1).is_err());
    assert!(debit(&tx, "account", "later", 2 * HOUR - 1).is_err());
    debit(&tx, "account", "later", 3 * HOUR)?;
    Ok(())
}

#[test]
fn direct_only_from_signed_in_owner() {
    let person = Principal::Person("one".into());
    assert!(personal(&person, &person, false));
    for other in [
        Principal::Agent("one".into()),
        Principal::Person(" ".into()),
    ] {
        assert!(!personal(&other, &other, false));
    }
    assert!(!personal(&Principal::Person("two".into()), &person, false));
    assert!(!personal(&person, &person, true));
}
