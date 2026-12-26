//! What each row of the table of protected accounts does in the rules that read
//! it (chg-n94nxc). The rules are asked as the queue and the Machine's connection
//! ask them. Another value here is another protection of that account.
use std::collections::BTreeSet;
use std::time::Duration;

use super::cases;
use super::crash_loop::{LONG, looping};
use super::hub::HubController;
use super::login::MACHINE;
use super::machine::Machine;
use super::{Controller, End};
use crate::account_controls::{AccountState, Transition};
use crate::account_protection;
use crate::core::Status;
use crate::prompt_origin::RequestCaller;
use crate::provider_account::ProviderAccountId;
use crate::remote_runtime::account_gate::{Admission, Failure};
use crate::server::provider_accounts::controls::{self, side_question};

const NO_RULE: &str = "";
const ALL: &str = "refusal starts runs loop restart aside queue";

/// Provider, its default account, a named one.
const EXPECTED: [(&str, &str, &str); 12] = [
    ("claude-code", "runs restart aside queue", ALL),
    ("antigravity", NO_RULE, NO_RULE),
    ("matrix-pi-anthropic", "queue", "queue"),
    ("matrix-pi-gemini", NO_RULE, NO_RULE),
    ("claude-deepseek", NO_RULE, NO_RULE),
    ("codex", NO_RULE, NO_RULE),
    ("codex-deepseek", NO_RULE, NO_RULE),
    ("deepseek-harness", NO_RULE, NO_RULE),
    ("grok", NO_RULE, NO_RULE),
    ("matrix-pi-deepseek", NO_RULE, NO_RULE),
    ("matrix-pi-openai", NO_RULE, NO_RULE),
    // It has no row. A refusal does not hold it yet.
    (
        "invented",
        "starts runs loop restart aside queue",
        "starts runs loop restart aside queue",
    ),
];

/// Two sessions of the account that was made for this case.
async fn sessions(controller: &HubController, provider: &str, named: bool) -> [String; 2] {
    let account = named.then(|| ProviderAccountId::try_from(uuid::Uuid::new_v4().to_string()));
    let account = account.map_or_else(ProviderAccountId::default, Result::unwrap);
    let ids = ["one", "two"].map(|id| format!("{provider}-{named}-{id}"));
    for id in &ids {
        let change = |meta: &mut crate::core::SessionMeta| {
            meta.provider_account_id = account.clone();
        };
        controller.add_changed_session(provider, id, change).await;
        controller.hub().set_status(id, Status::Running, None);
    }
    ids
}

/// The rules that cover the account of `sessions`, but for the crash loop.
fn rules(controller: &HubController, [one, two]: &[String; 2]) -> Vec<&'static str> {
    let (state, hub) = (&controller.state().accounts, controller.hub());
    let meta = |id: &str| hub.session_info(id).unwrap().meta;
    let gate = controls::send_gate(state);
    let mut rules = Vec::new();

    // Each account has clocks of its own, also the default ones, which share their ID.
    let account = meta(one).provider_account_id;
    let run = controls::run_turn(state, &meta(one).provider, &account);
    assert!(run.is_ok(), "{one} waits for a run of another account");
    if matches!(run, Ok(Some(_))) {
        rules.push("runs");
    }
    drop(run);
    controls::machine_connects(state, MACHINE);
    let first = gate(&meta(one), true);
    assert_eq!(first, Admission::Open, "{one}");
    if matches!(gate(&meta(two), true), Admission::After(_)) {
        rules.push("starts");
    }
    if hub.retry_decides_first(one, &RequestCaller::Automation, None) {
        rules.push("restart");
    }
    if hub.queued_account(one).is_some() {
        rules.push("queue");
    }
    let asked = [one, two].map(|id| side_question::begin(state, id, id, id));
    assert!(asked[0].is_ok(), "{one} waits for another account");
    if asked.iter().any(Result::is_err) {
        rules.push("aside");
    }

    let [_, error, _] = cases::refusals();
    let recorded = controls::refusal_recorder(state)(Failure {
        session_id: one.clone(),
        ending: format!("error: {error}"),
        auth_generation: None,
    });
    let held = gate(&meta(two), false) == Admission::Held;
    assert_eq!(recorded.is_some(), held, "{one}");
    if held {
        rules.push("refusal");
    }
    rules
}

/// A later release may have stored such a hold. After going back to this one it still
/// counts, although none is made here.
#[tokio::test]
async fn a_stored_hold_of_a_provider_without_a_row_counts() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    let accounts = &controller.state().accounts;
    let [one, two] = sessions(&controller, "invented", true).await;
    let meta = |id: &str| controller.hub().session_info(id).unwrap().meta;
    let gate = controls::send_gate(accounts);
    assert!(gate(&meta(&one), false) != Admission::Held);
    assert_eq!(controls::parked_reason(accounts, &meta(&one)), None);
    let hold = Transition {
        state: AccountState::VerificationRequired,
        reason: "a later release".into(),
        stop_units: false,
        until_ms: None,
    };
    let account = meta(&one).provider_account_id;
    let stored = controls::of(accounts).unwrap();
    let stored = stored.raise(account.as_str(), "owner", "invented", &hold);
    assert!(stored.await.unwrap());
    for id in [&one, &two] {
        assert_eq!(gate(&meta(id), false), Admission::Held);
        assert!(controls::parked_reason(accounts, &meta(id)).is_some());
        assert!(controls::revival_gate(accounts, &meta(id)).is_err());
        assert!(side_question::begin(accounts, id, id, id).is_err());
    }
    controller.end(End::Release).await;
}

#[tokio::test]
async fn each_row_has_the_protection_it_had() {
    let mut found = Vec::new();
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    // Every account waits for a gap after the start of the process.
    let gap = Duration::from_secs(1);
    controller.pace_starts(gap);
    tokio::time::sleep(gap * 2).await;
    let differences = account_protection::differences();
    for (provider, _, _) in EXPECTED {
        for named in [false, true] {
            let sessions = sessions(&controller, provider, named).await;
            found.push(rules(&controller, &sessions));
        }
    }
    assert!(machine.delivered().is_empty());
    controller.end(End::Release).await;

    let directory = tempfile::tempdir().unwrap();
    let controller = looping(directory.path(), &machine, LONG).await;
    let mut each = found.iter_mut();
    for (provider, _, _) in EXPECTED {
        for named in [false, true] {
            let [one, _] = sessions(&controller, provider, named).await;
            let meta = controller.hub().session_info(&one).unwrap().meta;
            let rules = each.next().unwrap();
            if controls::braked(&controller.state().accounts, &meta) {
                rules.push("loop");
            }
        }
    }
    controller.end(End::Release).await;
    assert_eq!(account_protection::differences(), differences);
    let found = found.into_iter();
    let expected = EXPECTED.iter().flat_map(|(provider, default, named)| {
        [(provider, "default", default), (provider, "named", named)]
    });
    for ((provider, kind, expected), found) in expected.zip(found) {
        let set = |rules: Vec<&'static str>| rules.into_iter().collect::<BTreeSet<_>>();
        let expected = set(expected.split_whitespace().collect());
        assert_eq!(set(found), expected, "{provider}, {kind} account");
    }
}
