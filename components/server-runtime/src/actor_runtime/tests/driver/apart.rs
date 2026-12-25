//! Sessions, the other Rust actors and Packs are delivered to apart.
use super::*;
use crate::actor_ledger::{Connection, CoreMessage, CoreSent};
use tokio::task::JoinHandle;

/// Does not answer a message that says `hang` while it is told to hang.
struct Stuck {
    hangs: AtomicBool,
    go_on: Notify,
    /// The actors that hang now, and the most there ever were.
    held: Mutex<(Vec<String>, usize)>,
    panics: AtomicUsize,
}

impl ActorPackExecutor for Stuck {
    async fn execute(
        &self,
        instance: &PoolInstance,
        snapshot: &ActorSnapshot,
        op: &str,
        input: &Value,
    ) -> Result<Value> {
        if input["payload"] == "panic" {
            self.panics.fetch_add(1, Ordering::SeqCst);
            panic!("a bug in the executor");
        }
        if input["payload"] == "hang" && self.hangs.load(Ordering::SeqCst) {
            let go_on = self.go_on.notified();
            {
                let mut held = self.held.lock();
                held.0.push(snapshot.actor_id.clone());
                held.1 = held.1.max(held.0.len());
            }
            go_on.await;
            self.held.lock().0.retain(|one| *one != snapshot.actor_id);
        }
        Scripted(mailbox)
            .execute(instance, snapshot, op, input)
            .await
    }
}

type Home = ActorRuntimeHost<Backend, Stuck>;

/// Keeps what it hears.
struct Inbox<const SESSION: bool>;

impl<const SESSION: bool> RustActor for Inbox<SESSION> {
    const COMPONENT: &'static str = if SESSION { "session" } else { "calls" };
    const PREFIX: &'static str = if SESSION { "session:" } else { "call:" };
    type State = Vec<Value>;
    type Command = ();
    type Facts = ();
    type Reply = ();

    fn facts(&self, _: &Connection, _: ActorCall<'_>, _: &ActorInput<()>) -> Result<()> {
        Ok(())
    }

    fn apply(
        &self,
        _: ActorCall<'_>,
        state: Option<Vec<Value>>,
        input: ActorInput<()>,
        (): (),
    ) -> Result<Decision<Vec<Value>, ()>> {
        let mut heard = state.unwrap_or_default();
        if let ActorInput::Delivered(Delivered::Message { payload, .. }) = input {
            heard.push(payload);
        }
        Ok(Decision::change(heard, ()))
    }
}

async fn home(path: &Path, hangs: bool) -> Result<Arc<Home>> {
    let writer = HomeWriter::open(path, 10, 1024, Startup::Live, EMPTY)?;
    let admission = TurnAdmission::new(
        "example.com",
        "https://example.com",
        vec![fixtures::owner_key()],
        NetmapFloorState::default(),
        |_| Ok(()),
    )?;
    let stuck = Stuck {
        hangs: AtomicBool::new(hangs),
        go_on: Notify::new(),
        held: Mutex::default(),
        panics: AtomicUsize::new(0),
    };
    let host = Home::new(writer, admission, Backend(Arc::default()), 128, stuck)
        .with_rust_actor(Inbox::<true>)
        .with_rust_actor(Inbox::<false>);
    let publish = |part: &[u8]| -> Result<String> { Ok(host.cas().stage(part)?.digest().into()) };
    host.swap_generation(PoolGenerationSpec {
        generation_id: crate::digest::hex_sha256(b"pack"),
        bundle_cas_digest: publish(b"bundle")?,
        skills_manifest_cas_digest: publish(b"skills")?,
        mcp_bindings_cas_digest: publish(b"mcp")?,
        memory_mb: 64,
        drain_timeout: Duration::from_secs(1),
        preflight_timeout: Duration::from_secs(1),
        extra_args: vec![],
    })
    .await?;
    host.ledger().install_core::<Prompted>()?;
    Ok(Arc::new(host))
}

async fn send(host: &Home, recipient: &str, payloads: &[&str]) -> Result<()> {
    let component = match recipient.split_once(':') {
        Some(("session", _)) => "session",
        Some(("call", _)) => "calls",
        _ => "default",
    };
    let recipient = recipient.to_owned();
    let payloads: Vec<_> = payloads
        .iter()
        .map(|payload| json!(payload).to_string())
        .collect();
    host.ledger()
        .core::<Prompted, _>(WriteClass::Control, move |tx| {
            for payload in &payloads {
                let sent = tx.send(&CoreMessage {
                    owner_scope: AUTH.owner_scope,
                    component,
                    recipient: &recipient,
                    payload: payload.as_bytes(),
                })?;
                assert_eq!(sent, CoreSent::Queued);
            }
            Ok(())
        })
        .await
}

fn heard(host: &Home, actor: &str) -> Vec<String> {
    let state = host.actor_state(actor, AUTH.owner_scope).unwrap();
    let all = state.unwrap_or_default().as_array().cloned();
    let text = |one: &Value| {
        let payload = one.get("payload").unwrap_or(one);
        payload.as_str().unwrap().to_owned()
    };
    all.unwrap_or_default().iter().map(text).collect()
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..1_000 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never: {what}");
}

fn drive(host: &Arc<Home>) -> (watch::Sender<bool>, JoinHandle<()>) {
    let (stop, stopped) = watch::channel(false);
    (stop, tokio::spawn(host.clone().run_driver(stopped)))
}

fn held(host: &Home) -> usize {
    host.executor.held.lock().0.len()
}

const PLACES: usize = super::super::super::driver::PLACES;

/// More Packs hang than there are places. What waits for them survives the end
/// of the process, and arrives once.
#[tokio::test]
async fn packs_that_hang_delay_no_rust_actor() -> Result<()> {
    let dir = tempdir()?;
    let host = home(dir.path(), true).await?;
    let packs: Vec<_> = (0..PLACES + 4).map(|n| format!("pack-{n}")).collect();
    for pack in &packs {
        send(&host, pack, &["hang", "after"]).await?;
    }
    let (_stop, driver) = drive(&host);
    until("the Packs hang", || held(&host) == PLACES).await;
    // They answer nothing from here to the end of this process.
    for (nth, text) in ["a", "b", "c"].into_iter().enumerate() {
        for actor in ["session:one", "session:two", "call:one"] {
            send(&host, actor, &[text]).await?;
        }
        until("Rust actors go on", || {
            let all = ["session:one", "session:two", "call:one"];
            all.iter().all(|actor| heard(&host, actor).len() == nth + 1)
        })
        .await;
    }
    assert_eq!(host.executor.held.lock().1, PLACES);
    driver.abort();
    assert!(driver.await.unwrap_err().is_cancelled());
    let pending = host.diagnostics()?.deliveries.pending;
    assert_eq!(pending, 2 * i64::try_from(packs.len())?);
    drop(host);

    // Aborting the driver does not join a blocking look that still owns a
    // ledger handle. Model process exit by waiting for the writer's lease.
    let lease = std::fs::File::open(dir.path())?;
    until("the old writer releases the Home", || {
        match lease.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(error) => panic!("cannot lock the Home: {error}"),
        }
    })
    .await;
    lease.unlock()?;
    let host = home(dir.path(), false).await?;
    let (stop, driver) = drive(&host);
    until("the queue is empty", || {
        host.diagnostics().unwrap().deliveries.pending == 0
    })
    .await;
    stop.send_replace(true);
    driver.await?;
    for pack in &packs {
        assert_eq!(heard(&host, pack), ["hang", "after"]);
    }
    for actor in ["session:one", "session:two", "call:one"] {
        assert_eq!(heard(&host, actor), ["a", "b", "c"]);
    }
    assert_eq!(host.diagnostics()?.deliveries.parked, 0);
    host.shutdown().await?;
    Ok(())
}

/// An entry whose actor hangs is not taken again, and the places beside it work.
#[tokio::test]
async fn one_pack_that_hangs_or_panics_holds_up_itself_only() -> Result<()> {
    let dir = tempdir()?;
    let host = home(dir.path(), true).await?;
    let (stop, driver) = drive(&host);
    send(&host, "stuck", &["hang", "after"]).await?;
    send(&host, "broken", &["panic"]).await?;
    until("the Pack hangs", || held(&host) == 1).await;
    for n in 0..2 * PLACES {
        send(&host, &format!("pack-{n}"), &["1", "2"]).await?;
    }
    send(&host, "session:one", &["a"]).await?;
    until("the others go on", || {
        heard(&host, "session:one") == ["a"]
            && (0..2 * PLACES).all(|n| heard(&host, &format!("pack-{n}")) == ["1", "2"])
    })
    .await;
    assert_eq!(heard(&host, "stuck"), [""; 0]);
    // Its entry is still due, and was taken once. A panic in the executor would
    // not show that: it counts as a failure of the entry.
    assert_eq!(host.executor.held.lock().1, 1);
    let failed = "SELECT attempts FROM deliveries WHERE recipient='broken'";
    let attempts = || {
        let count = |db: &Connection| Ok(db.query_row(failed, [], |r| r.get::<_, i64>(0))?);
        usize::try_from(host.ledger.read(count).unwrap()).unwrap()
    };
    // A slow host has tried it again by now.
    until("each panic counts once", || {
        let panics = host.executor.panics.load(Ordering::SeqCst);
        panics > 0 && attempts() == panics
    })
    .await;
    host.executor.go_on.notify_waiters();
    until("it goes on too", || {
        heard(&host, "stuck") == ["hang", "after"]
    })
    .await;
    stop.send_replace(true);
    driver.await?;
    host.shutdown().await?;
    Ok(())
}

const ACTORS: [&str; 3] = ["session:one", "call:one", "pack"];

#[tokio::test]
async fn crash_while_delivering_child() -> Result<()> {
    let Some(path) = std::env::var_os("MATRIX_ACTOR_TEST_HOME") else {
        return Ok(());
    };
    let host = home(Path::new(&path), true).await?;
    send(&host, "stuck", &["hang"]).await?;
    for actor in ACTORS {
        send(&host, actor, &["1", "2", "3"]).await?;
    }
    let (_stop, driver) = drive(&host);
    tokio::time::timeout(Duration::from_secs(20), driver).await??;
    panic!("injection missed")
}

#[tokio::test]
async fn a_crash_while_delivering_loses_and_repeats_nothing() -> Result<()> {
    for point in [CrashPoint::BeforeCommit, CrashPoint::AfterCommit] {
        let dir = tempdir()?;
        let status = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "actor_runtime::tests::driver::apart::crash_while_delivering_child",
            ])
            .env("MATRIX_ACTOR_TEST_HOME", dir.path())
            .env("MATRIX_ACTOR_TEST_POINT", format!("{point:?}"))
            .status()?;
        assert_eq!(status.code(), Some(73), "{point:?}");
        let host = home(dir.path(), false).await?;
        let (stop, driver) = drive(&host);
        until("the queue is empty", || {
            host.diagnostics().unwrap().deliveries.pending == 0
        })
        .await;
        stop.send_replace(true);
        driver.await?;
        for actor in ACTORS {
            assert_eq!(heard(&host, actor), ["1", "2", "3"], "{point:?} {actor}");
        }
        assert_eq!(heard(&host, "stuck"), ["hang"]);
        host.shutdown().await?;
    }
    Ok(())
}
