//! The last look in front of the write, for more than one start of a session on
//! the same connection. All of them have the same key.
use super::*;
use crate::core::{Hub, SessionRegistration};
use crate::remote_runtime::account_gate::{Admission, Step};
use crate::remote_runtime::{acknowledge_pending_ensure_from_snapshot, insert_pending, tests};
use std::sync::atomic::{AtomicBool, AtomicUsize};

const KEY: &str = "ensure:named";

struct Account {
    runtime: Arc<RemoteRuntime>,
    held: Arc<AtomicBool>,
    /// Starts taken from the account, and starts the brake was told of.
    taken: Arc<AtomicUsize>,
    told: Arc<AtomicUsize>,
}

fn account() -> (Account, StartSession) {
    let hub = Hub::new();
    let id: crate::provider_account::ProviderAccountId =
        uuid::Uuid::new_v4().to_string().try_into().unwrap();
    hub.create_session(SessionRegistration {
        id: "named".into(),
        provider: "claude-code".into(),
        provider_version: "1".into(),
        provider_generation_digest: "sha256:provider".into(),
        provider_account_id: id.clone(),
        provider_auth_generation: Some(1),
        provider_behavior: None,
        machine_id: "hawk".into(),
        workspace_id: None,
        workspace_name: None,
        workspace_source_path: None,
        execution_binding: None,
        cwd: "/tmp".into(),
        title: "test".into(),
        origin: crate::model::SessionOrigin::Web,
        system: false,
        owner_user_id: Some("owner".into()),
        owner_username: None,
    });
    let runtime = RemoteRuntime::for_test(hub, Vec::new());
    let (held, taken, told) = (Arc::default(), Arc::default(), Arc::default());
    let account = Account {
        runtime,
        held: Arc::clone(&held),
        taken: Arc::clone(&taken),
        told: Arc::clone(&told),
    };
    let gate = move |_: &_, take: bool| {
        if held.load(Ordering::SeqCst) {
            return Admission::Held;
        }
        taken.fetch_add(usize::from(take), Ordering::SeqCst);
        Admission::Open
    };
    let runtime = &account.runtime;
    runtime.set_account_gate(Arc::new(gate), Arc::new(|_| None));
    runtime.set_start_brake(Arc::new(move |_, step| {
        told.fetch_add(usize::from(matches!(step, Step::Goes)), Ordering::SeqCst);
        false
    }));
    let mut session = tests::snapshot("named").launch.unwrap();
    session.provider_account_id = id;
    session.adopt_only = false;
    (account, session)
}

impl Account {
    fn queue(&self, session: &StartSession) {
        let session = session.clone();
        let command = CoreCommand::EnsureSession { session };
        insert_pending(&self.runtime.shared, KEY.into(), command);
    }

    /// Whether what is pending may be written now.
    fn goes(&self) -> bool {
        let shared = &self.runtime.shared;
        let (version, command) = {
            let pending = shared.pending.lock();
            (
                pending.version(KEY).unwrap(),
                pending.get(KEY).unwrap().clone(),
            )
        };
        reserve_for_write(shared, Some((KEY, version)), &command)
    }

    fn settle(&self, session: &StartSession) {
        let mut worker = tests::snapshot("named");
        worker.launch = Some(session.clone());
        acknowledge_pending_ensure_from_snapshot(&self.runtime.shared, &worker);
        assert!(self.runtime.pending_for_test().is_empty(), "it is settled");
    }

    fn counted(&self) -> (usize, usize) {
        let read = |count: &AtomicUsize| count.load(Ordering::SeqCst);
        (read(&self.taken), read(&self.told))
    }
}

#[tokio::test]
async fn a_start_after_a_settled_one_is_judged_and_counted() {
    let (account, session) = account();
    account.queue(&session);
    assert!(account.goes());
    assert_eq!(account.counted(), (1, 1));
    account.settle(&session);

    account.queue(&session);
    account.held.store(true, Ordering::SeqCst);
    assert!(!account.goes(), "the account is held");
    assert_eq!(account.runtime.pending_for_test().len(), 1, "it waits");
    account.held.store(false, Ordering::SeqCst);
    assert!(account.goes());
    assert_eq!(account.counted(), (2, 2));
}

/// Nothing tells whether the Machine has it, so it is only settled.
#[tokio::test]
async fn an_unsettled_start_is_counted_once() {
    let (account, session) = account();
    account.queue(&session);
    assert!(account.goes());
    account.held.store(true, Ordering::SeqCst);
    assert!(account.goes(), "the same one again");
    // Asked for once more before an answer came.
    account.queue(&session);
    assert!(account.goes());
    assert_eq!(account.counted(), (1, 1));
}

/// A declaration starts nothing, so the start in its place is the first one.
#[tokio::test]
async fn a_start_in_place_of_a_declaration_is_judged_and_counted() {
    let (account, session) = account();
    let mut declared = session.clone();
    declared.adopt_only = true;
    account.queue(&declared);
    assert!(account.goes());
    assert_eq!(account.counted(), (0, 0));

    account.queue(&session);
    account.held.store(true, Ordering::SeqCst);
    assert!(!account.goes(), "the account is held");
    account.held.store(false, Ordering::SeqCst);
    assert!(account.goes());
    assert_eq!(account.counted(), (1, 1));
}
