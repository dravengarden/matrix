#![allow(clippy::disallowed_methods)]
use actor_contract::EffectClass;
use anyhow::Result;
use pack_host::{Catalog, Directory, Limits, Runtime, Sample};
use serde_json::json;
use std::{collections::BTreeMap, fs, path::Path, time::Duration};

fn input(id: &str) -> Vec<u8> {
    json!({"input_id":id,"now_ms":0,"input":{"tag":"message","payload":"original text"},"state":"opaque"}).to_string().into_bytes()
}

fn samples() -> [Sample; 1] {
    [Sample {
        input: input("probe"),
        answer: br#"{"state":"ready","log":[],"messages":[],"timers":[],"effects":[]}"#.to_vec(),
    }]
}

fn directory(path: &Path, id: &str, version: &str, contract: &str, rights: &[&str]) -> Result<()> {
    fs::create_dir_all(path)?;
    let manifest = json!({"id":id,"version":version,"actors":["demo"],"contract_version":contract,"requested_rights":rights,"settings_schema":"{}","machine_program":format!("{id}.bin")});
    fs::write(path.join("manifest.json"), manifest.to_string())?;
    let source=r#"
        export function turn(input){
            const id=input.input_id;
            if(id==="timeout") while(true){}
            if(id==="long") throw new Error("🦀".repeat(1024));
            if(id==="throw") throw new Error("bad input");
            if(id==="refused") return {refused:true};
            if(id==="large") return {state:"x".repeat(512)};
            const effects=id==="request"?[{effect_id:"e1",kind:"publish",class:"lookup",payload:"data"}]:[];
            const messages=id==="send"?[{actor:"other",input_id:"i1",input:{tag:"message",payload:"ok"}}]:[];
            return {state:id==="probe"?"ready":"VERSION",log:[],messages,timers:[],effects};
        }"#.replace("VERSION",version);
    fs::write(path.join("index.js"), source)?;
    Ok(())
}

async fn install(c: &Catalog, dir: Directory, expected: Option<&str>) -> Result<String> {
    let digest = dir.digest().to_owned();
    let runtime = Runtime::pinned()
        .await?
        .with_rights(BTreeMap::from([("publish".into(), EffectClass::Lookup)]))
        .with_targets(["other".to_owned()].into());
    let limits = Limits {
        bytes: 256,
        deadline: Duration::from_millis(700),
        ..Limits::default()
    };
    c.install(dir, &digest, expected, runtime, limits, &samples())
        .await?;
    Ok(digest)
}

#[tokio::test]
async fn admission_checks_content_contract_and_grants() -> Result<()> {
    let catalog = Catalog::default();
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    directory(path, "third", "one", "2", &[])?;
    assert!(Directory::read(path).is_err());
    directory(path, "third", "one", "1", &["other"])?;
    assert!(
        install(&catalog, Directory::read(path)?, None)
            .await
            .is_err()
    );
    directory(path, "third", "one", "1", &["message:absent"])?;
    let err = install(&catalog, Directory::read(path)?, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("ungranted right message:absent"));
    directory(path, "third", "one", "1", &[])?;
    let approved = Directory::read(path)?;
    let digest = approved.digest().to_owned();
    fs::write(path.join("index.js"), "export function turn(){return null}")?;
    let changed = Directory::read(path)?;
    assert_ne!(digest, changed.digest());
    let err = catalog
        .install(
            changed,
            &digest,
            None,
            Runtime::pinned().await?,
            Limits::default(),
            &samples(),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("unapproved"));
    install(&catalog, approved, None).await?;
    let pin = catalog.pin("third")?;
    let err = pin.turn("demo", &input("send")).await.unwrap_err();
    assert!(err.to_string().contains("messages[0].actor"), "{err}");
    assert!(pin.turn("other", &input("live")).await.is_err());
    assert!(
        pin.turn("demo", &input("request"))
            .await
            .unwrap_err()
            .to_string()
            .contains("no grant")
    );
    Ok(())
}

#[tokio::test]
async fn changes_are_local_and_only_between_turns() -> Result<()> {
    let catalog = Catalog::default();
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    for id in ["first", "second", "third"] {
        directory(path, id, "one", "1", &["publish"])?;
        install(&catalog, Directory::read(path)?, None).await?;
    }
    let other = catalog.pin("first")?;
    let active = catalog.pin("third")?;
    assert_eq!(
        active.manifest().machine_program.as_deref(),
        Some("third.bin")
    );
    let old = active.digest().to_owned();
    let earlier = Directory::read(path)?;
    directory(path, "third", "two", "1", &["publish"])?;

    assert!(catalog.remove("third", &old).is_err());
    assert_eq!(active.turn("demo", &input("first")).await?.state, "one");

    let (changed, answer) = tokio::join!(
        install(&catalog, Directory::read(path)?, Some(&old)),
        async { other.turn("demo", &input("request")).await }
    );
    let new = changed?;
    assert_eq!(active.turn("demo", &input("last")).await?.state, "one");
    drop(active);
    assert_eq!(answer?.effects.len(), 1);
    assert_eq!(
        catalog
            .pin("third")?
            .turn("demo", &input("second"))
            .await?
            .state,
        "two"
    );
    assert!(catalog.remove("third", &old).is_err());
    assert_eq!(install(&catalog, earlier, Some(&new)).await?, old);
    assert_eq!(
        catalog
            .pin("third")?
            .turn("demo", &input("again"))
            .await?
            .state,
        "one"
    );
    assert_eq!(other.turn("demo", &input("live")).await?.state, "one");
    Ok(())
}

// Native fixture only. A proposal's state never settles a durable attempt.
struct Accepted {
    digest: String,
    input: Vec<u8>,
    attempt: Option<&'static str>,
}
impl Accepted {
    fn visible(&self) -> (&str, &[u8]) {
        (self.attempt.unwrap_or("waiting"), &self.input)
    }
}

#[tokio::test]
async fn native_items_remain_visible_without_a_pack() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let catalog = Catalog::default();
    for id in ["first", "second", "third"] {
        let path = dir.path().join(id);
        directory(&path, id, "one", "1", &[])?;
        install(&catalog, Directory::read(&path)?, None).await?;
    }
    let pin = catalog.pin("third")?;
    let digest = pin.digest().to_owned();
    assert_eq!(pin.manifest().machine_program.as_deref(), Some("third.bin"));
    let cases = [
        ("refused", None, "waiting"),
        ("large", Some("delivered"), "delivered"),
        ("timeout", Some("unknown"), "unknown"),
    ];
    let items = cases.map(|(id, attempt, _)| Accepted {
        digest: pin.digest().to_owned(),
        input: input(id),
        attempt,
    });
    for (i, item) in items.iter().enumerate() {
        if i == 2 {
            pin.restart().await?;
        }
        let err = pin.turn("demo", &item.input).await.unwrap_err();
        assert!(
            err.to_string()
                .contains(["refused", "oversized", "timeout"][i]),
            "{err}"
        );
        assert_eq!(item.visible(), (cases[i].2, input(cases[i].0).as_slice()));
    }
    drop(pin);
    catalog.remove("third", &digest)?;
    fs::remove_dir_all(dir.path().join("third"))?;
    assert!(catalog.pin("third").is_err());
    assert_eq!(
        catalog
            .pin("first")?
            .turn("demo", &input("next"))
            .await?
            .state,
        "one"
    );
    for (item, (id, _, state)) in items.iter().zip(cases) {
        assert_eq!(item.digest, digest);
        assert_eq!(item.visible(), (state, input(id).as_slice()));
    }
    Ok(())
}

#[tokio::test]
async fn external_program_uses_only_its_directory() -> Result<()> {
    let catalog = Catalog::default();
    let dir = tempfile::tempdir()?;
    for id in ["a", "b", "c"] {
        let path = dir.path().join(id);
        fs::create_dir(&path)?;
        let manifest = json!({"id":id,"version":"1","contract_version":"1","requested_rights":[],
            "settings_schema":"{}","actors":[],"machine_program":format!("{id}.bin")});
        fs::write(path.join("manifest.json"), manifest.to_string())?;
        let directory = Directory::read(&path)?;
        let digest = directory.digest().to_owned();
        catalog
            .install(
                directory,
                &digest,
                None,
                Runtime::pinned().await?,
                Limits::default(),
                &[],
            )
            .await?;
    }
    let pin = catalog.pin("c")?;
    assert_eq!(pin.manifest().machine_program.as_deref(), Some("c.bin"));
    assert!(pin.turn("demo", &input("live")).await.is_err());
    let digest = pin.digest().to_owned();
    drop(pin);
    catalog.remove("c", &digest)?;
    assert!(catalog.pin("c").is_err());
    assert_eq!(
        catalog.pin("b")?.manifest().machine_program.as_deref(),
        Some("b.bin")
    );
    Ok(())
}

mod ordering {

    #[derive(Default)]
    struct Session {
        commits: Vec<String>,
        failures: Vec<(Vec<u8>, String)>,
        causes: Vec<Cause>,
        answers: Vec<Option<Vec<u8>>>,
    }

    struct Operation(
        &'static str,
        Arc<Mutex<Session>>,
        Option<oneshot::Sender<()>>,
    );

    impl TurnHost for Operation {
        fn set_aside(
            &mut self,
            snapshot: &Snapshot,
            cause: Cause,
            reason: &str,
            answer: Option<&[u8]>,
        ) -> Result<()> {
            let mut rows = self.1.lock().unwrap();
            rows.causes.push(cause);
            rows.answers.push(answer.map(<[u8]>::to_vec));
            rows.failures
                .push((snapshot.input.clone(), reason.to_owned()));
            Ok(())
        }
        fn prepare(&mut self, _: &str, _: &str) -> Result<Option<Snapshot>> {
            if let Some(tx) = self.2.take() {
                tx.send(()).unwrap();
            }
            Ok(Some(Snapshot {
                input: input(self.0),
                source_pos: 1,
                expected_rev: 0,
            }))
        }
    }

    impl Ledger for Operation {
        type Error = anyhow::Error;
        fn commit(&mut self, turn: Turn) -> Result<Commit> {
            self.1.lock().unwrap().commits.push(turn.input_id);
            Ok(Commit::Committed)
        }
    }

    #[tokio::test]
    async fn callback_distinguishes_unseen_refused_and_failed() -> Result<()> {
        let (c, _) = installed().await?;
        let rows = Arc::new(Mutex::new(Session::default()));
        for id in ["invalid id", "refused", "long"] {
            c.run(
                "p",
                "demo",
                "a",
                Priority::Foreground,
                Operation(id, rows.clone(), None),
            )
            .await
            .unwrap_err();
        }
        let r = rows.lock().unwrap();
        assert_eq!(
            r.causes,
            [Cause::NotEvaluated, Cause::AnswerRefused, Cause::Failed]
        );
        assert_eq!(
            r.answers,
            [None, Some(br#"{"refused":true}"#.to_vec()), None]
        );
        let reason = &r.failures[2].1;
        assert!(reason.contains("🦀") && reason.len() <= 1024);
        assert!(r.commits.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn refusal_survives_caller_disconnect() -> Result<()> {
        let (c, _) = installed().await?;
        let rows = Arc::new(Mutex::new(Session::default()));
        let (tx, rx) = oneshot::channel();
        let op = Operation("refused", rows.clone(), Some(tx));
        let caller =
            tokio::spawn(async move { c.run("p", "demo", "a", Priority::Foreground, op).await });
        rx.await?;
        caller.abort();
        assert!(caller.await.unwrap_err().is_cancelled());
        tokio::time::timeout(Duration::from_secs(2), async {
            while rows.lock().unwrap().failures.is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        let r = rows.lock().unwrap();
        assert_eq!(r.causes, [Cause::AnswerRefused]);
        assert_eq!(r.answers, [Some(br#"{"refused":true}"#.to_vec())]);
        assert_eq!(r.failures[0].0, input("refused"));
        Ok(())
    }

    #[tokio::test]
    async fn three_concurrent_sessions_commit() -> Result<()> {
        let (c, _) = installed().await?;
        let rows = Arc::new(Mutex::new(Session::default()));
        let run = |key| {
            c.run(
                "p",
                "demo",
                key,
                Priority::Foreground,
                Operation(key, rows.clone(), None),
            )
        };
        let (a, b, d) = tokio::join!(run("a"), run("b"), run("c"));
        assert_eq!(
            [a?, b?, d?],
            [Commit::Committed, Commit::Committed, Commit::Committed]
        );
        let mut commits = rows.lock().unwrap().commits.clone();
        commits.sort();
        assert_eq!(commits, ["a", "b", "c"]);
        Ok(())
    }

    #[tokio::test]
    async fn throw_does_not_stop_next_session() -> Result<()> {
        let (c, _) = installed().await?;
        let rows = Arc::new(Mutex::new(Session::default()));
        let err = c
            .run(
                "p",
                "demo",
                "a",
                Priority::Foreground,
                Operation("throw", rows.clone(), None),
            )
            .await
            .unwrap_err();
        c.run(
            "p",
            "demo",
            "b",
            Priority::Foreground,
            Operation("ok", rows.clone(), None),
        )
        .await?;
        let rows = rows.lock().unwrap();
        assert_eq!(rows.commits, ["ok"]);
        assert!(err.to_string().contains("bad input"), "{err}");
        assert_eq!(rows.failures, [(input("throw"), err.to_string())]);
        assert_eq!(rows.causes, [Cause::Failed]);
        assert_eq!(rows.answers, [None]);
        Ok(())
    }

    #[tokio::test]
    async fn disconnected_slow_session_finishes_without_blocking_another() -> Result<()> {
        let (c, _) = installed().await?;
        let rows = Arc::new(Mutex::new(Session::default()));
        let (tx, rx) = oneshot::channel();
        let a = Operation("timeout", rows.clone(), Some(tx));
        let first = c.clone();
        let task =
            tokio::spawn(async move { first.run("p", "demo", "a", Priority::Foreground, a).await });
        rx.await?;
        tokio::time::sleep(Duration::from_millis(40)).await;
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        c.run(
            "p",
            "demo",
            "b",
            Priority::Foreground,
            Operation("ok", rows.clone(), None),
        )
        .await?;
        assert!(rows.lock().unwrap().failures.is_empty());
        tokio::time::timeout(Duration::from_secs(3), async {
            while rows.lock().unwrap().failures.is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;
        let r = rows.lock().unwrap();
        assert_eq!(r.commits, ["ok"]);
        assert_eq!(r.failures.len(), 1);
        assert_eq!(r.failures[0].0, input("timeout"));
        assert!(r.failures[0].1.contains("timeout"));
        Ok(())
    }
    use super::*;
    use actor_contract::{Commit, Ledger, Turn};
    use pack_host::{Cause, Priority, Snapshot, TurnHost};
    use std::sync::{Arc, Mutex, mpsc};
    use tokio::sync::oneshot;

    #[derive(Default)]
    struct Rows {
        reads: usize,
        commits: usize,
        effects: usize,
        publications: usize,
    }

    struct Pause {
        entered: oneshot::Sender<()>,
        resume: mpsc::Receiver<()>,
    }

    impl Pause {
        fn wait(self) {
            self.entered.send(()).unwrap();
            self.resume.recv_timeout(Duration::from_secs(5)).unwrap();
        }
    }

    struct Fake {
        rows: Arc<Mutex<Rows>>,
        result: Commit,
        during_prepare: Option<Pause>,
        during_commit: Option<Pause>,
        during_publication: Option<Pause>,
    }

    impl Fake {
        fn new(rows: &Arc<Mutex<Rows>>, result: Commit) -> Self {
            Self {
                rows: rows.clone(),
                result,
                during_prepare: None,
                during_commit: None,
                during_publication: None,
            }
        }
    }

    impl TurnHost for Fake {
        fn set_aside(
            &mut self,
            _: &Snapshot,
            _: Cause,
            reason: &str,
            _: Option<&[u8]>,
        ) -> Result<()> {
            panic!("unexpected refusal {reason}")
        }
        fn prepare(&mut self, key: &str, digest: &str) -> Result<Option<Snapshot>> {
            assert_eq!(key, "item");
            assert_eq!(digest.len(), 64);
            if let Some(pause) = self.during_prepare.take() {
                pause.wait();
            }
            let mut rows = self.rows.lock().unwrap();
            rows.reads += 1;
            Ok((rows.effects == 0).then(|| Snapshot {
                input: input("request"),
                source_pos: 11,
                expected_rev: 7,
            }))
        }

        fn after_commit(&mut self) {
            if let Some(pause) = self.during_publication.take() {
                pause.wait();
            }
            self.rows.lock().unwrap().publications += 1;
        }
    }

    impl Ledger for Fake {
        type Error = anyhow::Error;

        fn commit(&mut self, turn: Turn) -> Result<Commit> {
            assert_eq!(
                (turn.actor.as_str(), turn.input_id.as_str()),
                ("item", "request")
            );
            assert_eq!((turn.source_pos, turn.expected_rev), (11, 7));
            assert_eq!(turn.proposal.effects.len(), 1);
            assert_eq!(turn.proposal.state, "one");
            if let Some(pause) = self.during_commit.take() {
                pause.wait();
            }
            let mut rows = self.rows.lock().unwrap();
            rows.commits += 1;
            if self.result == Commit::Committed {
                rows.effects += turn.proposal.effects.len();
            }
            Ok(self.result.clone())
        }
    }

    async fn installed() -> Result<(Arc<Catalog>, String)> {
        let catalog = Arc::new(Catalog::default());
        let dir = tempfile::tempdir()?;
        directory(dir.path(), "p", "one", "1", &["publish"])?;
        let digest = install(&catalog, Directory::read(dir.path())?, None).await?;
        Ok((catalog, digest))
    }

    #[tokio::test]
    async fn replacement_during_prepare_finishes_old_turn() -> Result<()> {
        let (catalog, old) = installed().await?;
        let rows = Arc::new(Mutex::new(Rows::default()));
        let mut host = Fake::new(&rows, Commit::Committed);
        let (entered, ready) = oneshot::channel();
        let (resume, recv) = mpsc::channel();
        host.during_prepare = Some(Pause {
            entered,
            resume: recv,
        });
        let c = catalog.clone();
        let pending =
            tokio::spawn(
                async move { c.run("p", "demo", "item", Priority::Foreground, host).await },
            );
        ready.await?;
        let dir = tempfile::tempdir()?;
        directory(dir.path(), "p", "two", "1", &["publish"])?;
        install(&catalog, Directory::read(dir.path())?, Some(&old)).await?;
        assert_eq!(
            catalog.pin("p")?.turn("demo", &input("live")).await?.state,
            "two"
        );
        resume.send(())?;
        assert_eq!(pending.await??, Commit::Committed);
        assert_eq!(rows.lock().unwrap().publications, 1);
        Ok(())
    }

    #[tokio::test]
    async fn only_fresh_commits_publish_and_replay_skips_evaluation() -> Result<()> {
        let (catalog, _) = installed().await?;
        let rows = Arc::new(Mutex::new(Rows::default()));
        for result in [Commit::Stale, Commit::AlreadyApplied, Commit::Committed] {
            assert_eq!(
                catalog
                    .run(
                        "p",
                        "demo",
                        "item",
                        Priority::Foreground,
                        Fake::new(&rows, result.clone())
                    )
                    .await?,
                result
            );
        }
        assert_eq!(
            catalog
                .run(
                    "p",
                    "demo",
                    "item",
                    Priority::Foreground,
                    Fake::new(&rows, Commit::Committed)
                )
                .await?,
            Commit::AlreadyApplied
        );
        let r = rows.lock().unwrap();
        assert_eq!(
            (r.reads, r.commits, r.effects, r.publications),
            (4, 3, 1, 1)
        );
        Ok(())
    }

    #[tokio::test]
    async fn cancellation_holds_lane_and_version_through_publication() -> Result<()> {
        let (catalog, digest) = installed().await?;
        let rows = Arc::new(Mutex::new(Rows::default()));
        let mut first = Fake::new(&rows, Commit::Committed);
        let (enter, committing) = oneshot::channel();
        let (resume, recv) = mpsc::channel();
        first.during_commit = Some(Pause {
            entered: enter,
            resume: recv,
        });
        let (enter, mut publishing) = oneshot::channel();
        let (finish, recv) = mpsc::channel();
        first.during_publication = Some(Pause {
            entered: enter,
            resume: recv,
        });
        let c = catalog.clone();
        let task = tokio::spawn(async move {
            c.run("p", "demo", "item", Priority::Background, first)
                .await
        });
        committing.await?;
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        let mut second = Box::pin(catalog.run(
            "p",
            "demo",
            "item",
            Priority::Foreground,
            Fake::new(&rows, Commit::Committed),
        ));
        for stage in ["commit", "publication"] {
            assert!(catalog.remove("p", &digest).is_err(), "{stage}");
            assert!(
                tokio::time::timeout(Duration::from_millis(40), &mut second)
                    .await
                    .is_err(),
                "{stage}"
            );
            assert_eq!(rows.lock().unwrap().reads, 1);
            if stage == "commit" {
                resume.send(())?;
                (&mut publishing).await?;
            }
        }
        finish.send(())?;
        assert_eq!(second.await?, Commit::AlreadyApplied);
        assert_eq!(rows.lock().unwrap().publications, 1);
        catalog.remove("p", &digest)?;
        Ok(())
    }
}

#[test]
fn requires_release_javascript() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    directory(path, "third", "one", "1", &[])?;
    fs::rename(path.join("index.js"), path.join("index.ts"))?;
    assert!(Directory::read(path).is_err());
    Ok(())
}

#[tokio::test]
async fn no_native_target_grant() -> Result<()> {
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("manifest.json"),json!({"id":"p","version":"1","actors":["demo"],"contract_version":"1","requested_rights":[],"settings_schema":"{}"}).to_string())?;
    fs::write(
        dir.path().join("index.js"),
        r#"
        export function turn({input_id}) {
            const messages=input_id==="probe"?[]:[{actor:"account-authority",
                input_id:"i",input:{tag:"message",payload:"request"}}];
            return {state:"ready",log:[],messages,timers:[],effects:[]};
        }"#,
    )?;
    let catalog = Catalog::default();
    let plugin = Directory::read(dir.path())?;
    let digest = plugin.digest().to_owned();
    catalog
        .install(
            plugin,
            &digest,
            None,
            Runtime::pinned().await?,
            Limits::default(),
            &samples(),
        )
        .await?;
    let err = catalog
        .pin("p")?
        .turn("demo", &input("send"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("messages[0].actor"), "{err}");
    Ok(())
}
