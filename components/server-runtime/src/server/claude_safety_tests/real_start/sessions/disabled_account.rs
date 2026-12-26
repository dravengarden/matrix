//! The account of a session is turned off. Its prompts stay with whoever has the
//! session, the Hub or an actor, and none of them leaves. The Service has the key of
//! this account, as it has for most sessions of Codex.
use std::collections::BTreeMap;

use super::prompts::{asked, asleep, say, send_now, turn_of};
use super::*;
use crate::core::ACCOUNT_OFF_DETAIL;
use crate::machine_protocol::PortableCredentialBundle;
use crate::provider_account::ProviderAccountId;
use crate::server::agents::tests_support::changed_package;
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::server::provider_accounts::{self, retirement};
use crate::server::session_actor::evidence::{Evidence, Sources};
use crate::store::provider_accounts::portable::{PortableCall, Use};
use crate::store::provider_accounts::{Change, Mutation};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Off {
    Disabled,
    Revoked,
}

/// Who has the session, and how its account ends.
#[derive(Clone, Copy, Debug)]
struct Case {
    actor: bool,
    off: Off,
}

/// What the owner does with an account in the app.
async fn change(controller: &HubController, change: Change) -> Result<(), &'static str> {
    let accounts = controller.store().provider_accounts(OWNER_ID).await;
    let mutation = Mutation {
        expected_revision: accounts.unwrap().revision,
        change,
    };
    let operation = uuid::Uuid::new_v4().to_string();
    let state = controller.state();
    let done =
        provider_accounts::update_value(&state.accounts, OWNER_ID, &operation, &mutation).await;
    done.map(drop)
}

fn account(controller: &HubController) -> ProviderAccountId {
    let session = controller.hub().session_info(MOVED).unwrap();
    session.meta.provider_account_id
}

async fn turn_off(controller: &HubController, off: Off) {
    let id = account(controller);
    let off = match off {
        Off::Disabled => Change::SetEnabled { id, enabled: false },
        Off::Revoked => Change::BeginRevocation { id },
    };
    change(controller, off).await.unwrap();
}

/// Whether the owner could turn it on again.
async fn turn_on(controller: &HubController) -> bool {
    let id = account(controller);
    let on = Change::SetEnabled { id, enabled: true };
    change(controller, on).await.is_ok()
}

/// A session of an account whose key the Service has.
fn with_a_key(dir: &Path, machine: &Machine) {
    process(async {
        let controller = HubController::start(dir, machine).await;
        let create = Change::Create {
            provider_id: CODEX.into(),
            label: "Fixture".into(),
        };
        change(&controller, create).await.unwrap();
        let store = controller.store();
        let accounts = store.provider_accounts(OWNER_ID).await.unwrap().accounts;
        let account = accounts.iter().find(|account| account.provider_id == CODEX);
        let account = account.unwrap().id.clone();
        let package = changed_package(CODEX, &[]);
        let bundle = PortableCredentialBundle {
            portable_schema: "codex-auth-v1".into(),
            method_id: "api-key".into(),
            // It says "for-tests".
            values: BTreeMap::from([("api_key".into(), "Zm9yLXRlc3Rz".into())]),
        };
        // The Controllers that follow open the same keys.
        let keys = retirement::open_provider_auth(dir).unwrap();
        let keys = keys.account(&account).unwrap();
        let (usage, call) = (Use::Commit, PortableCall::Vault);
        let commit = || async {
            keys.commit_shared(&[package], &bundle, None, CODEX, Some(0))
                .map(drop)
        };
        let done = store.with_portable_account(OWNER_ID, &account, usage, call, |_| true, commit);
        done.await.unwrap();
        let named = |meta: &mut crate::core::SessionMeta| {
            meta.provider_account_id = account.clone();
            meta.provider_auth_generation = Some(1);
        };
        controller.add_changed_session(CODEX, MOVED, named).await;
        controller.end(End::Release).await;
    });
    process(prepared(dir, machine, false));
}

/// What a person sees of the session at one moment.
#[derive(Debug, PartialEq, Eq)]
struct Seen {
    when: String,
    queue: Vec<String>,
    drafts: Vec<String>,
    status: crate::agent_model::Status,
    /// The last line of the transcript.
    last: String,
}

type Story = Vec<Seen>;

async fn look(controller: &HubController, when: &str) -> Seen {
    decide(controller).await;
    let hub = controller.hub();
    hub.ensure_resident(MOVED, "test").await.unwrap();
    let (queue, drafts) = hub.queue_and_drafts(MOVED, |_| true).unwrap();
    let [queue, drafts] = [queue, drafts].map(|rows| rows.into_iter().map(|row| row.text));
    let (log, _) = hub.snapshot(MOVED).unwrap();
    let mut lines = log.iter().rev().map(|row| &row.event);
    let last = lines.find(|event| {
        !matches!(event, Event::Update { update }
            if update["sessionUpdate"] == "available_commands_update")
    });
    Seen {
        when: when.into(),
        queue: queue.collect(),
        drafts: drafts.collect(),
        status: hub.session_info(MOVED).unwrap().meta.status,
        last: serde_json::to_string(&last).unwrap(),
    }
}

/// What `serve` repeats for as long as it runs: prompts that nobody can be sure of are
/// decided. With an account that is off it does not always come to an end.
async fn decide(controller: &HubController) {
    controller.settle_handoffs(false).await;
    let (hub, store) = (controller.hub(), controller.store());
    let router = &controller.state().runtime_router;
    let from = Sources {
        hub: &hub,
        store: Some(&store),
        router,
    };
    let settled = |id: &str| (router.runtime(id)).is_some_and(|one| one.inventory_settled());
    let mut evidence = Evidence::default();
    for _ in 0..20 {
        if evidence.settle(&from, settled).await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn begun(dir: &Path, machine: &Machine, case: Case) -> HubController {
    let controller = runs(dir, machine).await;
    if case.actor && !controller.hub().is_actor_session(MOVED) {
        shifts(&controller, dir, "home").await;
    }
    decide(&controller).await;
    controller
}

/// The same, and the person still has this message, once.
async fn kept(controller: &HubController, when: &str, text: &str) -> Seen {
    let mut seen = look(controller, when).await;
    for _ in 0..10 {
        let rows = seen.queue.iter().chain(&seen.drafts);
        if rows.filter(|row| *row == text).count() == 1 {
            return seen;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        seen = look(controller, when).await;
    }
    panic!("{text} is not kept: {seen:?}");
}

/// The same with the Hub and with an actor, and the person sees the same.
fn alike(run: impl Fn(&Path, &Machine, Case) -> Story + Sync) {
    in_pairs([Off::Disabled, Off::Revoked], |off| {
        let [hub, actor] = [false, true].map(|actor| {
            let directory = tempfile::tempdir().unwrap();
            let (dir, machine) = (directory.path(), Machine::default());
            with_a_key(dir, &machine);
            let story = run(dir, &machine, Case { actor, off });
            gone(dir);
            story
        });
        assert_eq!(hub, actor, "{off:?}: the Hub, and an actor");
    });
}

/// Restarts of both kinds and new connections. Then the account is turned on, and a
/// person sends what waits.
fn stays(dir: &Path, machine: &Machine, case: Case, text: &str, story: &mut Story) {
    let sent = machine.delivered().len();
    for how in [End::Release, End::Crash] {
        gone(dir);
        process(async {
            let mut controller = begun(dir, machine, case).await;
            nothing_leaves(machine, sent).await;
            controller.disconnect();
            controller.reconnect(machine).await;
            nothing_leaves(machine, sent).await;
            story.push(kept(&controller, &format!("before {how:?}"), text).await);
            assert_eq!(machine.delivered().len(), sent, "{case:?}");
            controller.end(how).await;
        });
    }
    gone(dir);
    process(async {
        let controller = begun(dir, machine, case).await;
        let on = turn_on(&controller).await;
        assert_eq!(on, case.off == Off::Disabled, "{case:?}");
        nothing_leaves(machine, sent).await;
        story.push(kept(&controller, "turned on", text).await);
        if !items(&controller)[0].is_empty() {
            send_now(&controller).await;
        }
        let now = machine.settled().await.len();
        assert!(now <= sent + usize::from(on), "{case:?}: {now} of {sent}");
        let when = format!("asked for, sent {}", now - sent);
        story.push(if now == sent {
            kept(&controller, &when, text).await
        } else {
            look(&controller, &when).await
        });
        controller.end(End::Crash).await;
    });
    let sent = machine.delivered().len();
    gone(dir);
    process(async {
        let controller = begun(dir, machine, case).await;
        nothing_leaves(machine, sent).await;
        controller.end(End::Release).await;
    });
}

#[test]
fn a_prompt_of_a_disabled_account_starts_no_worker() {
    alike(|dir, machine, case| {
        let mut story = Story::new();
        process(async {
            let controller = begun(dir, machine, case).await;
            turn_off(&controller, case.off).await;
            say(&controller, "go").await;
            nothing_leaves(machine, 0).await;
            assert_eq!(machine.launches(), 0, "{case:?}");
            story.push(kept(&controller, "not sent", "go").await);
            controller.end(End::Release).await;
        });
        asleep(dir);
        stays(dir, machine, case, "go", &mut story);
        story
    });
}

/// A turn runs, a prompt waits behind it, and the account is turned off.
async fn off_in_a_turn(dir: &Path, machine: &Machine, case: Case) -> HubController {
    let controller = begun(dir, machine, case).await;
    say(&controller, "one").await;
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    machine.echo(MOVED, "one", "one");
    taken(machine, MOVED).await;
    say(&controller, "two").await;
    turn_off(&controller, case.off).await;
    machine.say(MOVED, "one", "the answer");
    machine.finish(MOVED);
    nothing_leaves(machine, 1).await;
    taken(machine, MOVED).await;
    controller
}

/// The turn goes on like any other once its account is on again.
#[test]
fn a_turn_whose_account_is_on_again_ends_as_usual() {
    for actor in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        with_a_key(dir, &machine);
        let off = Off::Disabled;
        process(async {
            let controller = begun(dir, &machine, Case { actor, off }).await;
            say(&controller, "one").await;
            assert!(machine.wait_for(1).await, "{}", controller.explain().await);
            machine.echo(MOVED, "one", "one");
            taken(&machine, MOVED).await;
            say(&controller, "two").await;
            turn_off(&controller, off).await;
            machine.say(MOVED, "one", "the answer");
            nothing_leaves(&machine, 1).await;
            taken(&machine, MOVED).await;
            assert!(turn_on(&controller).await);
            machine.finish(MOVED);
            assert!(machine.wait_for(2).await, "{}", controller.explain().await);
            assert_eq!(machine.settled().await.len(), 2, "actor: {actor}");
            controller.end(End::Release).await;
        });
        gone(dir);
    }
}

/// This is no proof of the check of the account: the session stays busy, and that alone
/// holds the prompt back, also over the restarts. Only the last step, where a person asks
/// for it, needs the check.
#[test]
fn a_disabled_account_sends_nothing_when_its_turn_ends() {
    alike(|dir, machine, case| {
        let mut story = Story::new();
        process(async {
            let controller = off_in_a_turn(dir, machine, case).await;
            let seen = kept(&controller, "the worker ended the turn", "two").await;
            assert_eq!(seen.status, crate::agent_model::Status::Interrupted);
            assert!(seen.last.contains(ACCOUNT_OFF_DETAIL), "{seen:?}");
            let (log, _) = controller.hub().snapshot(MOVED).unwrap();
            let said = serde_json::to_string(&log).unwrap();
            assert_eq!(said.matches("the answer").count(), 1, "{said}");
            story.push(seen);
            controller.end(End::Release).await;
        });
        stays(dir, machine, case, "two", &mut story);
        story
    });
}

#[test]
fn a_person_stops_a_turn_of_a_disabled_account() {
    alike(|dir, machine, case| {
        let mut story = Story::new();
        process(async {
            let mut controller = off_in_a_turn(dir, machine, case).await;
            let cancel = json!({"type": "cancel"});
            let done = asked(&controller, &RequestCaller::Person, cancel).await;
            nothing_leaves(machine, 1).await;
            let when = format!("stop asked for: {done}, {}", machine.cancelled());
            story.push(look(&controller, &when).await);
            let on = turn_on(&controller).await;
            nothing_leaves(machine, 1).await;
            story.push(look(&controller, &format!("turned on: {on}")).await);
            controller.reconnect(machine).await;
            let now = machine.settled().await.len();
            assert!(now <= 1 + usize::from(on), "{case:?}: {now}");
            story.push(look(&controller, &format!("a new connection: {now}")).await);
            controller.end(End::Release).await;
        });
        story
    });
}

/// The Machine lost the request for a worker, so the command of the prompt waits in the
/// connection, and a new connection writes the request again. What is asked for and
/// started in all.
async fn written_again(
    dir: &Path,
    machine: &Machine,
    case: Case,
    off: bool,
) -> (HubController, [usize; 2]) {
    let mut controller = begun(dir, machine, case).await;
    machine.lose_launches(true);
    say(&controller, "go").await;
    let asked = || machine.asked_to_start().len();
    until("the worker is asked for", async || asked() > 0).await;
    assert_eq!(asked(), 1, "{case:?}");
    if off {
        turn_off(&controller, case.off).await;
    }
    machine.lose_launches(false);
    controller.disconnect();
    controller.reconnect(machine).await;
    machine.settled().await;
    (controller, [asked(), machine.launches()])
}

#[test]
fn a_new_connection_does_not_write_a_command_of_a_disabled_account_again() {
    alike(|dir, machine, case| {
        let mut story = Story::new();
        process(async {
            let (controller, done) = written_again(dir, machine, case, true).await;
            assert_eq!(done, [1, 0], "{case:?}");
            nothing_leaves(machine, 0).await;
            controller.end(End::Crash).await;
        });
        stays(dir, machine, case, "go", &mut story);
        // The kill may come before the end of the prompt is stored. Then it is a draft
        // and not in the queue, and which one it is differs from run to run.
        Story::new()
    });
}

/// Otherwise the test above would show nothing.
#[test]
fn a_new_connection_writes_a_command_of_an_enabled_account_again() {
    for actor in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        with_a_key(dir, &machine);
        let off = Off::Disabled;
        process(async {
            let case = Case { actor, off };
            let (controller, done) = written_again(dir, &machine, case, false).await;
            assert_eq!(done, [2, 1], "actor: {actor}");
            controller.end(End::Release).await;
        });
        gone(dir);
    }
}

#[test]
fn an_idle_worker_of_a_disabled_account_gets_nothing() {
    alike(|dir, machine, case| {
        let mut story = Story::new();
        process(async {
            let controller = begun(dir, machine, case).await;
            say(&controller, "one").await;
            turn_of(&controller, machine, "one", 1).await;
            turn_off(&controller, case.off).await;
            let before = machine.commands().len();
            say(&controller, "two").await;
            nothing_leaves(machine, 1).await;
            assert_eq!(machine.commands().len(), before, "{case:?}");
            story.push(kept(&controller, "not sent", "two").await);
            controller.end(End::Release).await;
        });
        stays(dir, machine, case, "two", &mut story);
        story
    });
}
