//! Prompts of a named account, which is held from the last look to the end of the write.
use super::super::super::custody::tests::package;
use super::super::super::native_admission::tests::{OWNER, fixture_store, meta, persist};
use super::*;
use crate::{
    account_controls::AccountState,
    provider_service::ProviderAuthService,
    store::{
        Store,
        account_controls::{Changing, Raise},
        provider_accounts::{
            Change, Mutation, MutationResult,
            portable::{PortableCall, Use},
        },
    },
};
use tokio::io::AsyncReadExt as _;

const S: &str = "s-codex";

struct Named {
    runtime: Arc<RemoteRuntime>,
    store: Store,
    auth: Arc<ProviderAuthService>,
    account: ProviderAccountId,
    _root: tempfile::TempDir,
}

async fn change(store: &Store, id: &str, expected_revision: i64, change: Change) {
    let mutation = Mutation {
        expected_revision,
        change,
    };
    let done = store.mutate_provider_accounts(OWNER, id, &mutation).await;
    assert!(matches!(done.unwrap(), MutationResult::Applied(_)));
}

impl Named {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let store = fixture_store(root.path()).await;
        let create = Mutation {
            expected_revision: 0,
            change: Change::Create {
                provider_id: "codex".into(),
                label: "fixture".into(),
            },
        };
        let created = store.mutate_provider_accounts(OWNER, "create", &create);
        let MutationResult::Applied(created) = created.await.unwrap() else {
            panic!("create");
        };
        let account = created.account_id;
        let machine = "INSERT INTO machines(id,display_name,connection_mode,platform,architecture,status) VALUES ('host-a','host-a','outbound_wss','linux','x86_64','offline')";
        store.execute_for_test(machine).await.unwrap();
        let mut session = meta("codex", &account, 1);
        session.machine_id = "host-a".into();
        persist(&store, &session).await.unwrap();
        let auth = Arc::new(ProviderAuthService::open(&root.path().join("auth")).unwrap());
        let package = package(include_str!("../../../../plugins/codex/provider.json"));
        let bundle = crate::machine_protocol::PortableCredentialBundle {
            portable_schema: "codex-auth-v1".into(),
            method_id: "api-key".into(),
            values: std::collections::BTreeMap::from([("api_key".into(), "Zm9yLXRlc3Rz".into())]),
        };
        (auth.account(&account).unwrap())
            .commit_shared(&[package], &bundle, None, "codex", Some(0))
            .unwrap();
        let mut worker = super::super::super::tests::snapshot(S);
        let launch = worker.launch.as_mut().unwrap();
        launch.provider_account_id = account.clone();
        launch.provider_auth_generation = Some(1);
        let mut runtime = RemoteRuntime::for_test(Hub::new(), vec![worker]);
        let shared = Arc::get_mut(&mut Arc::get_mut(&mut runtime).unwrap().shared).unwrap();
        shared.provider_auth = Some(Arc::clone(&auth));
        *shared.native_store.lock() = Some(("host-a".into(), store.clone()));
        runtime.connect_for_test();
        let protocol = crate::runtime_wire::PROTOCOL_VERSION;
        runtime.shared.protocol.store(protocol, Ordering::Release);
        Self {
            runtime,
            store,
            auth,
            account,
            _root: root,
        }
    }

    fn prompt(&self, id: &str) -> Handoff {
        Handoff {
            account: self.account.clone(),
            credential: Some(Credential {
                owner_user: OWNER.into(),
                auth_generation: 1,
            }),
            ..prompt(S, id)
        }
    }

    fn off(&self) -> Change {
        Change::SetEnabled {
            id: self.account.clone(),
            enabled: false,
        }
    }
}

fn closed_gate(why: &'static str) -> FinalGate {
    Box::new(move || panic!("{why} reached the gate"))
}

const UNUSABLE: Outcome = Outcome::NotWritten(NotWritten::Worker(super::UNUSABLE));

/// Turning it off starts at the last look, and the Machine takes only a few bytes.
#[tokio::test]
async fn nobody_turns_the_account_off_between_the_last_look_and_the_end_of_the_write() {
    let it = Named::new().await;
    let mut line = Attached::new(&it.runtime.shared);
    let (tell, mut told) = mpsc::unbounded_channel();
    let (store, off) = (it.store.clone(), it.off());
    let gate = Box::new(move || {
        let turned_off = tokio::spawn(async move { change(&store, "off", 1, off).await });
        tell.send(turned_off).unwrap();
        Ok(())
    });
    let awaiting = it.runtime.hand_off(it.prompt("held"), gate);
    let taken = line.next().await.unwrap();
    let (mut writer, machine) = tokio::io::duplex(16);
    let mut writing = Box::pin(write(&it.runtime.shared, &mut writer, taken));
    let wait = Duration::from_millis(300);
    assert!(tokio::time::timeout(wait, &mut writing).await.is_err());
    let mut turned_off = told.try_recv().unwrap();
    let early = tokio::time::timeout(Duration::from_millis(1), &mut turned_off).await;
    assert!(early.is_err(), "it was turned off during the write");
    // The connection is lost inside the write, and that frees the account.
    drop(machine);
    assert!(writing.await.is_err());
    turned_off.await.unwrap();
    drop(line);
    assert_eq!(awaiting.outcome().await.outcome, Outcome::Unknown);
    let gate = closed_gate("an account that is off");
    let (wire, outcome) = written(&it.runtime, it.prompt("off"), gate).await;
    assert!(wire.is_empty());
    assert_eq!(outcome, UNUSABLE);
}

/// The Machine stays connected and reads nothing more.
#[tokio::test]
async fn a_machine_that_stops_reading_stops_no_change() {
    let it = Named::new().await;
    let mut line = Attached::new(&it.runtime.shared);
    let awaiting = it.runtime.hand_off(it.prompt("stuck"), open_gate());
    let taken = line.next().await.unwrap();
    let (mut writer, mut machine) = tokio::io::duplex(16);
    let changes = async {
        while it.runtime.shared.handoff.live.lock().open.is_empty() {
            tokio::task::yield_now().await;
        }
        let create = Mutation {
            expected_revision: 0,
            change: Change::Create {
                provider_id: "codex".into(),
                label: "another".into(),
            },
        };
        let other = (it.store).mutate_provider_accounts("another-owner", "create", &create);
        let other = tokio::time::timeout(Duration::from_millis(900), other).await;
        assert!(matches!(other, Ok(Ok(MutationResult::Applied(_)))));
        change(&it.store, "off", 1, it.off()).await;
    };
    let writing = write(&it.runtime.shared, &mut writer, taken);
    let both = async { tokio::join!(writing, changes) };
    let (wrote, ()) = tokio::time::timeout(Duration::from_secs(5), both)
        .await
        .unwrap();
    assert!(wrote.is_err(), "the connection has to end");
    drop((line, writer));
    assert_eq!(awaiting.outcome().await.outcome, Outcome::Unknown);
    let mut wire = Vec::new();
    machine.read_to_end(&mut wire).await.unwrap();
    assert_eq!(wire.len(), 16, "nothing followed");
}

/// The gate waits for something that takes long, and nothing was written so far.
#[tokio::test]
async fn a_gate_that_blocks_stops_no_change() {
    let it = Named::new().await;
    let mut line = Attached::new(&it.runtime.shared);
    let (asked, mut was_asked) = mpsc::unbounded_channel();
    let (agree, agreed) = std::sync::mpsc::channel::<()>();
    let gate = Box::new(move || {
        asked.send(()).unwrap();
        let _ = agreed.recv_timeout(Duration::from_secs(10));
        Ok(())
    });
    let awaiting = it.runtime.hand_off(it.prompt("blocked"), gate);
    let taken = line.next().await.unwrap();
    let mut wire = Vec::new();
    let off = async {
        was_asked.recv().await.unwrap();
        let start = Instant::now();
        change(&it.store, "off", 1, it.off()).await;
        let took = start.elapsed();
        assert!(took < Duration::from_secs(5), "{took:?}");
    };
    let (wrote, ()) = tokio::join!(write(&it.runtime.shared, &mut wire, taken), off);
    let _ = agree.send(());
    wrote.unwrap();
    assert!(wire.is_empty());
    assert_eq!(awaiting.outcome().await.outcome, UNUSABLE);
}

/// Both are ready at the same moment: the yes of the gate, and the end of the second that
/// a change waits.
#[tokio::test]
async fn a_gate_that_agrees_when_a_change_is_overdue_begins_no_write() {
    let it = Named::new().await;
    let mut line = Attached::new(&it.runtime.shared);
    let (turned_off, mut was_turned_off) = mpsc::unbounded_channel();
    let (asked, mut was_asked) = mpsc::unbounded_channel();
    let (agree, agreed) = std::sync::mpsc::channel::<()>();
    let gate = Box::new(move || {
        asked.send(()).unwrap();
        agreed.recv_timeout(Duration::from_secs(10)).unwrap();
        Ok(())
    });
    let awaiting = it.runtime.hand_off(it.prompt("agreed-overdue"), gate);
    let taken = line.next().await.unwrap();
    let mut wire = Vec::new();
    let off = async {
        was_asked.recv().await.unwrap();
        let (store, off) = (it.store.clone(), it.off());
        let off = tokio::spawn(async move { change(&store, "off", 1, off).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        agree.send(()).unwrap();
        // The connection is on the same thread and sees both only afterwards.
        std::thread::sleep(Duration::from_millis(1100));
        turned_off.send(off).unwrap();
    };
    let (wrote, ()) = tokio::join!(write(&it.runtime.shared, &mut wire, taken), off);
    wrote.unwrap();
    assert!(wire.is_empty());
    assert_eq!(awaiting.outcome().await.outcome, UNUSABLE);
    was_turned_off.try_recv().unwrap().await.unwrap();
}

/// The gate has said yes, and the Machine takes nothing at first. After its first byte
/// a hold comes too late.
#[tokio::test]
async fn a_hold_stops_the_prompt_until_the_machine_took_a_byte() {
    let it = Named::new().await;
    for (first, still_being_made) in [(0, false), (0, true), (1, false)] {
        let mut line = Attached::new(&it.runtime.shared);
        let id = format!("hold-{first}-{still_being_made}");
        let awaiting = it.runtime.hand_off(it.prompt(&id), open_gate());
        let taken = line.next().await.unwrap();
        let (mut writer, mut was_asked) = Shut::new(first);
        let open = Arc::clone(&writer.open);
        let holds = async {
            let waker = was_asked.recv().await.unwrap();
            let raise = Raise {
                account_id: &id,
                owner_user_id: OWNER,
                provider_id: "claude-code",
                state: (AccountState::VerificationRequired, "fixture", None),
                stop_units: false,
                machines: &[],
                now_ms: 1,
            };
            assert!(it.store.raise_account_state(&raise).await.unwrap());
            let held = still_being_made.then(|| it.store.changing_admission());
            open.store(true, Ordering::Release);
            waker.wake();
            held
        };
        let writing = write(&it.runtime.shared, &mut writer, taken);
        let (wrote, _held) = tokio::join!(writing, holds);
        wrote.unwrap();
        drop(line);
        let outcome = awaiting.outcome().await.outcome;
        if first == 0 {
            assert_eq!(writer.took, 0, "{id}");
            let changed = NotWritten::Worker(ADMISSION_CHANGED);
            assert_eq!(outcome, Outcome::NotWritten(changed), "{id}");
        } else {
            assert!(writer.took > first, "{id}");
            assert_eq!(outcome, Outcome::Unknown, "its connection ended");
        }
    }
}

/// Of whatever account: today none of those that are handed over can be held.
#[tokio::test]
async fn a_hold_that_is_raised_during_the_gate_stops_the_prompt() {
    let it = Named::new().await;
    let store = it.store.clone();
    let gate = Box::new(move || {
        let raise = Raise {
            account_id: "held",
            owner_user_id: OWNER,
            provider_id: "claude-code",
            state: (AccountState::VerificationRequired, "fixture", None),
            stop_units: false,
            machines: &[],
            now_ms: 1,
        };
        let raised = tokio::runtime::Handle::current().block_on(store.raise_account_state(&raise));
        assert!(raised.unwrap());
        Ok(())
    });
    let (wire, outcome) = written(&it.runtime, it.prompt("hold"), gate).await;
    assert!(wire.is_empty());
    let changed = NotWritten::Worker(ADMISSION_CHANGED);
    assert_eq!(outcome, Outcome::NotWritten(changed));
    let (wire, _) = written(&it.runtime, it.prompt("after-the-hold"), open_gate()).await;
    let sent = next_prompt(&mut wire.as_slice()).await;
    assert_eq!(sent.as_deref(), Some("after-the-hold"));
}

/// Pauses an account when the gate has said yes and gives up what it held.
struct PausesAfterwards(Store, mpsc::UnboundedSender<Changing>);

impl Drop for PausesAfterwards {
    fn drop(&mut self) {
        self.1.send(self.0.changing_admission()).unwrap();
    }
}

/// The admission keeps its pauses in memory. One may be over or still being made.
#[tokio::test]
async fn a_pause_after_the_yes_of_the_gate_begins_no_write() {
    let it = Named::new().await;
    for still_being_made in [true, false] {
        let (tell, mut told) = mpsc::unbounded_channel();
        let afterwards = PausesAfterwards(it.store.clone(), tell);
        let gate = Box::new(move || {
            let _afterwards = afterwards;
            Ok(())
        });
        let mut line = Attached::new(&it.runtime.shared);
        let id = format!("paused-{still_being_made}");
        let awaiting = it.runtime.hand_off(it.prompt(&id), gate);
        let taken = line.next().await.unwrap();
        let mut wire = Vec::new();
        let mut writing = Box::pin(write(&it.runtime.shared, &mut wire, taken));
        let pause = tokio::select! {
            biased;
            pause = told.recv() => pause.unwrap(),
            _ = &mut writing => panic!("the pause came after the write"),
        };
        let pause = still_being_made.then_some(pause);
        writing.await.unwrap();
        drop(pause);
        assert!(wire.is_empty());
        let changed = NotWritten::Worker(ADMISSION_CHANGED);
        assert_eq!(
            awaiting.outcome().await.outcome,
            Outcome::NotWritten(changed)
        );
    }
}

/// The key goes while the gate is asked.
#[tokio::test]
async fn a_key_that_goes_during_the_gate_stops_the_prompt() {
    let it = Named::new().await;
    let account = it.auth.account(&it.account).unwrap();
    let gate = Box::new(move || {
        account.logout("codex").unwrap();
        Ok(())
    });
    let (wire, outcome) = written(&it.runtime, it.prompt("key-gone"), gate).await;
    assert!(wire.is_empty());
    assert_eq!(outcome, UNUSABLE);
}

/// The key goes while the write still waits for the lock of the accounts.
#[tokio::test]
async fn a_key_that_goes_while_the_account_is_waited_for_stops_the_prompt() {
    let it = Named::new().await;
    let mut line = Attached::new(&it.runtime.shared);
    let gate = closed_gate("a missing key");
    let awaiting = it.runtime.hand_off(it.prompt("keyless"), gate);
    let taken = line.next().await.unwrap();
    let mut wire = Vec::new();
    let mut writing = Box::pin(write(&it.runtime.shared, &mut wire, taken));
    let (early, account) = (&mut writing, it.auth.account(&it.account).unwrap());
    let other = move || async move {
        let waits = tokio::time::timeout(Duration::from_millis(100), early);
        assert!(waits.await.is_err());
        account.logout("codex").map(drop)
    };
    let (usage, call) = (Use::Commit, PortableCall::Vault);
    (it.store)
        .with_portable_account(OWNER, &it.account, usage, call, |_| true, other)
        .await
        .unwrap();
    writing.await.unwrap();
    assert!(wire.is_empty());
    assert_eq!(awaiting.outcome().await.outcome, UNUSABLE);
}

#[tokio::test]
async fn a_named_prompt_needs_the_sign_in_of_its_worker() {
    type Breaks = fn(&Named, &mut Handoff);
    let cases: [(&str, Breaks); 6] = [
        ("no-credential", |_, prompt| prompt.credential = None),
        ("newer", |_, prompt| {
            prompt.credential.as_mut().unwrap().auth_generation = 2;
        }),
        ("another-owner", |_, prompt| {
            prompt.credential.as_mut().unwrap().owner_user = "other".into();
        }),
        ("borrowed", |it, _| {
            let mut workers = it.runtime.shared.workers.lock();
            let launch = workers.get_mut(S).unwrap().launch.as_mut().unwrap();
            launch.provider_credential_auth_generation = Some(2);
        }),
        ("no-store", |it, _| {
            *it.runtime.shared.native_store.lock() = None;
        }),
        ("another-machine", |it, _| {
            let store = it.store.clone();
            *it.runtime.shared.native_store.lock() = Some(("host-b".into(), store));
        }),
    ];
    let it = Named::new().await;
    let (wire, outcome) = written(&it.runtime, it.prompt("fits"), open_gate()).await;
    let sent = next_prompt(&mut wire.as_slice()).await;
    assert_eq!(sent.as_deref(), Some("fits"));
    assert_eq!(outcome, Outcome::Unknown, "its connection ended");
    for (id, breaks) in cases {
        let it = Named::new().await;
        let mut prompt = it.prompt(id);
        breaks(&it, &mut prompt);
        let (wire, outcome) = written(&it.runtime, prompt, closed_gate(id)).await;
        assert!(wire.is_empty(), "{id}");
        assert!(is_unwritten(&outcome), "{id}: {outcome:?}");
    }
}
