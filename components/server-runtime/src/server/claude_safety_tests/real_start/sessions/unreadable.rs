//! The row that the main Store still has of a moved session cannot be read.
use super::*;

/// As damage of the file does it, past the checks and fences of the table.
fn damage(dir: &Path, column: &str, text: &str) {
    let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
    db.execute_batch("PRAGMA ignore_check_constraints=ON")
        .unwrap();
    let fences: Vec<(String, String)> = {
        let query =
            "SELECT name, sql FROM sqlite_schema WHERE type='trigger' AND tbl_name='sessions'";
        let mut query = db.prepare(query).unwrap();
        let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
        rows.unwrap().collect::<Result<_, _>>().unwrap()
    };
    for (name, _) in &fences {
        db.execute_batch(&format!("DROP TRIGGER {name}")).unwrap();
    }
    let change = format!("UPDATE sessions SET {column}=?1 WHERE id=?2");
    assert_eq!(db.execute(&change, [text, MOVED]).unwrap(), 1);
    for (_, fence) in &fences {
        db.execute_batch(fence).unwrap();
    }
}

/// Its actor has the current queue, so the old one matters to nobody. Without the
/// environment of the session its actor does not begin.
#[test]
fn an_actor_needs_only_the_environment_of_the_old_row() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, true));
    process(async {
        let controller = runs(dir, &machine).await;
        shifts(&controller, dir, "home").await;
        controller.end(End::Release).await;
    });
    gone(dir);
    damage(dir, "queue", r#"[{"secret":"#);
    let reported = async |controller: &HubController| {
        let incidents = controller.store().runtime_incidents(50).await.unwrap();
        let of_rows =
            |it: &&crate::store::RuntimeIncident| it.classification == "session_row_unreadable";
        incidents.iter().filter(of_rows).count()
    };
    process(async {
        let controller = runs(dir, &machine).await;
        let hub = controller.hub();
        assert!(hub.is_actor_session(MOVED) && !hub.is_left_out(MOVED));
        assert_eq!(items(&controller), waiting());
        assert_eq!(reported(&controller).await, 0);
        controller.end(End::Release).await;
    });
    gone(dir);
    damage(dir, "execution_binding", r#"{"secret":"#);
    process(async {
        let controller = runs(dir, &machine).await;
        let hub = controller.hub();
        assert!(hub.is_left_out(MOVED) && !hub.is_actor_session(MOVED));
        assert!(hub.actor_may_act(MOVED).is_err());
        assert!(!hub.is_left_out(OTHER));
        assert_eq!(reported(&controller).await, 1);
        nothing_leaves(&machine, 0).await;
        controller.end(End::Release).await;
    });
}
