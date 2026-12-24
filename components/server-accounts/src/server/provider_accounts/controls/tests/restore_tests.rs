//! The hold of every Claude account after a restore, at the gates.
use super::*;
use crate::account_controls::claude_hold::{self, ClaudeRefusal};
use crate::file_origin::DataFile;

/// A Controller that starts on `store` with the switch on, before its Home is
/// open.
async fn start(fake: &Arc<Fake>, store: &Store) -> Controls {
    fake.hold_after_restore.store(true, Ordering::Relaxed);
    let controls = Controls::new(fake.clone(), store.clone(), Arc::default());
    controls.tick().await;
    controls
}

async fn open_home(controls: &Controls) {
    let observed = &controls.cache.restore;
    observed.home_opened();
    controls.tick().await;
}

fn claude(fake: &Fake) -> SessionMeta {
    for (meta, _) in fake.sessions.lock().values_mut() {
        meta.provider = "claude-code".into();
    }
    meta(fake, "s1")
}

/// Every gate a command to a live or a new worker passes.
async fn closed(controls: &Controls, meta: &SessionMeta) -> bool {
    let gates = [
        controls.refusal(meta).is_some(),
        controls.parked_reason(meta).is_some(),
        controls.handoff_reason(meta).is_some(),
        controls.revival_gate(meta).is_err(),
        controls.before_dispatch(&meta.id).await.is_err(),
    ];
    assert!(gates.iter().all(|gate| *gate == gates[0]), "{gates:?}");
    gates[0]
}

fn suppose(store: &Store, main: Option<i64>) {
    store.origins().suppose(DataFile::Main, main);
    store.origins().suppose(DataFile::Ledger, None);
}

async fn owner_clears(controls: &Controls) {
    let held = control(controls).await;
    let next = policy::owner_transition(policy::OwnerAction::Clear, held.state);
    let revision = Some(held.revision);
    let next = next.unwrap().unwrap();
    let cleared = controls.enter(&held, next, "owner_clear", None, revision, false);
    cleared.await.unwrap();
}

#[tokio::test]
async fn a_restore_holds_until_the_owner_clears_and_nothing_else_ends_it() {
    let (fake, first, _root) = fixture().await;
    let meta = claude(&fake);
    let store = first.store.clone();
    // Nothing is known before the Home is open, so nothing may start.
    let controls = start(&fake, &store).await;
    assert!(closed(&controls, &meta).await);
    suppose(&store, Some(5));
    controls.tick().await;
    assert!(closed(&controls, &meta).await);
    assert!(store.account_controls().await.unwrap().is_empty());
    open_home(&controls).await;
    assert!(closed(&controls, &meta).await);
    assert!(controls.parked_reason(&meta).unwrap().contains("backup"));

    // Not a late refusal of the sign-in and the next one, not a good turn, a
    // year, or another start.
    let held = control(&controls).await;
    assert_eq!(held.reason, claude_hold::RESTORED);
    controls.begin_signal(&meta);
    let refusal = ClaudeRefusal::Login;
    controls.hold_claude(&meta, refusal, Some(4)).await;
    end(&controls, &fake, "s1", "EndTurn").await;
    *fake.clock.lock() = Some(now_ms() + 365 * 86_400_000);
    controls.tick().await;
    assert_eq!(control(&controls).await, held);
    let controls = start(&fake, &store).await;
    open_home(&controls).await;
    assert_eq!(control(&controls).await, held);
    assert!(closed(&controls, &meta).await);

    owner_clears(&controls).await;
    assert!(!closed(&controls, &meta).await);
    let controls = start(&fake, &store).await;
    open_home(&controls).await;
    assert!(
        !closed(&controls, &meta).await,
        "held twice for one restore"
    );
}

#[tokio::test]
async fn without_a_restore_or_the_switch_nothing_is_held() {
    let (fake, first, _root) = fixture().await;
    let meta = claude(&fake);
    // Switched off, as it is by default: not even a restore changes anything.
    suppose(&first.store, Some(5));
    open_home(&first).await;
    assert!(!closed(&first, &meta).await);
    assert!(first.store.account_controls().await.unwrap().is_empty());
    suppose(&first.store, None);
    let controls = start(&fake, &first.store).await;
    open_home(&controls).await;
    assert!(!closed(&controls, &meta).await);
    assert!(controls.store.account_controls().await.unwrap().is_empty());
}

/// The switch does not take an old restore as dealt with: a person has to.
#[tokio::test]
async fn switching_on_holds_for_a_restore_of_long_ago_until_the_owner_clears() {
    let (fake, controls, _root) = fixture().await;
    let meta = claude(&fake);
    suppose(&controls.store, Some(5));
    open_home(&controls).await;
    assert!(!closed(&controls, &meta).await);
    let switch = |on| fake.hold_after_restore.store(on, Ordering::Relaxed);
    switch(true);
    // Closed from the first moment, and held by the next pass.
    assert!(closed(&controls, &meta).await);
    controls.tick().await;
    assert_eq!(control(&controls).await.reason, claude_hold::RESTORED);
    // Switching it off releases nothing.
    switch(false);
    controls.tick().await;
    assert!(closed(&controls, &meta).await);
    owner_clears(&controls).await;
    switch(true);
    controls.tick().await;
    assert!(!closed(&controls, &meta).await);
}

#[tokio::test]
async fn accounts_stay_closed_while_the_hold_cannot_be_stored() {
    let (fake, first, _root) = fixture().await;
    let meta = claude(&fake);
    let store = first.store.clone();
    suppose(&store, Some(5));
    let rename = |from: &str, to: &str| format!("ALTER TABLE {from} RENAME TO {to}");
    let (table, away) = ("provider_account_restores", "away");
    let sql = rename(table, away);
    store.execute_for_test(&sql).await.unwrap();
    let controls = start(&fake, &store).await;
    open_home(&controls).await;
    assert!(closed(&controls, &meta).await);
    // Another Provider goes on.
    let mut other = meta.clone();
    other.provider = "antigravity".into();
    assert!(controls.revival_gate(&other).is_ok());
    let sql = rename(away, table);
    store.execute_for_test(&sql).await.unwrap();
    controls.tick().await;
    assert!(controls.parked_reason(&meta).unwrap().contains("backup"));
}
