use serde_json::json;

use matrix_store::session_binding::{
    Binding, Change, Login, Outcome, Release, Stored, fork_is_settled,
    workers::{Epoch, Fit, Seen, Workers},
};

fn release(version: &str) -> Release {
    Release {
        version: Some(version.into()),
        digest: Some("digest".into()),
        behavior: None,
    }
}

fn stored() -> Stored {
    Stored {
        revision: 5,
        binding: Binding {
            agent_no: 1,
            release: release("1"),
            auth_generation: Some(4),
            execution: None,
            cwd: "/work".into(),
            native_id: None,
            colocated_failure: None,
            colocated_request: None,
            cleared_natives: None,
            reload_rollback: None,
            auth_recovery: None,
            update_when_idle: None,
            mcp: None,
        },
    }
}

fn reload(login: i64) -> Change<'static> {
    Change::Reload {
        release: release("2"),
        login: Login::Generation(Some(login)),
        rollback: None,
    }
}

#[test]
fn a_reported_native_id_makes_a_prepared_operation_stale() {
    let read = stored();
    let reported = read.reported("native").unwrap();
    assert_eq!(reported.revision, read.revision + 1);
    // The same report again changes nothing, so it makes nothing stale.
    assert_eq!(reported.reported("native"), None);

    let stale = reported.operation(read.revision, reload(4));
    assert_eq!(stale, Outcome::Stale);
    // Prepared anew, it has both.
    let Outcome::Changed(next) = reported.operation(reported.revision, reload(4)) else {
        panic!("the operation read the current binding");
    };
    assert_eq!(next.revision, reported.revision + 1);
    assert_eq!(next.binding.native_id.as_deref(), Some("native"));
    assert_eq!(next.binding.release, release("2"));
    let refused = reported.operation(reported.revision, reload(3));
    assert_eq!(refused, Outcome::Refused);
}

#[test]
fn a_cleared_worker_gets_nothing_until_an_admitted_prompt_replaces_it() {
    let mut workers = Workers::default();
    assert_eq!(workers.connected("one", Fit::Yes), Seen::Current);
    workers.clear();
    assert_eq!(workers.current(), None);
    // However often the Machine reports it, and whether or not its launch fits.
    for fit in [Fit::Yes, Fit::No, Fit::Untold] {
        let seen = workers.connected("one", fit);
        assert_eq!(seen, Seen::Replaceable);
        assert!(!seen.takes_prompts() && !seen.output_counts());
        assert!(!seen.replaced_by(false));
        assert!(seen.replaced_by(true));
        assert_eq!(workers.get("one"), Some(Epoch::Cleared));
    }

    let seen = workers.connected("two", Fit::Yes);
    assert!(seen.takes_prompts() && seen.output_counts());
    assert!(!seen.replaced_by(true));
    assert_eq!(workers.current(), Some("two"));
    // Now it is an epoch that is over, and stays that when the next one is cleared.
    assert_eq!(workers.connected("one", Fit::Yes), Seen::Held);
    workers.clear();
    assert_eq!(workers.connected("one", Fit::Yes), Seen::Held);
    assert_eq!(workers.connected("two", Fit::Yes), Seen::Replaceable);
}

#[test]
fn an_epoch_that_is_over_never_becomes_current_again() {
    let mut workers = Workers::default();
    assert_eq!(workers.connected("one", Fit::No), Seen::Unknown);
    assert_eq!(workers, Workers::default());
    workers.connected("one", Fit::Yes);
    workers.connected("two", Fit::Yes);
    let before = workers.clone();
    let seen = workers.connected("one", Fit::Yes);
    assert_eq!(seen, Seen::Held);
    assert!(!seen.takes_prompts() && !seen.output_counts() && !seen.replaced_by(true));
    assert_eq!(workers, before);
}

#[test]
fn a_known_worker_that_no_longer_fits_gets_nothing() {
    let mut workers = Workers::default();
    workers.connected("one", Fit::Yes);
    assert_eq!(workers.connected("one", Fit::Untold), Seen::Current);
    let seen = workers.connected("one", Fit::No);
    assert_eq!(seen, Seen::Outdated);
    assert!(!seen.takes_prompts() && !seen.output_counts() && !seen.replaced_by(true));
}

#[test]
fn a_fork_destination_keeps_its_binding_in_the_main_store_until_it_is_settled() {
    assert!(fork_is_settled(None));
    for (state, settled) in [
        ("staging", false),
        ("pending", false),
        ("forked", true),
        ("discarded", true),
        ("refused", true),
        ("unknown", false),
    ] {
        let record = json!({ "state": state });
        assert_eq!(fork_is_settled(Some(&record)), settled, "{state}");
    }
    assert!(!fork_is_settled(Some(&json!("no record"))));
}
