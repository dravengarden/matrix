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

#[test]
fn only_an_empty_reservation_is_left() {
    let (_dir, path, mut db) = fixture();
    prepared(&mut db);
    db.accept("b", "own", &input()).unwrap();
    db.accept("a", "waits", &input()).unwrap();
    db.settle("s", &claim(&db), &written()).unwrap();
    let others = "SELECT * FROM deliveries WHERE recipient<>'a'";
    let before = dump(&path, others);
    db.erase_with(&["a".into()], |_, _| Ok(())).unwrap();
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
fn a_refusal_or_an_open_attempt_keeps_everything() {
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
    let refused = db.erase_with(&["a".into()], |tx, tables| {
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
    claim(&db);
    let open = db.erase_with(&["a".into()], |tx, _| {
        Ok(tx.execute("DELETE FROM evidence", [])?)
    });
    assert_eq!(open.unwrap_err().to_string(), "an attempt has no outcome");
    assert_eq!(dump(&path, all), before);
    // Owned rows stay out of reach of the callback.
    assert!(
        db.erase_with(
            &["a".into()],
            |tx, _| Ok(tx.execute("DELETE FROM log", [])?)
        )
        .is_err()
    );
    assert_eq!(dump(&path, all), before);
}
