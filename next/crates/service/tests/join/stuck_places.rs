// 1 January 2027: one of two places belonged to a start the Machine had lost,
// with an End it had answered "no live worker", the other to a review that was
// done. The next review waited until the idle time of the first had passed.
use super::*;

const LOST: &str = "n-lost";

fn two(v: &mut Value) {
    let limits = &mut v["account"]["policy"]["limits"];
    limits["sessions_at_once"] = json!(2);
    limits["starts_per_hour"] = json!(30);
    v["idle_hibernate_ms"] = json!(3_600_000);
    v["hibernate"] = json!(true);
}

/// The service ends without a word. The Machine then lists only these workers.
async fn again(r: &mut Rig, binary: &Path, alive: &[&str]) -> Result<()> {
    r.host.child.kill().await?;
    r.host = Process::start_with(&r.cfg, binary).await?;
    let alive = alive
        .iter()
        .map(|s| r.worker(s))
        .collect::<Result<Vec<_>>>()?;
    r.ws = workers::inventory_of(&r.host, &r.line.0, &r.line.1, alive).await?;
    Ok(())
}

/// A lost start with its answered End, and a session that is done and idle.
async fn stuck(root: &Path, binary: &Path) -> Result<Rig> {
    let cfg = config(root)?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    v["account"]["policy"]["write_ms"] = json!(15_000);
    v["account"]["policy"]["lease_ms"] = json!(10_000);
    two(&mut v);
    fs::write(&cfg, v.to_string())?;
    let mut r = Rig::launch(root, cfg, binary).await?;
    r.lost = Some(LOST);
    r.person(create(LOST)).await?;
    r.until("the start did not leave", |r| r.launched() == [LOST])
        .await?;
    again(&mut r, binary, &[]).await?;
    let id = r.hist(LOST).await?["summary"]["start"]["attempt_id"].clone();
    r.person(json!({"tag":"end_worker","session":LOST,"operation":"end","attempt_id":id}))
        .await?;
    for n in 0.. {
        let page = r.hist(LOST).await?;
        if page["summary"]["issue"]["input_id"]
            .as_str()
            .is_some_and(|i| i.starts_with("worker:force:"))
        {
            break;
        }
        ensure!(n < 200, "the End was not answered: {page}");
        r.pump(25).await?;
    }
    r.person(create("n-done")).await?;
    r.until("the second place stayed empty", |r| {
        r.texts("n-done") == ["keep"]
    })
    .await?;
    r.finish("n-done", "EndTurn").await?;
    r.idle("n-done").await?;
    Ok(r)
}

/// The new session runs within seconds, and nothing else was told anything.
async fn starts(r: &mut Rig) -> Result<()> {
    let since = clock::Instant::now();
    r.until("the new session did not start", |r| {
        r.texts("n-new") == ["keep"] || since.elapsed() > Duration::from_secs(8)
    })
    .await?;
    let page = r.hist("n-new").await?;
    ensure!(
        r.slept == ["n-done"] && r.texts("n-new") == ["keep"] && r.prompts.len() == 2,
        "slept {:?}, told {:?}, {}",
        r.slept,
        r.prompts,
        page["summary"]
    );
    let lost = r.hist(LOST).await?;
    ensure!(lost["summary"]["queued"] == 1, "{lost}");
    Ok(())
}

#[test]
#[ignore = "staged service"]
fn done_session_yields_beside_a_lost_start_with_an_answered_end() -> Result<()> {
    tasks::simulated(async {
        let root = tempfile::tempdir()?;
        let mut r = stuck(root.path(), Path::new(BIN)).await?;
        r.person(create("n-new")).await?;
        starts(&mut r).await?;
        r.host.stop().await
    })
}

#[test]
#[ignore = "staged service"]
fn done_session_yields_after_a_restart_too() -> Result<()> {
    tasks::simulated(async {
        let root = tempfile::tempdir()?;
        let mut r = stuck(root.path(), Path::new(BIN)).await?;
        // Accepted while nobody can end the idle worker.
        r.ws.close(None).await?;
        r.person(create("n-new")).await?;
        again(&mut r, Path::new(BIN), &["n-done"]).await?;
        starts(&mut r).await?;
        r.host.stop().await
    })
}

/// As in the old system: with the result stored, the worker of a call ends at
/// once, also when nobody needs its place. The result stays and a later
/// message resumes the same conversation.
#[test]
#[ignore = "staged service"]
fn a_finished_call_gives_its_place_back_at_once() -> Result<()> {
    tasks::simulated(async {
        let root = tempfile::tempdir()?;
        let mut r = ready(root.path(), |v| {
            v["account"]["policy"]["limits"]["sessions_at_once"] = json!(4);
            v["idle_hibernate_ms"] = json!(3_600_000);
        })
        .await?;
        let a = r.ask("n-a", "one", "calls.start", job("look")).await?;
        let child = a["value"]["child"].as_str().context("child")?.to_owned();
        let get = json!({"call":a["value"]["call"]});
        r.until("the child did not start", |r| r.texts(&child) == ["look"])
            .await?;
        r.pump(1000).await?;
        ensure!(r.slept.is_empty(), "a working child slept");
        r.finish(&child, "EndTurn").await?;
        let since = clock::Instant::now();
        r.until("the child kept its place", |r| {
            !r.slept.is_empty() || since.elapsed() > Duration::from_secs(8)
        })
        .await?;
        ensure!(r.slept == [child.clone()], "{:?}", r.slept);
        let state = r.ask("n-a", "read", "calls.get", get).await?;
        ensure!(state["value"]["state"] == "finished", "{state}");
        r.say(&child, "more").await?;
        r.until("the child did not resume", |r| {
            r.texts(&child) == ["look", "more"]
        })
        .await?;
        // A person goes on with it, so the usual idle time counts again.
        r.finish(&child, "EndTurn").await?;
        r.idle(&child).await?;
        r.pump(1500).await?;
        ensure!(r.slept == [child], "{:?}", r.slept);
        r.host.stop().await
    })
}

/// Also the worker of a call that its caller stopped.
#[test]
#[ignore = "staged service"]
fn a_stopped_call_gives_its_place_back_at_once() -> Result<()> {
    tasks::simulated(async {
        let root = tempfile::tempdir()?;
        let mut r = ready(root.path(), |v| {
            v["account"]["policy"]["limits"]["sessions_at_once"] = json!(4);
            v["idle_hibernate_ms"] = json!(3_600_000);
        })
        .await?;
        let a = r.ask("n-a", "one", "calls.start", job("look")).await?;
        let child = a["value"]["child"].as_str().context("child")?.to_owned();
        r.until("the child did not start", |r| r.texts(&child) == ["look"])
            .await?;
        let stop = json!({"call":a["value"]["call"]});
        let stopped = r.ask("n-a", "stop", "calls.cancel", stop).await?;
        ensure!(stopped["state"] == "ok", "{stopped}");
        r.pump(500).await?;
        r.finish(&child, "Cancelled").await?;
        let since = clock::Instant::now();
        r.until("the child kept its place", |r| {
            !r.slept.is_empty() || since.elapsed() > Duration::from_secs(8)
        })
        .await?;
        ensure!(r.slept == [child], "{:?} {:?}", r.slept, r.other);
        r.host.stop().await
    })
}

/// The caller stops the turn and goes on with the same child, as in the old
/// system. The new prompt waits for no person, and the stopped one stays so.
#[test]
#[ignore = "staged service"]
fn a_call_stopped_in_its_turn_can_be_continued() -> Result<()> {
    tasks::simulated(async {
        // At once while the worker still ends, after it slept, and over a restart.
        for (wait, restart) in [(0, false), (1500, false), (1500, true)] {
            let root = tempfile::tempdir()?;
            let mut r = ready(root.path(), |v| {
                v["account"]["policy"]["limits"]["sessions_at_once"] = json!(3);
                v["idle_hibernate_ms"] = json!(3_600_000);
            })
            .await?;
            let a = r.ask("n-a", "one", "calls.start", job("look")).await?;
            let child = a["value"]["child"].as_str().context("child")?.to_owned();
            r.until("the child did not start", |r| r.texts(&child) == ["look"])
                .await?;
            r.pump(300).await?;
            let first = json!({"call":a["value"]["call"]});
            let stop = r.ask("n-a", "stop", "calls.cancel", first.clone()).await?;
            ensure!(stop["state"] == "ok", "{stop}");
            r.until("the turn did not hear of its stop", |r| !r.other.is_empty())
                .await?;
            r.holds = wait == 0;
            r.finish(&child, "Cancelled").await?;
            for n in 0.. {
                let end = r.ask("n-a", "read", "calls.get", first.clone()).await?;
                if end["value"]["state"] == "stopped" {
                    break;
                }
                ensure!(n < 100, "{end}");
            }
            r.pump(wait).await?;
            if restart {
                again(&mut r, Path::new(BIN), &["n-a"]).await?;
                r.pump(3000).await?;
            }
            let mut more = first.clone();
            more["text"] = json!("more");
            let next = r.ask_again("n-a", "more", "calls.continue", more).await?;
            ensure!(next["state"] == "ok", "{next}");
            if r.holds {
                // The Machine ends the worker only now, after the new prompt.
                r.pump(300).await?;
                r.holds = false;
                r.asleep(child.clone()).await?;
            }
            r.until("the child did not go on", |r| r.texts(&child).len() > 1)
                .await?;
            r.pump(300).await?;
            r.finish(&child, "EndTurn").await?;
            r.pump(1500).await?;
            ensure!(r.texts(&child) == ["look", "more"], "{:?}", r.prompts);
            for (call, want) in [
                (first, "stopped"),
                (json!({"call":next["value"]["call"]}), "finished"),
            ] {
                let end = r.ask("n-a", "read", "calls.get", call).await?;
                ensure!(end["value"]["state"] == want, "{end}");
            }
            r.host.stop().await?;
        }
        Ok(())
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Held {
    /// The caller stopped it fully, as services before this one did.
    Caller,
    /// A person stopped it.
    Person,
    /// Its worker ended during the stop of the caller.
    Died,
}

/// A child whose turn is over and whose queue a stop holds, with the first call.
async fn held(root: &Path, how: Held) -> Result<(Rig, String, Value)> {
    let mut r = ready(root, |v| {
        v["account"]["policy"]["limits"]["sessions_at_once"] = json!(3);
        v["idle_hibernate_ms"] = json!(3_600_000);
    })
    .await?;
    let a = r.ask("n-a", "one", "calls.start", job("look")).await?;
    let child = a["value"]["child"].as_str().context("child")?.to_owned();
    let call = json!({"call":a["value"]["call"]});
    r.until("the child did not start", |r| r.texts(&child) == ["look"])
        .await?;
    r.pump(300).await?;
    if how == Held::Died {
        let stop = r.ask("n-a", "stop", "calls.cancel", call.clone()).await?;
        ensure!(stop["state"] == "ok", "{stop}");
        r.pump(300).await?;
        r.ev(&child, json!({"event":"status","state":"exited"}))
            .await?;
    } else {
        use sha2::{Digest, Sha256};
        // The id that the service gives the stop of this call.
        let id = Sha256::digest(serde_json::to_vec(&("n-a", "stop"))?);
        let id = format!("c-{id:x}");
        r.person(json!({"tag":"stop","session":child,"operation":id,"prompt":a["value"]["call"]}))
            .await?;
        if how == Held::Caller {
            let ledger = rusqlite::Connection::open(root.join("ledger/ledger.sqlite"))?;
            ledger.busy_timeout(Duration::from_secs(5))?;
            let changed = ledger.execute(
                "UPDATE service_ops SET principal=(SELECT o.principal FROM service_ops o
                 JOIN agent_calls ON child=session AND o.id='command:'||prompt WHERE session=?1)
                 WHERE session=?1 AND id='command:'||?2",
                (&child, &id),
            )? + ledger.execute(
                "UPDATE agent_calls SET cancel_operation='stop',cancel_digest='x' WHERE child=?",
                [&child],
            )?;
            ensure!(changed == 2, "{changed}");
        }
        r.pump(300).await?;
        r.finish(&child, "Cancelled").await?;
    }
    r.pump(1500).await?;
    let end = r.ask("n-a", "read", "calls.get", call.clone()).await?;
    let want = if how == Held::Died {
        "failed"
    } else {
        "stopped"
    };
    ensure!(end["value"]["state"] == want, "{how:?} {end}");
    // The caller hears of that end first.
    r.finish("n-a", "EndTurn").await?;
    r.until("the caller was not told", |r| r.texts("n-a").len() == 2)
        .await?;
    r.finish("n-a", "EndTurn").await?;
    Ok((r, child, call))
}

/// A stop that a person has to lift keeps the next call. The caller is told
/// once and reads why and what ends it. Nothing is sent until then.
#[test]
#[ignore = "staged service"]
fn a_call_behind_a_stop_says_that_it_waits_for_a_person() -> Result<()> {
    tasks::simulated(async {
        for how in [Held::Person, Held::Died] {
            let root = tempfile::tempdir()?;
            let (mut r, child, mut more) = held(root.path(), how).await?;
            more["text"] = json!("more");
            let next = r.ask_again("n-a", "more", "calls.continue", more).await?;
            ensure!(next["state"] == "ok", "{how:?} {next}");
            r.until("the caller was not told", |r| r.texts("n-a").len() == 3)
                .await?;
            r.finish("n-a", "EndTurn").await?;
            r.pump(1500).await?;
            let told = r.texts("n-a");
            ensure!(
                told.len() == 3 && told[2].contains("a person must look"),
                "{how:?} {told:?}"
            );
            let get = json!({"call":next["value"]["call"]});
            let one = r.ask("n-a", "read", "calls.get", get.clone()).await?;
            let all = r.ask("n-a", "read", "calls.list", json!({})).await?;
            for row in [&one["value"], &all["value"]["calls"][1]] {
                ensure!(
                    row["state"] == "needs_person"
                        && row["reason"]
                            == "this session was interrupted; send the queued message to go on",
                    "{how:?} {row}"
                );
            }
            ensure!(r.texts(&child) == ["look"], "{how:?} {:?}", r.prompts);
            r.person(json!({"tag":"resume","session":child,"operation":"on"}))
                .await?;
            r.until("the child did not go on", |r| r.texts(&child).len() > 1)
                .await?;
            r.pump(300).await?;
            r.finish(&child, "EndTurn").await?;
            r.pump(1500).await?;
            let end = r.ask("n-a", "read", "calls.get", get).await?;
            ensure!(
                end["value"]["state"] == "finished" && end["value"]["reason"].is_null(),
                "{how:?} {end}"
            );
            ensure!(
                r.texts(&child) == ["look", "more"] && r.texts("n-a").len() == 3,
                "{how:?} {:?}",
                r.prompts
            );
            r.host.stop().await?;
        }
        Ok(())
    })
}

/// The Machine took the last stop.
async fn took_stop(r: &mut Rig, child: &str) -> Result<()> {
    let (_, stop) = r
        .other
        .last()
        .context("no stop")?
        .split_once(' ')
        .context("no command")?;
    let id = serde_json::from_str::<Value>(stop)?["command_id"].clone();
    send(
        &mut r.ws,
        json!({"type":"command_ack","command_id":id,"session_id":child,"accepted":true}),
    )
    .await?;
    r.pump(300).await
}

/// A person and the caller stop the same turn. Whoever was first, and also
/// after the child slept, only a person lets the session go on.
#[test]
#[ignore = "staged service"]
fn a_persons_stop_holds_beside_the_stop_of_the_caller() -> Result<()> {
    tasks::simulated(async {
        for (person_first, sleeps) in [(true, true), (false, true), (true, false), (false, false)] {
            let root = tempfile::tempdir()?;
            let mut r = ready(root.path(), |v| {
                v["account"]["policy"]["limits"]["sessions_at_once"] = json!(2);
                v["idle_hibernate_ms"] = json!(3_600_000);
            })
            .await?;
            let a = r.ask("n-a", "one", "calls.start", job("look")).await?;
            let child = a["value"]["child"].as_str().context("child")?.to_owned();
            let call = json!({"call":a["value"]["call"]});
            r.until("the child did not start", |r| r.texts(&child) == ["look"])
                .await?;
            r.pump(300).await?;
            for person in [person_first, !person_first] {
                if person {
                    let halt = json!({"tag":"stop","session":child,"operation":"halt","prompt":call["call"]});
                    r.person(halt).await?;
                } else {
                    let stop = r.ask("n-a", "stop", "calls.cancel", call.clone()).await?;
                    ensure!(stop["state"] == "ok", "{stop}");
                }
                let n = usize::from(person != person_first) + 1;
                r.until("a stop did not arrive", |r| r.other.len() == n)
                    .await?;
                took_stop(&mut r, &child).await?;
            }
            r.finish(&child, "Cancelled").await?;
            r.pump(1500).await?;
            if sleeps {
                r.person(create("n-else")).await?;
                r.until("the child kept its place", |r| {
                    r.texts("n-else") == ["keep"]
                })
                .await?;
                r.finish("n-else", "EndTurn").await?;
                r.idle("n-else").await?;
            }
            ensure!(r.slept.contains(&child) == sleeps, "{:?}", r.slept);
            let mut more = call;
            more["text"] = json!("more");
            let next = r.ask_again("n-a", "more", "calls.continue", more).await?;
            ensure!(next["state"] == "ok", "{next}");
            r.pump(4000).await?;
            ensure!(
                r.texts(&child) == ["look"],
                "person first {person_first}, slept {sleeps}: {:?}",
                r.prompts
            );
            r.person(json!({"tag":"resume","session":child,"operation":"on"}))
                .await?;
            r.until("the child did not go on", |r| r.texts(&child).len() > 1)
                .await?;
            r.host.stop().await?;
        }
        Ok(())
    })
}

/// The caller gives up a call that waits for a person: its place is free at
/// once, it ends as stopped with one notice, and its prompt is never sent.
#[test]
#[ignore = "staged service"]
fn a_call_that_waits_for_a_person_can_be_stopped() -> Result<()> {
    tasks::simulated(async {
        // The caller works all the time, or it has heard that a person must look.
        for told in [false, true] {
            let root = tempfile::tempdir()?;
            let mut r = ready(root.path(), |v| {
                v["account"]["policy"]["limits"]["sessions_at_once"] = json!(2);
                v["idle_hibernate_ms"] = json!(3_600_000);
            })
            .await?;
            let a = r.ask("n-a", "one", "calls.start", job("look")).await?;
            let child = a["value"]["child"].as_str().context("child")?.to_owned();
            let first = json!({"call":a["value"]["call"]});
            r.until("the child did not start", |r| r.texts(&child) == ["look"])
                .await?;
            r.pump(300).await?;
            r.person(
                json!({"tag":"stop","session":child,"operation":"halt","prompt":first["call"]}),
            )
            .await?;
            r.pump(300).await?;
            r.finish(&child, "Cancelled").await?;
            r.pump(1500).await?;
            let mut more = first;
            more["text"] = json!("more");
            let next = r.ask_again("n-a", "more", "calls.continue", more).await?;
            let call = json!({"call":next["value"]["call"]});
            let id = next["value"]["call"].as_str().context("call")?.to_owned();
            r.pump(1500).await?;
            let state = r.ask("n-a", "read", "calls.get", call.clone()).await?;
            ensure!(state["value"]["state"] == "needs_person", "{state}");
            if told {
                for _ in 0..2 {
                    let n = r.texts("n-a").len();
                    r.finish("n-a", "EndTurn").await?;
                    r.until("the caller was not told", |r| r.texts("n-a").len() > n)
                        .await?;
                    r.pump(300).await?;
                }
            }
            let stop = r.ask("n-a", "stop", "calls.cancel", call.clone()).await?;
            ensure!(stop["state"] == "ok", "{stop}");
            r.until("the child kept its place", |r| r.slept == [child.clone()])
                .await?;
            r.pump(1500).await?;
            // Also after a restart.
            again(&mut r, Path::new(BIN), &["n-a"]).await?;
            r.pump(2500).await?;
            let page = r.hist(&child).await?;
            ensure!(page["summary"]["call"]["state"] == "stopped", "{page}");
            for _ in 0..3 {
                r.finish("n-a", "EndTurn").await?;
                r.pump(1500).await?;
            }
            let notices = r.texts("n-a");
            let notices: Vec<_> = notices.iter().filter(|t| t.contains(&id)).collect();
            let want = if told {
                "a person must look"
            } else {
                "ended: stopped"
            };
            ensure!(
                notices.len() == 1 && notices[0].contains(want),
                "{notices:?}"
            );
            r.say(&child, "by-hand").await?;
            r.until("the child did not go on", |r| r.texts(&child).len() > 1)
                .await?;
            r.pump(300).await?;
            r.finish(&child, "EndTurn").await?;
            r.pump(1500).await?;
            ensure!(r.texts(&child) == ["look", "by-hand"], "{:?}", r.prompts);
            r.host.stop().await?;
        }
        Ok(())
    })
}

/// The person takes the waiting prompt out of the queue. The call ends as
/// stopped and its caller can go on with the child.
#[test]
#[ignore = "staged service"]
fn a_waiting_call_ends_when_a_person_withdraws_its_prompt() -> Result<()> {
    tasks::simulated(async {
        let root = tempfile::tempdir()?;
        let (mut r, child, mut more) = held(root.path(), Held::Person).await?;
        more["text"] = json!("more");
        let next = r
            .ask_again("n-a", "more", "calls.continue", more.clone())
            .await?;
        let call = json!({"call":next["value"]["call"]});
        r.until("the caller was not told", |r| r.texts("n-a").len() == 3)
            .await?;
        let gone =
            json!({"tag":"withdraw","session":child,"operation":"gone","prompt":call["call"]});
        r.person(gone).await?;
        r.pump(2500).await?;
        let end = r.ask("n-a", "read", "calls.get", call).await?;
        ensure!(end["value"]["state"] == "stopped", "{end}");
        more["text"] = json!("again");
        let next = r.ask_again("n-a", "again", "calls.continue", more).await?;
        ensure!(next["state"] == "ok", "{next}");
        r.person(json!({"tag":"resume","session":child,"operation":"on"}))
            .await?;
        r.until("the child did not go on", |r| r.texts(&child).len() > 1)
            .await?;
        ensure!(
            r.texts(&child) == ["look", "again"] && r.texts("n-a").len() == 3,
            "{:?}",
            r.prompts
        );
        r.host.stop().await
    })
}

/// Its own full stop, with a known end and nothing after it, is the caller's
/// to lift. Only the new prompt is sent.
#[test]
#[ignore = "staged service"]
fn a_call_behind_the_callers_own_old_stop_goes_on() -> Result<()> {
    tasks::simulated(async {
        let root = tempfile::tempdir()?;
        let (mut r, child, mut more) = held(root.path(), Held::Caller).await?;
        more["text"] = json!("more");
        let next = r.ask_again("n-a", "more", "calls.continue", more).await?;
        ensure!(next["state"] == "ok", "{next}");
        r.until("the child did not go on", |r| r.texts(&child).len() > 1)
            .await?;
        r.pump(300).await?;
        r.finish(&child, "EndTurn").await?;
        r.pump(1500).await?;
        let get = json!({"call":next["value"]["call"]});
        let end = r.ask("n-a", "read", "calls.get", get).await?;
        ensure!(end["value"]["state"] == "finished", "{end}");
        ensure!(r.texts(&child) == ["look", "more"], "{:?}", r.prompts);
        r.host.stop().await
    })
}

/// The caller reads that its call only waits, for whom and since when.
#[test]
#[ignore = "staged service"]
fn a_call_without_a_place_says_so() -> Result<()> {
    tasks::simulated(async {
        let root = tempfile::tempdir()?;
        let mut r = ready(root.path(), |v| {
            v["account"]["policy"]["limits"]["sessions_at_once"] = json!(1);
        })
        .await?;
        let a = r.ask("n-a", "one", "calls.start", job("look")).await?;
        let get = json!({"call":a["value"]["call"]});
        let mut last = Value::Null;
        for _ in 0..40 {
            last = r.ask("n-a", "read", "calls.get", get.clone()).await?;
            if last["value"]["reason"].is_string() {
                break;
            }
            r.pump(50).await?;
        }
        ensure!(
            last["value"]["state"] == "open"
                && last["value"]["reason"] == "Waiting for a free start place. Occupied by n-a",
            "{last}"
        );
        r.host.stop().await
    })
}

/// The call looks as if it was made that much earlier.
fn older(root: &Path, call: &str, ms: u64) -> Result<()> {
    let ledger = rusqlite::Connection::open(root.join("ledger/ledger.sqlite"))?;
    ledger.busy_timeout(Duration::from_secs(5))?;
    ledger.execute(
        "UPDATE agent_calls SET created_ms=created_ms-? WHERE call=?",
        (ms, call),
    )?;
    Ok(())
}

/// As in the old system: a start that hangs on its Machine fails after ten
/// minutes, its caller is told why everywhere, and nothing of it runs later.
#[test]
#[ignore = "staged service"]
fn a_call_that_cannot_start_fails_after_ten_minutes() -> Result<()> {
    tasks::simulated(async {
        let root = tempfile::tempdir()?;
        let mut r = ready(root.path(), |_| {}).await?;
        // The Machine never answers with the checkout.
        r.defer_checkout = true;
        let ask = json!({"provider":"codex","instruction":"look"});
        let a = r.ask("n-a", "one", "calls.start", ask).await?;
        let child = a["value"]["child_session_id"]
            .as_str()
            .with_context(|| a.to_string())?
            .to_owned();
        let call = a["value"]["call_id"].as_str().context("call")?.to_owned();
        r.pump(2500).await?;
        older(root.path(), &call, 600_000)?;
        let id = json!({"call_id":call});
        let wait = json!({"call_id":call,"timeout_ms":4000});
        let waited = r.ask("n-a", "", "calls.wait", wait).await?;
        ensure!(
            waited["value"]["state"] == "failed"
                && waited["value"]["error"]["code"] == "launch_timeout",
            "{waited}"
        );
        let result = r.ask("n-a", "", "calls.result", id).await?;
        ensure!(
            result["value"]["error"]["code"] == "launch_timeout",
            "{result}"
        );
        let native = json!({"call":call});
        let result = r.ask("n-a", "read", "calls.result", native).await?;
        ensure!(result["error"]["code"] == "launch_timeout", "{result}");
        let row = r.hist(&child).await?["summary"]["call"].clone();
        ensure!(
            row["state"] == "failed" && row["error"] == "launch_timeout",
            "{row}"
        );
        r.defer_checkout = false;
        r.pump(3000).await?;
        ensure!(
            r.texts(&child).is_empty() && !r.launched().contains(&child.as_str()),
            "a failed call ran"
        );
        r.host.stop().await
    })
}

/// As in the old system a child reads the work of its caller: its own worktree
/// begins with the commits and the uncommitted files of the caller's tree. If
/// that cannot be, the call fails with the reason.
#[test]
#[ignore = "staged service"]
fn a_managed_child_reads_the_work_of_its_caller() -> Result<()> {
    tasks::simulated(async {
        let root = tempfile::tempdir()?;
        let mut r = ready(root.path(), |v| {
            v["agent_calls"]["mode"] = json!("reviews");
            v["reviews"] = json!(true);
            v["account"]["policy"]["limits"]["sessions_at_once"] = json!(5);
            v["account"]["policy"]["limits"]["starts_per_hour"] = json!(30);
        })
        .await?;
        let mode = json!({"event":"config_options","options":[{"id":"mode","currentValue":"read-only","options":[{"value":"read-only","name":"read-only"}]}]});
        let mut done = vec![];
        for (op, action, args) in [
            (
                "one",
                "review.start",
                json!({"provider":"codex","focus":"x"}),
            ),
            (
                "two",
                "calls.start",
                json!({"provider":"codex","instruction":"look"}),
            ),
        ] {
            let a = r.ask("n-a", op, action, args).await?;
            let child = a["value"]["child_session_id"].as_str();
            let child = child.with_context(|| a.to_string())?.to_owned();
            r.until("no launch", |r| r.launched().contains(&child.as_str()))
                .await?;
            r.ev(&child, mode.clone()).await?;
            r.until("the child did not start", |r| r.texts(&child).len() == 1)
                .await?;
            ensure!(r.bases[&child] == "n-a", "{:?}", r.bases);
            r.finish(&child, "EndTurn").await?;
            let id = json!({"call_id":a["value"]["call_id"],"timeout_ms":5000});
            let end = r.ask("n-a", "", "calls.wait", id).await?;
            ensure!(end["value"]["state"] == "completed", "{end}");
            done.push(child);
        }
        // The copy is as old as its child. A second look at the caller's fixes
        // must not silently read the old files.
        let again = |purpose: &str, child: &str| json!({"provider":"codex","purpose":purpose,"child_session_id":child,"instruction":"more"});
        let no = r
            .ask("n-a", "three", "calls.start", again("review", &done[0]))
            .await?;
        ensure!(
            no["error"]["code"] == "source_unavailable"
                && no["error"]["admission"] == "not_submitted",
            "{no}"
        );
        let more = r
            .ask("n-a", "four", "calls.start", again("analysis", &done[1]))
            .await?;
        ensure!(more["state"] == "ok", "{more}");
        let starts = |r: &Rig| r.launched().iter().filter(|s| **s == done[1]).count();
        r.until("no second launch", |r| starts(r) == 2).await?;
        r.ev(&done[1], mode).await?;
        r.until("no second round", |r| r.texts(&done[1]).len() == 2)
            .await?;
        ensure!(r.texts(&done[1])[1].starts_with("more\n\nYour worktree is still the copy"));
        // The caller changed its files while the Machine copied them.
        r.no_checkout = Some("session checkout changed while it was copied");
        let a = r
            .ask(
                "n-a",
                "five",
                "review.start",
                json!({"provider":"codex","focus":"y"}),
            )
            .await?;
        let id = json!({"call_id":a["value"]["call_id"],"timeout_ms":5000});
        let end = r.ask("n-a", "", "calls.wait", id).await?;
        ensure!(
            end["value"]["state"] == "failed"
                && end["value"]["error"]["code"] == "preparation_failed",
            "{end}"
        );
        r.host.stop().await
    })
}

/// The Machine cannot copy one tree twice at the same time: the second copy
/// would be refused. So it leaves only after the first has an answer, also a bad one.
#[test]
#[ignore = "staged service"]
fn two_reviews_copy_the_tree_of_their_caller_one_after_the_other() -> Result<()> {
    tasks::simulated(async {
        let root = tempfile::tempdir()?;
        let mut r = ready(root.path(), |v| {
            v["agent_calls"]["mode"] = json!("reviews");
            v["reviews"] = json!(true);
            v["account"]["policy"]["limits"]["sessions_at_once"] = json!(5);
            v["account"]["policy"]["limits"]["starts_per_hour"] = json!(30);
        })
        .await?;
        r.defer_checkout = true;
        let mut calls = BTreeMap::new();
        for op in ["one", "two"] {
            let a = r
                .ask(
                    "n-a",
                    op,
                    "review.start",
                    json!({"provider":"codex","focus":op}),
                )
                .await?;
            let child = a["value"]["child_session_id"].as_str();
            let child = child.with_context(|| a.to_string())?.to_owned();
            calls.insert(child, a["value"]["call_id"].clone());
        }
        r.until("no copy", |r| !r.unanswered.is_empty()).await?;
        r.pump(2500).await?;
        ensure!(r.unanswered.len() == 1, "{:?}", r.unanswered);
        let (first, request) = r.unanswered.remove(0);
        let why =
            "Unable to create '/home/me/my trees/n-a/.git/index.lock': File exists, see src/a.rs";
        let no = json!({"type":"event","event":{"event":"adapter_response","request_id":request,"accepted":false,"detail":why}});
        r.ws.send(Message::Text(no.to_string().into())).await?;
        r.until("the second copy did not leave", |r| {
            !r.unanswered.is_empty()
        })
        .await?;
        let id = json!({"call_id":calls.remove(&first),"timeout_ms":5000});
        let end = r.ask("n-a", "", "calls.wait", id).await?;
        ensure!(
            end["value"]["error"]
                == json!({"code":"preparation_failed","detail":"Unable to create [path hidden] File exists, see src/a.rs"}),
            "{end}"
        );
        let (second, request) = r.unanswered.remove(0);
        ensure!(calls.contains_key(&second) && r.bases[&second] == "n-a");
        reply(&mut r.ws, request, &format!("/worktrees/{second}"), true).await?;
        r.until("no launch", |r| r.launched().contains(&second.as_str()))
            .await?;
        r.host.stop().await
    })
}

/// A place comes some day, so waiting for one never fails a call, also not
/// over a restart of the service.
#[test]
#[ignore = "staged service"]
fn a_call_waits_for_a_place_without_a_limit() -> Result<()> {
    tasks::simulated(async {
        let root = tempfile::tempdir()?;
        let mut r = ready(root.path(), |v| {
            v["account"]["policy"]["limits"]["sessions_at_once"] = json!(1);
        })
        .await?;
        let a = r.ask("n-a", "one", "calls.start", job("look")).await?;
        let child = a["value"]["child"].as_str().context("child")?.to_owned();
        let call = a["value"]["call"].as_str().context("call")?.to_owned();
        r.pump(2500).await?;
        older(root.path(), &call, 1_800_000)?;
        r.pump(3000).await?;
        again(&mut r, Path::new(BIN), &["n-a"]).await?;
        r.pump(4000).await?;
        let page = r.hist(&child).await?;
        ensure!(
            page["summary"]["call"]["state"] == "open"
                && page["summary"]["start"]["reason"]
                    == "Waiting for a free start place. Occupied by n-a",
            "{page}"
        );
        // The start says why. The message must not blame the account for it.
        ensure!(
            page["items"][0]["state"]["reason"]["tag"] == "queued",
            "{page}"
        );
        r.finish("n-a", "EndTurn").await?;
        r.until("the call did not start", |r| r.texts(&child) == ["look"])
            .await?;
        r.pump(1000).await?;
        ensure!(r.texts(&child) == ["look"], "{:?}", r.prompts);
        r.host.stop().await
    })
}

/// A stop is accepted at every moment of a start. Nothing is sent after one
/// that came before the prompt, and the worker gives its place back at once.
#[test]
#[ignore = "staged service"]
fn a_call_can_be_stopped_while_its_worker_starts() -> Result<()> {
    tasks::simulated(async {
        let root = tempfile::tempdir()?;
        let mut r = ready(root.path(), |v| {
            let limits = &mut v["account"]["policy"]["limits"];
            limits["sessions_at_once"] = json!(2);
            limits["starts_per_hour"] = json!(60);
            v["idle_hibernate_ms"] = json!(3_600_000);
        })
        .await?;
        let (mut before, mut after) = (0, 0);
        for n in 0..4 {
            let slept = r.slept.len();
            let text = format!("look {n}");
            // The start of a worker moves the account under a new call.
            let mut a = json!({});
            // From the checkout over the start and the prompt to the turn: the
            // Machine comes one order further each time before the stop.
            r.orders = Some(n);
            for _ in 0..40 {
                a = r
                    .ask("n-a", &format!("go{n}"), "calls.start", job(&text))
                    .await?;
                if a["state"] == "ok" {
                    break;
                }
                r.pump(50).await?;
            }
            let child = a["value"]["child"]
                .as_str()
                .with_context(|| format!("{n}: {a}"))?
                .to_owned();
            r.pump(100).await?;
            let sent = r.texts(&child).len();
            let stop = json!({"call":a["value"]["call"]});
            let op = format!("stop{n}");
            let stopped = r.ask("n-a", &op, "calls.cancel", stop.clone()).await?;
            ensure!(stopped["state"] == "ok", "stop {n}: {stopped}");
            r.orders = None;
            r.pump(25).await?;
            let withdrawn = r.hist(&child).await?["summary"]["queued"] == 0 && sent == 0;
            let told = r.texts(&child).len();
            if told == 0 {
                before += 1;
                r.pump(1500).await?;
                ensure!(
                    r.texts(&child).is_empty() && withdrawn,
                    "{n}: sent after its stop"
                );
            } else {
                after += 1;
                ensure!(r.texts(&child) == [text], "{n}: {:?}", r.prompts);
                r.pump(300).await?;
                r.finish(&child, "Cancelled").await?;
            }
            if r.launched().contains(&child.as_str()) {
                r.until("its worker kept the place", |r| r.slept.len() > slept)
                    .await?;
                ensure!(r.slept[slept..] == [child.clone()], "{:?}", r.slept);
            }
            let state = r.ask("n-a", "read", "calls.get", stop).await?;
            ensure!(state["value"]["state"] == "stopped", "{n}: {state}");
        }
        ensure!((before, after) == (2, 2), "before {before}, after {after}");
        r.host.stop().await
    })
}

/// The start has left and its Machine has not answered yet. The stop counts, and
/// the worker that then appears has nothing to do and ends at once.
#[test]
#[ignore = "staged service"]
fn a_call_can_be_stopped_before_its_worker_is_known() -> Result<()> {
    tasks::simulated(async {
        let root = tempfile::tempdir()?;
        let mut r = ready(root.path(), |v| {
            v["account"]["policy"]["limits"]["sessions_at_once"] = json!(2);
            v["idle_hibernate_ms"] = json!(3_600_000);
        })
        .await?;
        r.defer_start = true;
        let a = r.ask("n-a", "one", "calls.start", job("look")).await?;
        let child = a["value"]["child"].as_str().context("child")?.to_owned();
        r.until("its start did not leave", |r| !r.late.is_empty())
            .await?;
        let stop = json!({"call":a["value"]["call"]});
        let stopped = r.ask("n-a", "stop", "calls.cancel", stop.clone()).await?;
        ensure!(stopped["state"] == "ok", "{stopped}");
        for n in 0.. {
            let state = r.ask("n-a", "read", "calls.get", stop.clone()).await?;
            if state["value"]["state"] == "stopped" {
                break;
            }
            ensure!(n < 100, "{state}");
            r.pump(50).await?;
        }
        r.defer_start = false;
        r.until("the empty worker kept its place", |r| {
            r.slept == [child.clone()]
        })
        .await?;
        ensure!(r.texts(&child).is_empty(), "{:?}", r.prompts);
        r.host.stop().await
    })
}

/// The way back, with the binary of the release before if one is named. A call
/// that failed stays failed, and its start takes no place for long.
#[test]
#[ignore = "staged service"]
fn a_failed_call_stays_failed_in_the_service_before() -> Result<()> {
    // Another release is a process, in real time.
    match std::env::var_os("RETURN_SERVICE").map(PathBuf::from) {
        None => tasks::simulated(stays_failed(None)),
        old => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(stays_failed(old)),
    }
}
async fn stays_failed(old: Option<PathBuf>) -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = ready(root.path(), |v| {
        v["account"]["policy"]["limits"]["sessions_at_once"] = json!(2);
        v["idle_hibernate_ms"] = json!(3_600_000);
    })
    .await?;
    r.defer_checkout = true;
    let a = r.ask("n-a", "one", "calls.start", job("look")).await?;
    let child = a["value"]["child"].as_str().context("child")?.to_owned();
    let call = a["value"]["call"].as_str().context("call")?.to_owned();
    r.pump(2500).await?;
    older(root.path(), &call, 600_000)?;
    for n in 0.. {
        r.pump(100).await?;
        if r.hist(&child).await?["summary"]["call"]["state"] == "failed" {
            break;
        }
        ensure!(n < 100, "it did not fail");
    }
    r.defer_checkout = false;
    for binary in [old.as_deref().unwrap_or(Path::new(BIN)), Path::new(BIN)] {
        again(&mut r, binary, &["n-a"]).await?;
        r.pump(6000).await?;
        let page = r.hist(&child).await?;
        ensure!(page["summary"]["call"]["state"] == "failed", "{page}");
        ensure!(r.texts(&child).is_empty(), "{:?}", r.prompts);
        let launched = r.launched().iter().filter(|s| **s == child).count();
        let slept = r.slept.iter().filter(|s| **s == child).count();
        ensure!(
            launched == slept,
            "an empty worker kept a place: started {launched}, ended {slept}"
        );
        eprintln!("{}: empty starts {launched}", binary.display());
    }
    r.say(&child, "more").await?;
    r.until("the child did not start", |r| r.texts(&child) == ["more"])
        .await?;
    r.host.stop().await
}

/// Its caller can take back a call that only waits. Before, this was refused
/// with "not running", so nothing but the start could end it.
#[test]
#[ignore = "staged service"]
fn a_call_without_a_place_can_be_stopped() -> Result<()> {
    tasks::simulated(async {
        let root = tempfile::tempdir()?;
        let mut r = ready(root.path(), |v| {
            v["account"]["policy"]["limits"]["sessions_at_once"] = json!(1);
        })
        .await?;
        let a = r.ask("n-a", "one", "calls.start", job("look")).await?;
        let child = a["value"]["child"].as_str().context("child")?.to_owned();
        let get = json!({"call":a["value"]["call"]});
        r.pump(2000).await?;
        let stopped = r.ask("n-a", "stop", "calls.cancel", get.clone()).await?;
        ensure!(stopped["state"] == "ok", "{stopped}");
        let again = r.ask("n-a", "stop", "calls.cancel", get.clone()).await?;
        ensure!(again["state"] == "ok", "{again}");
        let mut last = Value::Null;
        for _ in 0..40 {
            last = r.ask("n-a", "read", "calls.get", get.clone()).await?;
            if last["value"]["state"] != "open" {
                break;
            }
            r.pump(50).await?;
        }
        ensure!(last["value"]["state"] == "stopped", "{last}");
        r.finish("n-a", "EndTurn").await?;
        r.until("the caller was not told", |r| r.texts("n-a").len() == 2)
            .await?;
        r.finish("n-a", "EndTurn").await?;
        r.pump(3000).await?;
        ensure!(
            r.texts(&child).is_empty() && !r.launched().contains(&child.as_str()),
            "a stopped call ran: {:?} {:?}",
            r.launched(),
            r.prompts
        );
        // It asks nobody for a place, and a person can still go on with it.
        ensure!(r.slept.is_empty(), "{:?}", r.slept);
        r.say(&child, "more").await?;
        r.until("the child did not start", |r| r.texts(&child) == ["more"])
            .await?;
        r.host.stop().await
    })
}

/// The worker runs and the account lets no turn leave. Before, the call said
/// only "open", refused every stop and kept its place for ever.
#[test]
#[ignore = "staged service"]
fn a_call_whose_turn_may_not_leave_says_why_and_ends() -> Result<()> {
    tasks::simulated(async {
        for (points, why) in [
            (false, "Waiting for a free turn. Occupied by n-a"),
            (
                true,
                "Waiting for points for turns that no person sends. None are left.",
            ),
        ] {
            let root = tempfile::tempdir()?;
            let mut r = ready(root.path(), |v| {
                let policy = &mut v["account"]["policy"];
                policy["limits"]["sessions_at_once"] = json!(4);
                policy["limits"]["starts_per_hour"] = json!(30);
                if points {
                    policy["alone"]["account"] = json!({"full":1,"back_ms":600_000});
                } else {
                    policy["limits"]["turns_at_once"] = json!(1);
                }
                v["idle_hibernate_ms"] = json!(3_600_000);
            })
            .await?;
            if points {
                let a = r.ask("n-a", "zero", "calls.start", job("first")).await?;
                let child = a["value"]["child"].as_str().context("child")?.to_owned();
                r.until("the point was not spent", |r| !r.texts(&child).is_empty())
                    .await?;
                r.finish(&child, "EndTurn").await?;
                r.until("the first did not sleep", |r| r.slept.len() == 1)
                    .await?;
            }
            for stop in [true, false] {
                let op = format!("go-{stop}");
                let a = r.ask_again("n-a", &op, "calls.start", job(&op)).await?;
                let child = a["value"]["child"]
                    .as_str()
                    .with_context(|| a.to_string())?
                    .to_owned();
                let call = json!({"call":a["value"]["call"]});
                r.until("no worker", |r| r.launched().contains(&child.as_str()))
                    .await?;
                r.pump(2500).await?;
                let told = r.ask("n-a", "read", "calls.get", call.clone()).await?;
                let page = r.hist(&child).await?;
                ensure!(
                    told["value"]["reason"] == why && page["summary"]["start"]["reason"] == why,
                    "{told} {page}"
                );
                if stop {
                    let end = r.ask("n-a", "stop", "calls.cancel", call.clone()).await?;
                    ensure!(end["state"] == "ok", "{end}");
                } else {
                    older(
                        root.path(),
                        a["value"]["call"].as_str().context("call")?,
                        600_000,
                    )?;
                }
                r.until("its worker kept the place", |r| r.slept.contains(&child))
                    .await?;
                let end = r.ask("n-a", "read", "calls.get", call.clone()).await?;
                let want = if stop { "stopped" } else { "failed" };
                ensure!(
                    end["value"]["state"] == want
                        && (stop || end["value"]["error"] == "launch_timeout"),
                    "{end}"
                );
                if stop && !points {
                    // The caller hears of it, then the turn is free again and the
                    // same child goes on.
                    r.finish("n-a", "EndTurn").await?;
                    r.until("the caller was not told", |r| r.texts("n-a").len() == 2)
                        .await?;
                    r.pump(300).await?;
                    r.finish("n-a", "EndTurn").await?;
                    let mut more = call;
                    more["text"] = json!("more");
                    let a = r.ask_again("n-a", "more", "calls.continue", more).await?;
                    ensure!(a["state"] == "ok", "{a}");
                    r.until("the child did not go on", |r| !r.texts(&child).is_empty())
                        .await?;
                    ensure!(r.texts(&child) == ["more"], "{:?}", r.prompts);
                    break;
                }
                r.pump(1500).await?;
                ensure!(r.texts(&child).is_empty(), "sent after its end");
            }
            r.host.stop().await?;
        }
        Ok(())
    })
}

/// The worker has the prompt and begins its turn late. One stop is enough: it
/// is accepted at once and reaches the turn when that begins.
#[test]
#[ignore = "staged service"]
fn one_stop_is_enough_before_the_turn_begins() -> Result<()> {
    tasks::simulated(async {
        for restart in [false, true] {
            let root = tempfile::tempdir()?;
            let mut r = ready(root.path(), |v| {
                v["account"]["policy"]["limits"]["sessions_at_once"] = json!(3);
            })
            .await?;
            r.mute = true;
            let a = r.ask("n-a", "one", "calls.start", job("look")).await?;
            let child = a["value"]["child"].as_str().context("child")?.to_owned();
            r.until("no prompt", |r| !r.texts(&child).is_empty())
                .await?;
            let id = r.prompts.last().context("prompt")?.2.clone();
            let call = json!({"call":a["value"]["call"]});
            let stop = r.ask("n-a", "stop", "calls.cancel", call.clone()).await?;
            ensure!(stop["state"] == "ok", "{stop}");
            if restart {
                again(&mut r, Path::new(BIN), &["n-a", &child]).await?;
            }
            r.pump(3000).await?;
            ensure!(r.other.is_empty(), "{:?}", r.other);
            let begun = json!({"event":"turn_started","command_id":id,"turn_id":id});
            r.ev(&child, begun).await?;
            r.until("the turn did not hear of its stop", |r| !r.other.is_empty())
                .await?;
            r.pump(1500).await?;
            ensure!(
                r.other.len() == 1 && r.other[0].contains(&child) && r.texts(&child) == ["look"],
                "{:?} {:?}",
                r.other,
                r.prompts
            );
            r.finish(&child, "Cancelled").await?;
            r.until("its worker kept the place", |r| r.slept == [child.clone()])
                .await?;
            let end = r.ask("n-a", "read", "calls.get", call).await?;
            ensure!(end["value"]["state"] == "stopped", "{end}");
            r.host.stop().await?;
        }
        Ok(())
    })
}

/// A caller that goes on the moment its call says finished. The worker of that
/// call ends just then and moves the account under the new one.
#[test]
#[ignore = "staged service"]
fn a_call_right_after_the_end_of_another_is_accepted() -> Result<()> {
    tasks::simulated(async {
        let root = tempfile::tempdir()?;
        let mut r = ready(root.path(), |v| {
            v["account"]["policy"]["limits"]["sessions_at_once"] = json!(6);
            v["account"]["policy"]["limits"]["starts_per_hour"] = json!(200);
            v["account"]["policy"]["alone"]["unasked_in_row"] = json!(1000);
            v["agent_calls"]["limits"] = json!({"hourly":1000,"total_hourly":1000});
            v["idle_hibernate_ms"] = json!(3_600_000);
        })
        .await?;
        let mut last = r.ask("n-a", "go", "calls.start", job("go")).await?;
        for n in 0..14 {
            ensure!(last["state"] == "ok", "{n}: {last}");
            let child = last["value"]["child"].as_str().context("child")?.to_owned();
            let call = json!({"call":last["value"]["call"]});
            let text = if n == 0 {
                "go".into()
            } else {
                format!("go {n}")
            };
            r.until("not sent", |r| {
                r.texts(&child).last() == Some(&text.as_str())
            })
            .await?;
            r.pump(300).await?;
            r.finish(&child, "EndTurn").await?;
            while r.ask("n-a", "read", "calls.get", call.clone()).await?["value"]["state"]
                != "finished"
            {}
            let text = format!("go {}", n + 1);
            let op = format!("op{n}");
            let (name, args) = if n % 2 == 0 {
                ("calls.start", job(&text))
            } else {
                let mut more = call;
                more["text"] = json!(text);
                ("calls.continue", more)
            };
            last = r.ask_again("n-a", &op, name, args).await?;
        }
        for n in 1..14 {
            let text = format!("go {n}");
            ensure!(
                r.prompts.iter().filter(|(_, t, _)| *t == text).count() == 1,
                "{text} was not sent once"
            );
        }
        r.host.stop().await
    })
}

/// The ten minutes go on over a restart of the service, as in the old system.
#[test]
#[ignore = "staged service"]
fn a_restart_gives_a_call_no_new_ten_minutes() -> Result<()> {
    tasks::simulated(async {
        let root = tempfile::tempdir()?;
        let mut r = ready(root.path(), |_| {}).await?;
        r.defer_checkout = true;
        let a = r.ask("n-a", "one", "calls.start", job("look")).await?;
        let child = a["value"]["child"].as_str().context("child")?.to_owned();
        r.pump(2500).await?;
        older(
            root.path(),
            a["value"]["call"].as_str().context("call")?,
            540_000,
        )?;
        again(&mut r, Path::new(BIN), &["n-a"]).await?;
        r.pump(3000).await?;
        let page = r.hist(&child).await?;
        ensure!(page["summary"]["call"]["state"] == "open", "{page}");
        older(
            root.path(),
            a["value"]["call"].as_str().context("call")?,
            60_000,
        )?;
        for n in 0.. {
            let page = r.hist(&child).await?;
            if page["summary"]["call"]["error"] == "launch_timeout" {
                break;
            }
            ensure!(n < 100, "{page}");
            r.pump(50).await?;
        }
        ensure!(r.texts(&child).is_empty(), "{:?}", r.prompts);
        r.host.stop().await
    })
}
