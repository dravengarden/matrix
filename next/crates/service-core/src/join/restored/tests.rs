use super::*;
use std::path::PathBuf;

const NOW: u64 = 5_000;
const PROVIDERS: [&str; 3] = ["codex", "antigravity", "claude-code"];

/// A service with every table that any configuration installs.
struct Lost {
    dir: tempfile::TempDir,
    db: Journal,
}

impl Lost {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let db = Journal::create(&dir.path().join("ledger"), &dir.path().join("witness"))?;
        Joined::install_events(&db)?;
        db.write_with(super::super::transfer::install)?;
        db.write_with(super::super::renewal::install)?;
        db.write_with(crate::host::install_reader_schema)?;
        db.write_with(|tx| {
            for schema in [
                include_str!("../../host/login/schema.sql"),
                include_str!("../../host/login/resets.sql"),
                session_push::SCHEMA,
                crate::execution::SCHEMA,
                crate::host::ROUTES_SCHEMA,
                crate::host::extension::SCHEMA,
                crate::host::UPGRADE_SCHEMA,
            ] {
                tx.execute_batch(schema)?;
            }
            Ok(())
        })?;
        Ok(Self { dir, db })
    }

    fn run(&self, sql: &str) -> Result<()> {
        self.db.write_with(|tx| Ok(tx.execute_batch(sql)?))
    }

    /// A session of this provider with one prompt that waits, and with a row
    /// in every table that the service acts on.
    fn fill(&self, provider: &str) -> Result<()> {
        let s = format!("n-{provider}");
        self.state(&s, 1, &json!({"phase":"cold","queue":["two"]}))?;
        self.state(
            &format!("{s}-child"),
            1,
            &json!({"phase":"ready","queue":[]}),
        )?;
        let reg = Registration {
            delegation: None,
            scope: None,
            owner: Principal::Person("owner".into()),
            provider: provider.into(),
            digest: "digest".into(),
            creation: "one".into(),
            idle_restart: true,
        };
        self.db.write_with(|tx| {
            for session in [s.clone(), format!("{s}-child")] {
                tx.execute(
                    "INSERT INTO service_sessions VALUES(?,?)",
                    (&session, serde_json::to_vec(&reg)?),
                )?;
            }
            Ok(())
        })?;
        self.run(&format!(
            "INSERT INTO service_paused VALUES('{s}-child',1,'three');
             INSERT INTO service_idle_queue VALUES('{s}',1);
             INSERT INTO queue_edit_wakes VALUES('{s}','owner');
             INSERT INTO queue_leases VALUES('{s}','two','token','owner','owner',9);
             INSERT INTO service_again VALUES('{s}',1,'again',x'7b7d');
             INSERT INTO service_reloads VALUES('{s}',1,'reload',x'7b7d');
             INSERT INTO service_rest VALUES('{s}',1),('{s}-child',1);
             INSERT INTO service_provider_updates VALUES('{s}',1,'reload',x'7b7d','old','new',1);
             INSERT INTO service_auto_policy VALUES('{s}',1,4),('{s}-child',0,2);
             INSERT INTO service_drafts VALUES('{s}','late',3,x'7b7d'),('{s}','soon',1,x'7b7d'),('{s}','plain',1,x'7b7d');
             INSERT INTO draft_timers VALUES('{s}','late',3,10,x'7b7d','t1','scope'),
               ('{s}','soon',1,9000000000000,x'7b7d','t2','scope');
             INSERT INTO agent_calls(call,caller,operation,input_digest,purpose,account,child,prompt,text_digest,created_ms)
               VALUES('open-{s}','{s}','o1','d','task','scope','{s}-child','p','t-{s}',1);
             INSERT INTO agent_calls VALUES('owed-{s}','{s}','o2','d',NULL,NULL,'task','scope','{s}-child','p2','u-{s}',1,'finished',2,'done','owed'),
               ('queued-{s}','{s}','o3','d',NULL,NULL,'task','scope','{s}-child','p3','v-{s}',1,'finished',2,'done','queued');
             INSERT INTO agent_call_asks(call,caller,child,operation,digest,start,provider,purpose,preset,summary,created_ms,seen_ms,revision,state,decided_ms)
               VALUES('asked-{s}','{s}','{s}','o4','d',x'7b7d','codex','review','p','',1,1,1,'waiting',NULL),
               ('allowed-{s}','{s}','{s}','o5','d',x'7b7d','codex','review','p','',1,1,2,'once',1);
             INSERT INTO agent_watches VALUES('watch-{s}','{s}','{s}-child','p4',1,'open',NULL,'none'),
               ('watch-owed-{s}','{s}','{s}-child','p5',1,'ended','done','owed'),
               ('watch-queued-{s}','{s}','{s}-child','p6',1,'ended','done','queued');
             INSERT INTO automations VALUES('owner','{s}','Daily',2,'active','scope',x'7b7d',60000,60000,'b',10,'c',9,NULL),
               ('owner','{s}-asked','New',1,'pending','scope',x'7b7d',60000,60000,'b',NULL,NULL,NULL,NULL),
               ('owner','{s}-b','B',1,'active','scope',x'7b7d',0,60000,'b',NULL,NULL,NULL,NULL);
             INSERT INTO automation_runs VALUES('owner','{s}','{s}-r1','Daily','scope',2,1,1,'queued',NULL,x'7b7d','b'),
               ('owner','{s}-b','{s}-r2','B','scope',1,1,1,'running',NULL,x'7b7d','b'),
               ('owner','{s}-asked','{s}-r3','B','scope',1,1,1,'finished',NULL,x'7b7d','b');
             INSERT INTO service_steers VALUES('{s}','add','scope',x'7b7d','two',1,'w','turn','steer-{s}','more',0,0,NULL,0,'waiting');
             INSERT INTO steer_reservations VALUES('{s}','add','kept',x'7b7d');
             INSERT INTO service_drafts VALUES('{s}','kept',1,NULL);
             INSERT INTO service_wrap_pending VALUES('wrap-{s}','{s}',1);
             INSERT INTO side_questions VALUES('{s}','ask','scope',1,'w','side-{s}','why',1,'waiting',NULL);
             INSERT INTO push_queue(generation,body) VALUES('g',x'7b7d');
             INSERT INTO native_logins VALUES('{s}','r-{s}',41,'{{}}','owner',1,'sent',NULL),
               ('{s}','q-{s}',40,'{{}}','owner',1,'cancelled',NULL);
             INSERT INTO reader_sent(person,library,place,session,pin,erased) VALUES
               ('owner','due-{s}','here',NULL,NULL,NULL),
               ('owner','retry-{s}','here',NULL,NULL,42),
               ('owner','live-{s}','here','{s}','pin',NULL);
             INSERT INTO service_trash VALUES('{s}',1);
             INSERT INTO service_trash_moves VALUES('{s}',(SELECT 1+coalesce(max(version),0) FROM service_trash_moves),1,'m',999);
             INSERT INTO service_trash_waits VALUES('draft','owner','{s}','','m',999);"
        ))?;
        // Every other write begins this time again.
        self.run("UPDATE service_trash_moves SET waited=999")
    }

    fn state(&self, s: &str, rev: u64, cursor: &Value) -> Result<()> {
        let mut db = self.db.clone();
        let input = format!("i{rev}");
        db.accept(
            &key(s),
            &input,
            &serde_json::from_value(json!({"tag":"message","payload":s}))?,
        )?;
        let state = json!({ "cursor": cursor }).to_string();
        let done = db.commit(serde_json::from_value(json!({
            "actor":key(s),"input_id":input,"source_pos":rev,"expected_rev":rev-1,
            "proposal":{"state":state,"log":[],"messages":[],"timers":[],"effects":[]}
        }))?)?;
        ensure!(done == a::Commit::Committed);
        Ok(())
    }

    /// The copy in an empty directory, as a new host gets it.
    fn copy(&self) -> Result<Copy> {
        let dir = tempfile::tempdir()?;
        let ledger = dir.path().join("ledger");
        std::fs::create_dir(&ledger)?;
        std::fs::copy(
            self.db.backup(self.dir.path())?,
            ledger.join("ledger.sqlite"),
        )?;
        Ok(Copy { dir, ledger })
    }
}

struct Copy {
    dir: tempfile::TempDir,
    ledger: PathBuf,
}

impl Copy {
    fn open(&self) -> Result<Journal> {
        Journal::restore_checked(&self.ledger, &self.dir.path().join("witness"), check)
    }
    fn change(&self, sql: &str) -> Result<()> {
        Ok(Connection::open(self.ledger.join("ledger.sqlite"))?.execute_batch(sql)?)
    }
}

fn texts(db: &Journal, sql: &str) -> Result<Vec<String>> {
    db.read_with(|tx| {
        Ok(tx
            .prepare(sql)?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    })
}

/// For every parked table: what finds a row that could still act, and what
/// proves that a person still has it.
const LEFT: &[(&str, &str, &str)] = &[
    (
        "service_paused",
        "SELECT session FROM service_sessions WHERE session NOT IN (SELECT session FROM service_paused)
         UNION ALL SELECT session FROM service_paused WHERE next IS NOT NULL",
        "",
    ),
    ("service_idle_queue", "SELECT session FROM service_idle_queue", ""),
    ("queue_edit_wakes", "SELECT session FROM queue_edit_wakes", ""),
    ("queue_leases", "SELECT session FROM queue_leases", ""),
    ("service_again", "SELECT session FROM service_again", ""),
    (
        "service_reloads",
        "SELECT session FROM service_reloads UNION ALL SELECT session FROM service_rest WHERE session NOT GLOB '*-child'",
        "SELECT session FROM service_rest WHERE session GLOB '*-child'",
    ),
    (
        "service_provider_updates",
        "SELECT session FROM service_provider_updates",
        "",
    ),
    (
        "service_auto_policy",
        "SELECT session FROM service_auto_policy WHERE enabled<>0",
        "SELECT session FROM service_auto_policy WHERE (session GLOB '*-child' AND revision=2) OR revision=5",
    ),
    (
        "draft_timers",
        "SELECT id FROM draft_timers WHERE due<9223372036854775807",
        "SELECT id FROM draft_timers JOIN service_drafts USING(session,id,revision) WHERE body IS NOT NULL",
    ),
    (
        "agent_calls",
        "SELECT call FROM agent_calls WHERE state='open' OR notice='owed'",
        "SELECT call FROM agent_calls WHERE (state='unclear' AND ended_ms=5000) OR notice IN ('dropped','queued')",
    ),
    (
        "agent_call_asks",
        "SELECT call FROM agent_call_asks WHERE state='waiting' OR settled=0 OR notice='owed'",
        "SELECT call FROM agent_call_asks",
    ),
    (
        "agent_watches",
        "SELECT call FROM agent_watches WHERE state='open' OR notice='owed'",
        "SELECT call FROM agent_watches WHERE notice='dropped' UNION ALL SELECT call FROM agent_watches WHERE notice='queued'",
    ),
    (
        "automations",
        "SELECT id FROM automations WHERE state='active' OR due IS NOT NULL OR challenge IS NOT NULL",
        "SELECT id FROM automations WHERE state IN ('paused','pending')",
    ),
    (
        "automation_runs",
        "SELECT session FROM automation_runs WHERE state IN ('queued','starting','running','unknown')",
        "SELECT session FROM automation_runs WHERE state IN ('cancelled','launch_unknown','finished')",
    ),
    (
        "service_steers",
        "SELECT effect FROM service_steers WHERE state='waiting'",
        "SELECT id FROM service_drafts WHERE id='kept' AND body IS NOT NULL
           AND NOT EXISTS(SELECT 1 FROM steer_reservations)",
    ),
    (
        "service_wrap_pending",
        "SELECT effect FROM service_wrap_pending",
        "",
    ),
    (
        "side_questions",
        "SELECT effect FROM side_questions WHERE state='waiting'",
        "SELECT effect FROM side_questions WHERE state='refused'",
    ),
    ("push_queue", "SELECT generation FROM push_queue", ""),
    (
        "native_logins",
        "SELECT request FROM native_logins WHERE state IN ('sending','sent')",
        "SELECT request FROM native_logins WHERE generation=41",
    ),
    (
        "reader_sent",
        "SELECT library FROM reader_sent WHERE session IS NULL AND place='here'",
        "SELECT library FROM reader_sent WHERE session IS NOT NULL AND pin='pin' AND place='here'
         AND EXISTS(SELECT 1 FROM reader_sent WHERE library GLOB 'due-*' AND place='held:'||id||':here' AND erased IS NULL)
         AND EXISTS(SELECT 1 FROM reader_sent WHERE library GLOB 'retry-*' AND place='held:'||id||':here' AND erased=42)",
    ),
    (
        "service_trash_moves",
        "SELECT session FROM service_trash_moves WHERE waited<>0",
        "SELECT session FROM service_trash_moves",
    ),
    (
        "service_trash_waits",
        "SELECT id FROM service_trash_waits WHERE waited<>0",
        "SELECT id FROM service_trash_waits",
    ),
];

#[test]
fn nothing_acts_by_itself_after_a_restore() -> Result<()> {
    assert_eq!(
        LEFT.iter().map(|(name, _, _)| *name).collect::<Vec<_>>(),
        PARKED.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        "say how a row of each parked table looks when it can still act"
    );
    for provider in PROVIDERS {
        let lost = Lost::new()?;
        lost.fill(provider)?;
        // Without a release each of them would act.
        for (name, acts, _) in LEFT {
            assert!(
                !texts(&lost.db, acts)?.is_empty(),
                "{provider} {name} before"
            );
        }
        let copy = lost.copy()?;
        let db = copy.open()?;
        let floor = highest(&db)? + 10;
        release(&db, "owner", floor, NOW)?;
        drop(db);
        // A start installs its tables again and must not wake anything.
        let db = Journal::open(&copy.ledger, &copy.dir.path().join("witness"))?;
        Joined::install_events(&db)?;
        assert!(!db.needs_review());
        for (name, acts, kept) in LEFT {
            assert_eq!(texts(&db, acts)?, Vec::<String>::new(), "{provider} {name}");
            assert!(
                kept.is_empty() || !texts(&db, kept)?.is_empty(),
                "{provider} {name}"
            );
        }
        assert!(db.unclaimed(0, 8)?.is_empty());
    }
    Ok(())
}

#[test]
fn a_queue_and_an_unsent_prompt_wait_for_a_person() -> Result<()> {
    let lost = Lost::new()?;
    for (s, cursor) in [
        ("rests", json!({"phase":"ready","queue":[]})),
        (
            "runs",
            json!({"phase":"running","queue":[],"current":"one"}),
        ),
        (
            "both",
            json!({"phase":"running","queue":["two"],"current":"one"}),
        ),
        (
            "written",
            json!({"phase":"writing","queue":[],"current":"one"}),
        ),
        ("starts", json!({"phase":"starting","queue":["one"]})),
        // The notice of a call whose start did not reach the Machine.
        ("called", json!({"phase":"cold","queue":["notice:one"]})),
    ] {
        lost.state(s, 1, &json!({"phase":"ready","queue":["older"]}))?;
        lost.state(s, 2, &cursor)?;
        lost.run(&format!(
            "INSERT INTO service_sessions VALUES('{s}',x'7b7d')"
        ))?;
    }
    // Known by its name only, as after a deletion.
    lost.run("INSERT INTO service_sessions VALUES('erased',x'7b7d')")?;
    let copy = lost.copy()?;
    let db = copy.open()?;
    release(&db, "owner", 10, NOW)?;
    assert_eq!(
        texts(&db, "SELECT session FROM service_paused ORDER BY 1")?,
        ["both", "called", "starts", "written"]
    );
    Ok(())
}

#[test]
fn an_unknown_populated_table_refuses_the_copy() -> Result<()> {
    let lost = Lost::new()?;
    lost.fill("codex")?;
    let copy = lost.copy()?;
    copy.change(
        "CREATE TABLE service_new_queue(session TEXT); INSERT INTO service_new_queue VALUES(NULL)",
    )?;
    let image = Connection::open(copy.ledger.join("ledger.sqlite"))?;
    assert!(super::super::return_check::schema(&image).is_err());
    assert!(matches!(
        backup_reader(&image)?,
        ledger::BackupReader::NewerRelease
    ));
    drop(image);
    let error = copy.open().err().context("was accepted")?.to_string();
    assert!(error.contains("service_new_queue"), "{error}");
    // Nothing was written, so a newer version can take the same directory.
    assert!(!copy.dir.path().join("witness.lock").exists());
    // Also when only the release sees it, and then nothing is half closed.
    let db = Journal::restore(&copy.ledger, &copy.dir.path().join("witness"))?;
    assert!(release(&db, "owner", 100, NOW).is_err());
    assert!(db.needs_review());
    assert!(!texts(&db, "SELECT session FROM service_idle_queue")?.is_empty());
    assert!(texts(&db, "SELECT reviewer FROM reviews")?.is_empty());
    Ok(())
}

/// Whoever adds a table says here whether the service acts on it by itself.
#[test]
fn every_table_is_named_once() -> Result<()> {
    let mut seen = std::collections::BTreeSet::new();
    for name in names() {
        assert!(seen.insert(name), "{name} is named twice");
    }
    let (_dir, db) = super::super::return_check::reference()?;
    let mut found = super::super::return_check::written()?;
    assert!(found.len() > 120, "{}", found.len());
    found.extend(tables(&db)?);
    let open: Vec<_> = found
        .iter()
        .filter(|name| !seen.contains(name.as_str()))
        .collect();
    assert!(
        open.is_empty(),
        "say in join/restored.rs what a restored copy does with {open:?}"
    );
    for name in seen {
        assert!(found.contains(name), "{name} does not exist");
    }
    Ok(())
}

#[test]
fn a_second_restore_uses_no_number_again() -> Result<()> {
    let lost = Lost::new()?;
    lost.fill("codex")?;
    // The open sign-in had 41.
    let copy = lost.copy()?;
    let db = copy.open()?;
    assert_eq!(highest(&db)?, 41);
    assert!(
        db.release("owner", 40).is_ok(),
        "the ledger knows no sign-in"
    );
    drop(db);
    let copy = lost.copy()?;
    let db = copy.open()?;
    release(&db, "owner", 1_000, NOW)?;
    // Lost again at once. Its own floor is the only trace of the numbers that
    // it issued after this copy.
    let next = Lost {
        dir: copy.dir,
        db: db.clone(),
    };
    let copy = next.copy()?;
    let second = copy.open()?;
    assert_eq!(highest(&second)?, 1_000);
    assert!(release(&second, "owner", 999, NOW).is_err());
    release(&second, "owner", 2_000, NOW)?;
    assert_eq!(highest(&second)?, 2_000);
    Ok(())
}

/// What a new host has of this account after the loss and the release.
pub(crate) fn returned(
    provider: &str,
    state: &account_authority::State,
) -> Result<(tempfile::TempDir, Journal)> {
    use account_authority::Store;
    let lost = Lost::new()?;
    lost.fill(provider)?;
    let owner = lost.db.take("scope").map_err(anyhow::Error::msg)?.owner;
    let bytes = state.write().map_err(anyhow::Error::msg)?;
    lost.db
        .save("scope", owner, &bytes)
        .map_err(anyhow::Error::msg)?;
    let copy = lost.copy()?;
    let db = copy.open()?;
    let floor = highest(&db)? + 1_000;
    release(&db, "owner", floor, NOW)?;
    Ok((copy.dir, db))
}

#[test]
fn unknown_empty_table_survives_return_restore_and_release() -> Result<()> {
    let lost = Lost::new()?;
    lost.run(r#"CREATE TABLE "future""state"(id INTEGER PRIMARY KEY)"#)?;
    let copy = lost.copy()?;
    let image = Connection::open(copy.ledger.join("ledger.sqlite"))?;
    let known = super::super::return_check::schema(&image)?;
    assert!(!known.contains("future\"state"));
    drop(image);
    let db = copy.open()?;
    release(&db, "owner", 100, NOW)?;
    assert!(!db.needs_review());
    Ok(())
}
