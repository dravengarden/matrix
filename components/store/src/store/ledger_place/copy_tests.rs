//! A copy of the ledger with the generation of the move opens no account, also in the
//! file under a running Store.
use std::path::Path;

use super::{
    super::account_controls::{StateChange, ledger::HoldTables},
    choice_tests::{move_out, put_back, start},
    *,
};
use crate::{
    account_controls::AccountState,
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup},
    file_origin::SNAPSHOT_ID,
};

const ACCOUNT: &str = "account";

async fn set(store: &Store, state: AccountState) -> Result<()> {
    let change = StateChange {
        account_id: ACCOUNT,
        owner_user_id: "owner",
        provider_id: "claude-code",
        state,
        reason: "owner",
        until_ms: None,
        expected_revision: None,
        fence: None,
        now_ms: 10,
    };
    store.set_account_state(&change).await?.context("not set")?;
    Ok(())
}

async fn state(store: &Store) -> Result<AccountState> {
    let control = store.account_control(ACCOUNT).await?;
    Ok(control.context("no row")?.state)
}

/// Blocked in the ledger, and a backup from before that.
async fn blocked(dir: &Path) -> (Store, Ledger, PathBuf) {
    let (store, ledger) = start::<HoldTables>(dir).await;
    set(&store, AccountState::Ok).await.unwrap();
    move_out::<HoldTables>(dir, &store, &ledger).await;
    let old = dir.join("old.sqlite3");
    let db = Connection::open(dir.join("home/home.sqlite3")).unwrap();
    db.execute("VACUUM INTO ?", [old.to_str().unwrap()])
        .unwrap();
    let db = Connection::open(&old).unwrap();
    // Any other journal is refused before somebody looks at where the file is from.
    db.pragma_update(None, "journal_mode", "WAL").unwrap();
    db.pragma_update(None, "application_id", SNAPSHOT_ID)
        .unwrap();
    let origin = "CREATE TABLE snapshot_origin(id TEXT NOT NULL, taken_at_ms INTEGER NOT NULL)";
    db.execute_batch(origin).unwrap();
    set(&store, AccountState::Blocked).await.unwrap();
    assert_eq!(state(&store).await.unwrap(), AccountState::Blocked);
    (store, ledger, old)
}

/// Run `then` while no connection that is open already is free for a read.
fn occupied(ledger: &Ledger, readers: usize, then: &mut dyn FnMut()) {
    if readers == 0 {
        return then();
    }
    let next = |db: &Connection| {
        let _file: i64 =
            db.query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))?;
        occupied(ledger, readers - 1, then);
        Ok(())
    };
    ledger.read(next).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_connection_reads_no_copy_in_the_place_of_the_ledger() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger, old) = blocked(dir).await;
    let runtime = tokio::runtime::Handle::current();
    tokio::task::block_in_place(|| {
        // As many as it keeps.
        occupied(&ledger, 16, &mut || {
            put_back(&old, &dir.join("home/home.sqlite3"));
            let read = runtime.block_on(state(&store)).unwrap_err();
            assert!(format!("{read:#}").contains(OLDER_COPY), "{read:#}");
        });
    });
}

/// The file is replaced between the look at the ledger and its opening.
#[tokio::test]
async fn nothing_goes_through_an_open_copy_before_it_is_checked() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger, old) = blocked(dir).await;
    drop((store, ledger));
    let url = format!("sqlite://{}/main.sqlite", dir.display());
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    let home = dir.join("home");
    let located = store.locate_domain::<HoldTables>(Some(home.clone()));
    located.await.unwrap();
    assert_eq!(state(&store).await.unwrap(), AccountState::Blocked);

    put_back(&old, &home.join("home.sqlite3"));
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    let startup = Startup::Restore { epoch_floor: 1 };
    let ledger = Ledger::start(HomeWriter::open(&home, 10, 1 << 20, startup, evidence).unwrap());
    // The first step of `connect_domain`.
    assert!(store.moved.holds.ledger.set(ledger.clone()).is_ok());
    let read = state(&store).await.unwrap_err();
    assert!(format!("{read:#}").contains(OLDER_COPY), "{read:#}");
    let written = set(&store, AccountState::Ok).await.unwrap_err();
    assert!(format!("{written:#}").contains(OLDER_COPY), "{written:#}");
    let connected = store.connect_domain::<HoldTables>(&ledger).await;
    assert!(connected.is_err());
    assert_eq!(store.place_of::<HoldTables>().await, DomainPlace::Lost);
}
