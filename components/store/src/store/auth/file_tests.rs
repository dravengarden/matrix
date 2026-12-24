//! All rows are made up. [`SECRET`] stands where a real row has something that
//! must never be shown.
use super::*;
use crate::file_origin::SNAPSHOT_ID;
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt as _;

const SECRET: &str = "made-up-secret";

/// At least one row in every table that moves.
const ROWS: &str = "
INSERT INTO users(id,username,password_algo,password_hash) VALUES
    ('aa','ann','argon2','made-up-secret-1'),('bb','bob','argon2','made-up-secret-2');
UPDATE users SET disabled_at_ms=5 WHERE id='bb';
INSERT INTO user_sessions(token_hash,session_id,user_id,expires_at_ms,id_token_ciphertext) VALUES
    ('made-up-secret-3','sign-in-1','aa',9999999999999,'made-up-secret-4'),
    ('made-up-secret-5','sign-in-2','aa',9999999999999,NULL);
INSERT INTO user_devices(id,user_id,name,public_key,created_at_ms) VALUES
    ('0123456789abcdef0123456789abcdef','aa','phone','made-up-secret-6',1);
INSERT INTO user_device_refresh_tokens(token_hash,device_id,family_id,created_at_ms,expires_at_ms)
    VALUES('made-up-secret-7','0123456789abcdef0123456789abcdef',
           '0123456789abcdef0123456789abcdef',1,9999999999999);
INSERT INTO user_api_tokens(id,user_id,name,token_prefix,token_hash) VALUES
    ('t1','aa','script','made-up-secret-8','made-up-secret-9');
INSERT INTO user_passkeys(id,user_id,credential_id,nickname,passkey_json) VALUES
    ('k1','aa','made-up-secret-10','key','made-up-secret-11');
INSERT INTO admin_passkeys(id,account,credential_id,nickname,passkey_json) VALUES
    ('k2','ann','made-up-secret-12','key','made-up-secret-13');
INSERT INTO external_passkey_ceremonies VALUES
    ('0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef',
     '{\"x\":\"made-up-secret-14\"}',9999999999999,1);
INSERT INTO oidc_logout_jtis VALUES('cardea','made-up-secret-15',9999999999999);
INSERT INTO core_security_authority VALUES(1,'made-up-secret-16','ready',1,1);
INSERT INTO auth_audit_events(occurred_at_ms,event_type,actor_user_id,principal_class) VALUES
    (1,'sign_in','aa','human'),(2,'cleanup',NULL,'system');
INSERT INTO active_client_leases(client_id,user_id,principal_class,client_kind,fencing_token,
    acquired_at_ms,heartbeat_at_ms,expires_at_ms) VALUES
    ('client-0123456789','aa','human','browser',1,1,1,9999999999999);
INSERT INTO capacity_waiters(waiter_id,client_id,user_id,principal_class,client_kind,
    requested_at_ms,expires_at_ms) VALUES
    ('waiter-0123456789','client-9876543210','aa','human','browser',1,9999999999999);
INSERT INTO browser_device_bindings VALUES('cookie','made-up-secret-17','made-up-secret-18',9);
INSERT INTO cardea_operations(operation_id,request_key,request_digest,plan,state) VALUES
    ('o1','made-up-secret-19','made-up-secret-20','{}','prepared');
INSERT OR REPLACE INTO cardea_operation_capacity VALUES(1,1);
INSERT INTO cardea_v4_intents(intent_id,binding) VALUES('i1','made-up-secret-21');
INSERT INTO cardea_v4_logins VALUES('r1','made-up-secret-22');
INSERT INTO cardea_v4_proofs VALUES('matrix','p1','made-up-secret-23',9);
INSERT INTO web_push_subscriptions(endpoint_sha256,endpoint,owner_user_id,enrolled_session_id,
    p256dh,auth,preferences,updated_at_ms) VALUES
    ('e1','https://push.invalid/made-up-secret-24','aa','sign-in-1','made-up-secret-25',
     'made-up-secret-26','{}',1);
INSERT INTO web_push_subscription_capabilities(endpoint_sha256,owner_user_id,updated_at_ms)
    VALUES('e1','aa',1);
INSERT INTO automation_notification_prefs(endpoint_sha256,owner_user_id,updated_at_ms)
    VALUES('e1','aa',1);
";

const BEFORE_COMMIT: [Step; 3] = [Step::Marked, Step::Created, Step::Copied];
const AFTER_COMMIT: [Step; 2] = [Step::Committed, Step::Completed];

struct Host {
    root: tempfile::TempDir,
}

type Prints = BTreeMap<&'static str, (u64, [u8; 32])>;

fn sql(path: &Path, sql: &str) {
    let db = Connection::open(path).unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    db.execute_batch(sql).unwrap();
}

fn count(path: &Path, sql: &str) -> i64 {
    let db = Connection::open(path).unwrap();
    db.query_row(sql, [], |row| row.get(0)).unwrap()
}

fn prints(path: &Path) -> Prints {
    let db = Connection::open(path).unwrap();
    let print = |table| {
        let list = columns(&db, "main", table).unwrap().join(",");
        (table, fingerprint(&db, "main", table, &list).unwrap())
    };
    TABLES.into_iter().map(print).collect()
}

fn put_back(copy: &Path, to: &Path) {
    for suffix in ["-wal", "-shm"] {
        let mut name = to.to_owned().into_os_string();
        name.push(suffix);
        let _ = std::fs::remove_file(name);
    }
    std::fs::copy(copy, to).unwrap();
    std::fs::set_permissions(to, PermissionsExt::from_mode(0o600)).unwrap();
}

impl Host {
    async fn new() -> Self {
        let host = Self {
            root: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir(host.home()).unwrap();
        std::fs::write(host.home().join("home-epoch.json"), "{}").unwrap();
        let url = format!("sqlite://{}", host.main().display());
        let store = crate::store::Store::connect(&url, host.root.path().join("artifacts"));
        let store = store.await.unwrap();
        store.migrate().await.unwrap();
        sql(&host.main(), ROWS);
        host
    }

    fn home(&self) -> PathBuf {
        self.root.path().join("home")
    }

    fn main(&self) -> PathBuf {
        self.root.path().join("matrix.sqlite3")
    }

    fn file(&self) -> PathBuf {
        self.root.path().join("auth.sqlite3")
    }

    fn origins(&self) -> Origins {
        let origins = Origins::default();
        origins.locate(self.home());
        origins
    }

    fn locate(&self) -> Place {
        AuthFile::beside(&self.main(), &self.origins())
            .locate()
            .unwrap()
    }

    fn relocate(&self) -> Result<Vec<(&'static str, u64)>> {
        AuthFile::beside(&self.main(), &self.origins()).relocate()
    }

    /// Nothing is left of a move: no file, no mark, no refused change.
    fn untouched(&self, before: &Prints) {
        for suffix in ["", "-wal", "-shm"] {
            let mut name = self.file().into_os_string();
            name.push(suffix);
            assert!(!Path::new(&name).exists(), "{suffix}");
        }
        assert_eq!(&prints(&self.main()), before);
        let left = "SELECT (SELECT count(*) FROM sqlite_schema WHERE type='trigger'
            AND name LIKE '%_moved_%') + (SELECT count(*) FROM agent_api_operations)";
        assert_eq!(count(&self.main(), left), 0);
    }

    /// Copied the way a backup does it, with its mark unless `plain`.
    fn backup(&self, from: &Path, plain: bool) -> PathBuf {
        let to = self
            .root
            .path()
            .join(format!("copy-{:x}", rand::random::<u64>()));
        let db = Connection::open(from).unwrap();
        db.execute("VACUUM INTO ?", [to.to_str().unwrap()]).unwrap();
        if !plain {
            sql(
                &to,
                &format!(
                    "BEGIN; CREATE TABLE snapshot_origin(id TEXT NOT NULL, taken_at_ms INTEGER NOT NULL);
                     INSERT INTO snapshot_origin VALUES('s1',1766505600000);
                     PRAGMA application_id={SNAPSHOT_ID}; COMMIT;"
                ),
            );
        }
        to
    }

    /// Do `what` in a process that dies at `step`, without any cleaning up.
    fn dies(&self, what: &str, step: Step) {
        let name = module_path!().split_once("::").unwrap().1;
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                &format!("{name}::a_process_that_dies"),
                "--exact",
                "--nocapture",
            ])
            .env("AUTH_FILE_MAIN", self.main())
            .env("AUTH_FILE_DIES", format!("{what} {step:?}"))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.signal(), Some(libc::SIGKILL), "{what} {step:?}");
    }
}

/// The other half of [`Host::dies`]; as a test of its own it does nothing.
#[test]
fn a_process_that_dies() {
    let (Some(main), Ok(order)) = (
        std::env::var_os("AUTH_FILE_MAIN"),
        std::env::var("AUTH_FILE_DIES"),
    ) else {
        return;
    };
    let (what, at) = order.split_once(' ').unwrap();
    let main = PathBuf::from(main);
    let origins = Origins::default();
    origins.locate(main.with_file_name("home"));
    let die = |step: Step| {
        if format!("{step:?}") == at {
            rustix::process::kill_process(rustix::process::getpid(), rustix::process::Signal::KILL)
                .unwrap();
            std::thread::sleep(Duration::from_secs(60));
        }
    };
    let file = AuthFile::beside(&main, &origins).reaching(&die);
    match what {
        "relocate" => drop(file.relocate()),
        "locate" => drop(file.locate()),
        _ => unreachable!(),
    }
}

/// A migration of one of these tables needs a new format of the file as well.
#[tokio::test]
async fn the_tables_are_those_of_the_main_store() {
    let host = Host::new().await;
    host.relocate().unwrap();
    let schema = |path: &Path| {
        let db = Connection::open(path).unwrap();
        let mut all = BTreeMap::new();
        for table in TABLES {
            let mut rows = db
                .prepare("SELECT name,sql FROM sqlite_schema WHERE tbl_name=? AND type IN ('table','index')")
                .unwrap();
            let rows = rows.query_map([table], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            });
            for row in rows.unwrap() {
                let (name, sql) = row.unwrap();
                let sql: Option<String> = sql.map(|sql| sql.split_whitespace().collect::<String>());
                all.insert(name, sql);
            }
        }
        all
    };
    let (main, file) = (schema(&host.main()), schema(&host.file()));
    assert!(main.len() > TABLES.len());
    assert_eq!(file, main);
}

#[tokio::test]
async fn a_move_copies_every_row_once_and_keeps_everybody_signed_in() {
    let host = Host::new().await;
    assert_eq!(host.locate(), Place::Main);
    let before = prints(&host.main());
    assert!(before.values().all(|(count, _)| *count > 0), "{before:?}");
    let counts = host.relocate().unwrap();
    assert_eq!(counts.len(), TABLES.len());
    assert!(
        counts
            .iter()
            .all(|(table, count)| before[table].0 == *count)
    );
    for _ in 0..3 {
        assert_eq!(host.locate(), Place::File { voided: None });
        assert_eq!(prints(&host.file()), before);
    }
    assert!(host.relocate().is_err(), "a second time");
    assert_eq!(prints(&host.file()), before);
    let mode = std::fs::metadata(host.file()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

/// Where both the directory and the main Store have an older name.
#[tokio::test]
async fn the_main_store_may_be_reached_through_links() {
    let host = Host::new().await;
    let before = prints(&host.main());
    let links = tempfile::tempdir().unwrap();
    let dir = links.path().join("data");
    std::os::unix::fs::symlink(host.root.path(), &dir).unwrap();
    std::os::unix::fs::symlink("matrix.sqlite3", dir.join("other.sqlite3")).unwrap();
    let origins = host.origins();
    let linked = AuthFile::beside(&dir.join("other.sqlite3"), &origins);
    linked.relocate().unwrap();
    assert_eq!(linked.locate().unwrap(), Place::File { voided: None });
    assert_eq!(host.locate(), Place::File { voided: None });
    assert_eq!(prints(&host.file()), before);
}

/// They would accept what was revoked since. Nobody can change them either, so
/// that a forgotten writer is found; a user can still be added and removed.
#[tokio::test]
async fn the_rows_left_behind_refuse_every_change() {
    let host = Host::new().await;
    host.relocate().unwrap();
    let db = Connection::open(host.main()).unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    for table in TABLES {
        let column = columns(&db, "main", table).unwrap().pop().unwrap();
        let update = db.execute(&format!("UPDATE {table} SET {column}={column}"), []);
        assert_eq!(update.is_ok(), table == "auth_audit_events", "{table}");
        let insert = db.execute(&format!("INSERT INTO {table} SELECT * FROM {table}"), []);
        let refused = insert.unwrap_err().to_string().contains("have moved");
        assert_eq!(refused, table != "users", "{table}");
    }
    db.execute_batch(
        "INSERT INTO users(id,username,password_algo,password_hash) VALUES('cc','cat','none','none');
         DELETE FROM users WHERE id IN ('aa','cc')",
    )
    .unwrap();
}

#[tokio::test]
async fn a_crash_before_the_commit_leaves_all_in_the_main_store() {
    for step in BEFORE_COMMIT {
        let host = Host::new().await;
        let before = prints(&host.main());
        host.dies("relocate", step);
        // Also when the next start dies while it cleans up.
        host.dies("locate", Step::Removed);
        assert_eq!(host.locate(), Place::Main, "{step:?}");
        host.untouched(&before);
        host.relocate().unwrap();
        assert_eq!(host.locate(), Place::File { voided: None }, "{step:?}");
        assert_eq!(prints(&host.file()), before);
    }
}

#[tokio::test]
async fn a_crash_after_the_commit_leaves_all_in_the_file() {
    for step in AFTER_COMMIT {
        let host = Host::new().await;
        let before = prints(&host.main());
        host.dies("relocate", step);
        if step == Step::Committed {
            host.dies("locate", Step::Completed);
        }
        assert_eq!(host.locate(), Place::File { voided: None }, "{step:?}");
        assert_eq!(host.locate(), Place::File { voided: None }, "{step:?}");
        assert_eq!(prints(&host.file()), before);
    }
}

/// None of these may fall back to the main Store, and nothing is repaired.
#[tokio::test]
async fn a_file_that_cannot_be_trusted_is_lost_until_it_is_back() {
    type Change = fn(&Host);
    let cases: [(Lost, Change); 8] = [
        (Lost::Missing, |host| {
            std::fs::remove_file(host.file()).unwrap();
        }),
        // Emptied by somebody.
        (Lost::Missing, |host| {
            std::fs::write(host.file(), "").unwrap();
        }),
        (Lost::Unreadable, |host| {
            let mut bytes = std::fs::read(host.file()).unwrap();
            bytes[..100].fill(7);
            std::fs::write(host.file(), bytes).unwrap();
        }),
        (Lost::Foreign, |host| {
            std::fs::remove_file(host.file()).unwrap();
            sql(&host.file(), "CREATE TABLE other(x)");
            std::fs::set_permissions(host.file(), PermissionsExt::from_mode(0o600)).unwrap();
        }),
        (Lost::NewerFormat, |host| {
            sql(&host.file(), "UPDATE auth_file SET format=format+1");
        }),
        (Lost::OtherMove, |host| {
            sql(&host.file(), "UPDATE auth_file SET move_id='another'");
        }),
        (Lost::NotPrivate, |host| {
            std::fs::set_permissions(host.file(), PermissionsExt::from_mode(0o640)).unwrap();
        }),
        (Lost::NotPrivate, |host| {
            let aside = host.root.path().join("aside");
            std::fs::rename(host.file(), &aside).unwrap();
            std::os::unix::fs::symlink(aside, host.file()).unwrap();
        }),
    ];
    for (lost, change) in cases {
        let host = Host::new().await;
        host.relocate().unwrap();
        assert_eq!(host.locate(), Place::File { voided: None });
        // The last connection has closed, so the file is complete.
        let whole = std::fs::read(host.file()).unwrap();
        let rows = prints(&host.file());
        change(&host);
        for _ in 0..2 {
            assert_eq!(host.locate(), Place::Lost(lost));
        }
        assert!(host.relocate().is_err(), "{lost:?}");
        assert_eq!(host.locate(), Place::Lost(lost));
        // The very same file again: nobody has to sign in.
        let _ = std::fs::remove_file(host.file());
        let same = host.root.path().join("same");
        std::fs::write(&same, whole).unwrap();
        put_back(&same, &host.file());
        assert_eq!(host.locate(), Place::File { voided: None }, "{lost:?}");
        assert_eq!(prints(&host.file()), rows);
    }
}

/// Its rows would sign in whoever was signed in then.
#[tokio::test]
async fn a_main_store_of_before_the_move_does_not_answer_again() {
    let host = Host::new().await;
    let earlier = host.backup(&host.main(), true);
    host.relocate().unwrap();
    put_back(&earlier, &host.main());
    for _ in 0..2 {
        assert_eq!(host.locate(), Place::Lost(Lost::Unmarked));
        assert!(host.relocate().is_err());
    }
}

/// With the mark of a backup, and without: then the start counter differs.
#[tokio::test]
async fn a_restored_file_signs_everybody_out_once() {
    for (plain, dies) in [(false, false), (false, true), (true, false), (true, true)] {
        let host = Host::new().await;
        host.relocate().unwrap();
        host.locate();
        let before = prints(&host.file());
        let copy = host.backup(&host.file(), plain);
        host.locate();
        put_back(&copy, &host.file());
        if dies {
            host.dies("locate", Step::Voided);
            assert_eq!(prints(&host.file()), before, "nothing by halves");
        }
        let Place::File {
            voided: Some(voided),
        } = host.locate()
        else {
            panic!("not recognised: plain {plain}, dies {dies}");
        };
        assert_eq!(voided.backup_at_ms, (!plain).then_some(1_766_505_600_000));
        let ended: BTreeMap<_, _> = voided.rows.into_iter().collect();
        assert_eq!((ended["sign_ins"], ended["devices"]), (2, 1));
        assert_eq!((ended["api_tokens"], ended["push_subscriptions"]), (1, 1));
        let after = prints(&host.file());
        for table in TABLES {
            let gone = [
                "user_sessions",
                "user_devices",
                "user_device_refresh_tokens",
                "user_api_tokens",
                "external_passkey_ceremonies",
                "active_client_leases",
                "capacity_waiters",
                "web_push_subscriptions",
                "web_push_subscription_capabilities",
                "automation_notification_prefs",
            ];
            if gone.contains(&table) {
                assert_eq!(after[table].0, 0, "{table}");
            } else {
                assert_eq!(after[table], before[table], "{table}");
            }
        }
        // Who signs in now stays signed in.
        sql(
            &host.file(),
            "INSERT INTO user_sessions(token_hash,session_id,user_id,expires_at_ms)
             VALUES('new','sign-in-3','aa',9999999999999)",
        );
        assert_eq!(host.locate(), Place::File { voided: None });
        let left = "SELECT count(*) FROM user_sessions";
        assert_eq!(count(&host.file(), left), 1);
    }
}

/// Without the witness a restore cannot be told, so nothing is opened or ended.
#[tokio::test]
async fn an_unknown_origin_refuses_and_ends_nothing() {
    let host = Host::new().await;
    host.relocate().unwrap();
    let before = prints(&host.file());
    let nowhere = Origins::default();
    let file = AuthFile::beside(&host.main(), &nowhere);
    assert_eq!(file.locate().unwrap(), Place::Lost(Lost::UnknownOrigin));
    assert_eq!(prints(&host.file()), before);
    assert_eq!(host.locate(), Place::File { voided: None });

    // And nothing moves without one.
    let host = Host::new().await;
    let before = prints(&host.main());
    assert!(AuthFile::beside(&host.main(), &nowhere).relocate().is_err());
    assert_eq!(host.locate(), Place::Main);
    host.untouched(&before);
}

#[tokio::test]
async fn a_move_that_fails_changes_nothing_and_shows_no_secret() {
    let failures = [
        "ALTER TABLE user_api_tokens ADD COLUMN later TEXT",
        // Refers to a user who is gone.
        "PRAGMA foreign_keys=OFF; DELETE FROM users WHERE id='aa'",
        // Against the rule of the column, which this file has as well.
        "PRAGMA ignore_check_constraints=ON; UPDATE user_devices SET name=''",
    ];
    for failure in failures {
        let host = Host::new().await;
        sql(&host.main(), failure);
        let before = prints(&host.main());
        let error = format!("{:?}", host.relocate().unwrap_err());
        assert!(!error.contains(SECRET), "{error}");
        host.untouched(&before);
        assert_eq!(host.locate(), Place::Main);
    }
}
