use super::*;

const SECRET: &str = "full 🦀 text";

fn dump(path: &Path, sql: &str) -> Vec<Vec<rusqlite::types::Value>> {
    let db = rusqlite::Connection::open(path.join("ledger.sqlite")).unwrap();
    let mut stmt = db.prepare(sql).unwrap();
    let width = stmt.column_count();
    stmt.query_map([], |r| (0..width).map(|n| r.get(n)).collect())
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

pub(super) fn whole(db: &Journal, actor: &str) {
    let mut walk = db.forget(actor, None).unwrap();
    while walk.is_some() {
        walk = db.forget(actor, walk).unwrap();
    }
}

#[test]
fn only_an_empty_reservation_is_left() {
    let (_dir, path, mut db) = fixture();
    prepared(&mut db);
    db.accept("b", "own", &input()).unwrap();
    db.accept("a", "waits", &input()).unwrap();
    db.settle("s", &claim(&db), &written()).unwrap();
    let others = "SELECT * FROM deliveries WHERE recipient<>'a'";
    let before = dump(&path, others);
    whole(&db, "a");
    assert_eq!(dump(&path, others), before);
    // The number stays taken, and a late or repeated result changes nothing.
    let (_, attempt, outcome) = db.attempt("e").unwrap().unwrap();
    assert_eq!((attempt.number, outcome), (1, Some(written())));
    assert!(db.settle("s", &attempt, &unknown()).is_err());
    assert_eq!(db.items("a", 0, 9).unwrap().len(), 1);
    assert_eq!(db.read("a", None).unwrap().unwrap().proposal.state, "");
    assert!(db.unclaimed(0, 9).unwrap().is_empty());
    assert!(db.accept("a", "i", &input()).is_err(), "no replay");
    drop(db);
    // Only the text that another actor was told remains, once.
    let bytes = fs::read(path.join("ledger.sqlite")).unwrap();
    let text = SECRET.as_bytes();
    let found = bytes.windows(text.len()).filter(|w| *w == text).count();
    assert_eq!(found, 1);
    assert!(!bytes.windows(12).any(|w| w == br#""kind":"put""#));
}

#[test]
fn a_refusal_keeps_everything() {
    let (_dir, path, mut db) = fixture();
    prepared(&mut db);
    db.write_with(|tx| {
        Ok(tx.execute_batch(
            "CREATE TABLE evidence(session TEXT); INSERT INTO evidence VALUES('a')",
        )?)
    })
    .unwrap();
    let all = "SELECT body FROM log UNION ALL SELECT payload FROM deliveries UNION ALL SELECT session FROM evidence";
    let before = dump(&path, all);
    let refused = db.erase_with(|tx, tables| {
        let [table] = tables else {
            anyhow::bail!("tables")
        };
        assert_eq!(
            (table.name.as_str(), table.columns.as_slice()),
            ("evidence", &["session".to_owned()][..])
        );
        tx.execute("DELETE FROM evidence", [])?;
        anyhow::bail!("not now") as anyhow::Result<()>
    });
    assert_eq!(refused.unwrap_err().to_string(), "not now");
    assert_eq!(dump(&path, all), before);
    // Owned rows stay out of reach of the callback.
    assert!(
        db.erase_with(|tx, _| Ok(tx.execute("DELETE FROM log", [])?))
            .is_err()
    );
    assert_eq!(dump(&path, all), before);
}

/// An actor can have any number of turns. No piece takes more than its share,
/// and wherever the process stops, its last state is whole until all is gone.
#[test]
fn a_long_actor_goes_in_pieces() {
    const TURNS: u64 = 300;
    let (_dir, path, mut db) = fixture();
    let file = path.join("ledger.sqlite");
    for n in 1..=TURNS {
        let key = format!("i{n}");
        db.accept("a", &key, &input()).unwrap();
        let mut turn = turn();
        turn.input_id.clone_from(&key);
        (turn.source_pos, turn.expected_rev) = (n, n - 1);
        let p = &mut turn.proposal;
        p.state = format!("secret {n}");
        p.messages[0].input_id = format!("m{n}");
        // Something is told to another actor now and then.
        p.messages.truncate(usize::from(n % 50 == 0));
        p.effects[0].effect_id = format!("e{n}");
        // An open timer of almost every turn.
        p.timers[0].timer.timer_id = format!("t{n}");
        p.timers[0].due_ms = 1 << 40;
        db.commit(turn).unwrap();
    }
    for n in [1, TURNS / 2, TURNS] {
        let attempt = db
            .claim("s", "a", None, &reference(&format!("e{n}")))
            .unwrap()
            .0;
        db.settle("s", &attempt, &written()).unwrap();
    }
    let left = "SELECT (SELECT count(*) FROM log WHERE actor='a'),(SELECT count(*) FROM deliveries WHERE recipient='a'),
                (SELECT count(*) FROM effects),(SELECT count(*) FROM attempts)";
    let others = dump(&path, "SELECT * FROM deliveries WHERE recipient<>'a'");
    let steps = crate::steps::count(&db).unwrap();
    let (mut walk, mut pieces, mut most) = (None, 0, 0);
    loop {
        steps.store(0, std::sync::atomic::Ordering::Relaxed);
        // Every third one is the first after a restart.
        walk = db.forget("a", walk.filter(|_| pieces % 3 > 0)).unwrap();
        most = most.max(steps.load(std::sync::atomic::Ordering::Relaxed));
        pieces += 1;
        if walk.is_none() {
            break;
        }
        let state = db.read("a", None).unwrap().unwrap().proposal.state;
        assert_eq!(state, format!("secret {TURNS}"));
    }
    assert!(pieces > 8, "{pieces}");
    assert!(most < 20_000, "{most}");
    assert_eq!(
        dump(&path, "SELECT * FROM deliveries WHERE recipient<>'a'"),
        others
    );
    // The reserved ones, and the turns that another actor was told something by.
    let count = |n| rusqlite::types::Value::Integer(n);
    assert_eq!(dump(&path, left), [[7, 3, 3, 3].map(count)]);
    let bad = dump(&path, "PRAGMA foreign_key_check");
    assert!(bad.is_empty(), "{bad:?}");
    drop(db);
    let bytes = fs::read(file).unwrap();
    assert!(!bytes.windows(7).any(|w| w == b"secret "));
}
