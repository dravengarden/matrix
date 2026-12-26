//! Storms against the Machine of these tests: how much of them it hears, and what a
//! person can still do.
use super::{
    evidence::{listen, shown},
    notices::tell,
    *,
};
use crate::{
    actor_ledger::{Hold, HoldReason, PromptPayer, Source, holds},
    core::SessionMark,
};

const ACTOR: &str = "session:s";
/// The size of the limit on the automatic prompts of a session.
pub(super) const PROMPTS: usize = 40;

async fn next(directory: &Path, machine: &Machine) -> Actors {
    let (mut actors, told) = shown(directory, machine).await;
    maintain(&actors);
    listen(&mut actors, told);
    actors
}

/// A Controller whose guard acts, with the session "s".
pub(super) async fn guarded(directory: &Path, machine: &Machine) -> Actors {
    let (mut actors, told) = shown(directory, machine).await;
    actors.add_session("s").await;
    actors.hub.hub().mark_session("s", SessionMark::Moved);
    maintain(&actors);
    listen(&mut actors, told);
    let enforced = (actors.host.ledger()).write(WriteClass::Control, |home| home.enforce_guard());
    enforced.unwrap();
    actors
}

/// The session has sent so many automatic prompts before.
pub(super) async fn sent_before(actors: &Actors, prompts: usize) {
    let account = actors.hub.hub().session_account("s");
    let payer = PromptPayer::new(ACTOR.to_owned(), account);
    let ledger = actors.host.ledger();
    let paid = ledger.core::<SessionTables, _>(WriteClass::Control, move |tx| {
        (0..prompts).try_for_each(|n| tx.pay_prompt(&format!("before{n}"), &payer))
    });
    paid.await.unwrap();
}

fn automatic(id: &str) -> Command {
    let mut command = submit(id);
    if let Command::Decide {
        rule: Rule::Submit { origin, by, .. },
        ..
    } = &mut command
    {
        (*origin, *by) = (Some(Origin::Automation), Origin::Automation);
    }
    command
}

pub(super) fn held(actors: &Actors) -> Vec<Hold> {
    actors.host.ledger().read(holds).unwrap()
}

pub(super) async fn until(actors: &Actors, what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..4_500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never: {what}\n{}", actors.hub.explain().await);
}

/// The person's client: it repeats a call that the guard slowed.
pub(super) async fn person_submits(host: &Host, id: &str) {
    let (op, input) = (
        format!("session/s/client/{id}"),
        serde_json::to_value(submit(id)).unwrap(),
    );
    for _ in 0..200 {
        let turn = Turn {
            component: Some("session"),
            source: Source::Person,
            input: input.clone(),
            ..request(host.ledger().epoch(), ACTOR, &op, 0)
        };
        if host.turn_reply(&turn, None).await.is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the person is not heard");
}

/// A program asks for prompt after prompt, and the process starts again after each one.
/// The Machine hears those of the limit and no more, until a person comes.
#[tokio::test]
async fn a_storm_of_prompts_ends_at_its_limit_whatever_restarts() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut actors = guarded(directory.path(), &machine).await;
    let left = 6;
    sent_before(&actors, PROMPTS - left).await;
    let mut tried = 0;
    while held(&actors).is_empty() {
        let id = format!("a{tried}");
        give(&actors.host, "s", &id, &automatic(&id)).await;
        let heard = || machine.delivered().iter().any(|it| it.id == id);
        until(&actors, "the prompt arrives", heard).await;
        machine.finish("s");
        actors.stage("s", None).await;
        tried += 1;
        assert!(tried <= left, "no hold after {tried}");
        // After a crash no automatic prompt goes on, so that would hide the limit.
        actors.end(End::Release).await;
        actors = next(directory.path(), &machine).await;
    }
    assert_eq!(tried, left);
    for n in 0..3 {
        let id = format!("late{n}");
        give(&actors.host, "s", &id, &automatic(&id)).await;
        actors.end(End::Crash).await;
        actors = next(directory.path(), &machine).await;
    }
    // Some rounds of maintenance.
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(machine.delivered().len(), left);
    person_submits(&actors.host, "mine").await;
    let heard = || machine.delivered().iter().any(|it| it.id == "mine");
    until(&actors, "the person's prompt arrives", heard).await;
    machine.finish("s");
    actors.stage("s", None).await;
    assert_eq!(machine.settled().await.len(), left + 1);
    let reasons: Vec<_> = held(&actors).iter().map(|hold| hold.reason).collect();
    assert_eq!(reasons, [HoldReason::Prompts]);
    actors.end(End::Release).await;
}

/// Its worker never comes, so no prompt ever arrives. Each start is paid all the same:
/// otherwise such a session could ask for workers without an end.
#[tokio::test]
async fn a_worker_that_never_comes_is_not_started_without_end() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut actors = guarded(directory.path(), &machine).await;
    let left = 3;
    sent_before(&actors, PROMPTS - left).await;
    machine.lose_launches(true);
    give(&actors.host, "s", "a", &automatic("a")).await;
    let mut lost = 0;
    let mut tries = 0;
    while held(&actors).is_empty() || state(&actors.host, "s").sent.is_some() {
        // As maintenance does it, whenever it sees a way. A refusal pauses the lane.
        tries += 1;
        assert!(tries < 200, "{lost} starts: {}", actors.hub.explain().await);
        give(&actors.host, "s", &format!("again{tries}"), &drain()).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        if machine.asked_to_start().len() > lost {
            lost = machine.asked_to_start().len();
            assert!(lost <= left, "{lost} starts");
            actors.hub.disconnect();
            actors.stage("s", None).await;
            actors.hub.reconnect(&machine).await;
        }
    }
    let asked = machine.asked_to_start().len();
    eprintln!("RECORDED {asked} starts of at most {left}");
    for n in 0..10 {
        give(&actors.host, "s", &format!("late{n}"), &drain()).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert_eq!(machine.asked_to_start().len(), asked, "a start for nothing");
    assert!(machine.delivered().is_empty());
    actors.end(End::Release).await;
}

/// From the dispatcher on nobody knows what a Machine was asked for, also over a
/// connection that came and went meanwhile. So only what does not get there is free.
#[tokio::test]
async fn a_prompt_is_free_only_if_it_does_not_get_to_the_dispatcher() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let hub = HubController::start(directory.path(), &machine).await;
    let host = home(directory.path()).await;
    hub.add_session("held").await;
    begin(&host, "held").await;
    let request = decided(&host, "held", "a").await;
    let mut other = request.clone();
    other.actor = "session:other".into();
    hold_account(hub.state(), "held").await;
    for (request, free) in [(other, true), (request, false)] {
        let reply = ask(&handler(&hub, &host), request).await;
        assert_eq!(reply.outcome, EffectOutcome::NotApplied);
        assert_eq!(reply.result[UNSTARTED], Value::Bool(free));
    }
    assert!(machine.asked_to_start().is_empty());
    hub.end(End::Release).await;
}

/// Every lane of the session is at zero. A person's prompt leaves all the same, and its
/// end frees the place.
#[tokio::test]
async fn a_person_passes_a_session_whose_every_lane_is_at_zero() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = guarded(directory.path(), &machine).await;
    let empty = (actors.host.ledger()).write(WriteClass::Control, |home| {
        for source in [
            Source::Actor("notices:s".into()),
            Source::Actor("call:c".into()),
            Source::Wakes,
            Source::Effects,
            Source::Core,
            Source::Host,
            Source::Agent,
            Source::Person,
        ] {
            home.use_up(ACTOR, source)?;
        }
        Ok(())
    });
    empty.unwrap();
    assert_eq!(held(&actors).len(), 8);
    for id in ["one", "two"] {
        person_submits(&actors.host, id).await;
        let heard = || machine.delivered().iter().any(|it| it.id == id);
        until(&actors, "the prompt arrives", heard).await;
        machine.finish("s");
        let at = std::time::Instant::now();
        let over = || state(&actors.host, "s").sent.is_none();
        until(&actors, "its place is free", over).await;
        eprintln!(
            "RECORDED the end came after {:.1} s",
            at.elapsed().as_secs_f32()
        );
    }
    // Only what other actors say still waits for the owner.
    let waits = held(&actors).into_iter().filter(|it| it.until_ms.is_none());
    assert_eq!(waits.count(), 2);
    actors.end(End::Release).await;
}

/// The points used by every lane and limit, without what came back since.
fn used(actors: &Actors) -> Vec<(String, i64)> {
    let read = |db: &crate::actor_ledger::Connection| {
        let mut query = db.prepare(
            "SELECT actor||' '||source,(used+3599999)/3600000 FROM guard_balances
             ORDER BY 1",
        )?;
        let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    };
    actors.host.ledger().read(read).unwrap()
}

/// 100 notices come while the Machine is away. Waiting costs nothing, so an hour is as
/// good as these seconds, and no lane is held or slowed. Each notice is a prompt of its
/// own, so once the Machine is back at most 40 leave by themselves and the owner is told.
#[tokio::test]
async fn a_machine_that_is_away_holds_no_lane_and_then_forty_notices_leave() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut actors = guarded(directory.path(), &machine).await;
    let left = 4;
    sent_before(&actors, PROMPTS - left).await;
    actors.hub.disconnect();
    for n in 0..100 {
        let notice = format!("call-notice:{n}");
        give(&actors.host, "s", &notice, &tell(&notice)).await;
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    let before = used(&actors);
    tokio::time::sleep(Duration::from_secs(12)).await;
    let after = used(&actors);
    eprintln!("RECORDED away: {before:?}, 12 s later {after:?}");
    assert_eq!(after, before, "waiting is not free");
    assert!(held(&actors).is_empty());
    actors.hub.reconnect(&machine).await;
    let mut n = 0;
    while held(&actors).is_empty() || state(&actors.host, "s").sent.is_some() {
        n += 1;
        give(&actors.host, "s", &format!("again{n}"), &drain()).await;
        machine.finish_all();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(n < 300, "no hold: {}", actors.hub.explain().await);
    }
    tokio::time::sleep(Duration::from_secs(5)).await;
    // One may have got to the dispatcher before it knew that the Machine is away.
    let arrived = machine.delivered().len();
    assert!((left - 1..=left).contains(&arrived), "{arrived}");
    assert_eq!(state(&actors.host, "s").queue.len(), 100 - arrived);
    let reasons: Vec<_> = held(&actors).iter().map(|hold| hold.reason).collect();
    assert_eq!(reasons, [HoldReason::Prompts]);
    actors.end(End::Release).await;
}

/// What the actor of the session did so far: calls of the host, reports of effects, and
/// what its turns added.
fn turns(actors: &Actors) -> [i64; 3] {
    let read = |db: &crate::actor_ledger::Connection| {
        let count = |query: &str| db.query_row(query, [], |row| row.get(0));
        let of = "FROM seen_ops JOIN log USING(receipt) WHERE actor='session:s' AND op_id";
        Ok([
            count(&format!("SELECT count(*) {of} NOT LIKE 'matrix.%'"))?,
            count(&format!("SELECT count(*) {of} LIKE 'matrix.effect.%'"))?,
            count(
                "SELECT (SELECT count(*) FROM messages JOIN log USING(receipt) WHERE actor='session:s')
                    +(SELECT count(*) FROM wakes JOIN log USING(receipt) WHERE actor='session:s')
                    +(SELECT count(*) FROM effects JOIN log USING(receipt) WHERE actor='session:s')",
            )?,
        ])
    };
    actors.host.ledger().read(read).unwrap()
}

/// The load that `tools/guard-load.py` derives from prompts and turns takes these numbers
/// for one prompt and for one restart.
#[tokio::test]
async fn a_prompt_and_a_restart_cost_no_more_than_the_derived_load_says() {
    const ROUNDS: i64 = 5;
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut actors = guarded(directory.path(), &machine).await;
    // The first one also starts the worker.
    for kind in ["first", "person", "automatic", "notice"] {
        let before = turns(&actors);
        for n in 0..ROUNDS {
            let id = if kind == "notice" {
                format!("call-notice:{n}")
            } else {
                format!("{kind}{n}")
            };
            let command = match kind {
                "automatic" => automatic(&id),
                "notice" => tell(&id),
                _ => submit(&id),
            };
            give(&actors.host, "s", &id, &command).await;
            let heard = || machine.delivered().iter().any(|it| it.id == id);
            until(&actors, "the prompt arrives", heard).await;
            machine.finish("s");
            actors.stage("s", None).await;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        let after = turns(&actors);
        let cost: Vec<_> = (0..3).map(|n| after[n] - before[n]).collect();
        eprintln!("RECORDED {ROUNDS} of {kind}: calls, reports, added {cost:?}");
        assert!(cost[0] + cost[2] <= ROUNDS * 10, "{kind}: {cost:?}");
        assert!(cost[1] <= ROUNDS, "{kind}: {cost:?}");
    }
    let before = turns(&actors);
    actors.end(End::Release).await;
    actors = next(directory.path(), &machine).await;
    tokio::time::sleep(Duration::from_secs(8)).await;
    let after = turns(&actors);
    let cost: Vec<_> = (0..3).map(|n| after[n] - before[n]).collect();
    eprintln!("RECORDED a restart: calls, reports, added {cost:?}");
    assert!(cost.iter().sum::<i64>() <= 15, "{cost:?}");
    actors.end(End::Release).await;
}
