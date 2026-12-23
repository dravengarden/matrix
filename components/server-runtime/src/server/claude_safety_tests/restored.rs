//! After a restore from a backup no message goes to Claude until the owner
//! releases the account.

use std::time::Duration;

use super::Controller as _;
use super::hub::HubController;
use super::machine::Machine;
use crate::file_origin::DataFile;
use crate::server::provider_accounts::controls;

/// Longer than two passes of the account controls.
const PASSES_OVER: Duration = Duration::from_secs(8);

#[tokio::test]
async fn a_restore_sends_nothing_until_the_owner_releases_the_account() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    let sessions = ["claude-1", "claude-2"];
    for session in sessions {
        controller.add_session(session).await;
    }
    let state = controller.state();
    let on = "schema = 1\n[accounts]\nhold_after_restore = true\n";
    let on = crate::config::check_text(crate::config::Scope::Service, on, None);
    state.service_config.reload(&on).unwrap();
    for session in sessions {
        controller.submit(session, "first", "first").await;
    }
    tokio::time::sleep(PASSES_OVER).await;
    assert!(
        machine.delivered().is_empty(),
        "sent before the Home opened"
    );

    let store = controller.store();
    store.origins().suppose(DataFile::Main, Some(1));
    store.origins().suppose(DataFile::Ledger, None);
    controls::files_observed(&state.accounts);
    tokio::time::sleep(PASSES_OVER).await;
    controller.sign_in_again().await;
    tokio::time::sleep(PASSES_OVER).await;
    assert!(machine.delivered().is_empty(), "sent while held");
    assert!(machine.asked_to_start().is_empty());

    controller.release_account().await;
    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    let mut sent: Vec<_> = machine.settled().await;
    sent.sort_by(|a, b| a.session.cmp(&b.session));
    let sent: Vec<_> = sent.iter().map(|sent| &*sent.session).collect();
    assert_eq!(sent, sessions);
}
