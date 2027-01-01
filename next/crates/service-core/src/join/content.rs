//! One number for all that a session holds. The triggers below raise it with
//! every write to a row that would go with the session, whoever wrote it. The
//! rows are found by the same table as in `purge`, so none has to remember it.
//! The number lives in this connection. After a restart it is another one, and
//! what a page was shown before that is no longer good for a deletion.
//! The same write begins the waiting time in the Trash again, in one commit
//! with it, so no restart and no sweep can come between the two.
use super::purge::{QUIET, Rule, TABLES};
use super::*;
use rusqlite::{OptionalExtension, Transaction};

/// The journal's own tables, and whose rows they are.
const JOURNAL: [(&str, &str); 5] = [
    ("log", "SELECT substr(row.actor,instr(row.actor,':')+1)"),
    (
        "deliveries",
        "SELECT substr(row.recipient,instr(row.recipient,':')+1)",
    ),
    (
        "effects",
        "SELECT substr(actor,instr(actor,':')+1) FROM log WHERE receipt=row.receipt",
    ),
    ("attempts", "SELECT row.destination"),
    (
        "interruptions",
        "SELECT substr(recipient,instr(recipient,':')+1) FROM deliveries WHERE id=row.held_input",
    ),
];
/// Of the whole ledger, and of no session.
#[cfg(test)]
pub(super) const WHOLE: [&str; 4] = ["home", "snapshots", "reviews", "backup_history"];

const FIRST: &str = "(random()&4503599627370495)";

/// The sessions that a row of this table belongs to.
fn owners(table: &str) -> Option<String> {
    if let Some((_, sql)) = JOURNAL.iter().find(|(name, _)| *name == table) {
        return Some((*sql).to_owned());
    }
    match TABLES.iter().find(|(name, _)| *name == table)?.1 {
        Rule::Own(columns) => Some(
            columns
                .iter()
                .map(|c| format!("SELECT row.{c}"))
                .collect::<Vec<_>>()
                .join(" UNION ALL "),
        ),
        Rule::Where(_, whose) | Rule::Apart(whose) => Some(whose.to_owned()),
        Rule::Not => None,
    }
}

fn watch(tables: &[ledger::Table]) -> String {
    let waits = tables.iter().any(|t| t.name == "service_trash_moves");
    let mut sql = "CREATE TEMP TABLE IF NOT EXISTS service_content(session TEXT PRIMARY KEY,version INTEGER NOT NULL);".to_owned();
    if !tables.iter().any(|t| t.name == "service_sessions") {
        return sql;
    }
    if tables.iter().any(|t| t.name == "service_closed") {
        delivery::fences(&mut sql);
    }
    // Something was written without being seen, before this or by a new table.
    sql += &format!(
        "DELETE FROM service_content;
         INSERT INTO service_content SELECT session,{FIRST} FROM service_sessions;
         CREATE TEMP TRIGGER content_first AFTER INSERT ON main.service_sessions BEGIN
         INSERT INTO service_content SELECT new.session,{FIRST} WHERE new.session NOT IN (SELECT session FROM service_content); END;
         CREATE TEMP TRIGGER content_last AFTER DELETE ON main.service_sessions BEGIN
         DELETE FROM service_content WHERE session=old.session; END;"
    );
    for table in tables {
        let name = &table.name;
        let Some(owners) = owners(name) else { continue };
        let raise = |row: &str| {
            let owners = owners.replace("row.", &format!("{row}."));
            let again = if waits {
                format!(
                    "UPDATE service_trash_moves SET waited=0 WHERE waited>0 AND session IN ({owners});"
                )
            } else {
                String::new()
            };
            format!(
                "UPDATE service_content SET version=version+1 WHERE session IN ({owners});{again}"
            )
        };
        let (new, old) = (raise("new"), raise("old"));
        let differs = table
            .columns
            .iter()
            .filter(|c| !QUIET.contains(&(name.as_str(), c.as_str())))
            .map(|c| format!("old.\"{c}\" IS NOT new.\"{c}\""))
            .collect::<Vec<_>>()
            .join(" OR ");
        sql += &format!(
            "CREATE TEMP TRIGGER \"content_new_{name}\" AFTER INSERT ON main.\"{name}\" BEGIN {new} END;
             CREATE TEMP TRIGGER \"content_old_{name}\" AFTER DELETE ON main.\"{name}\" BEGIN {old} END;
             CREATE TEMP TRIGGER \"content_set_{name}\" AFTER UPDATE ON main.\"{name}\" WHEN {differs} BEGIN {old} {new} END;"
        );
    }
    sql
}

pub(super) fn install(db: &Journal) -> Result<()> {
    db.watch(watch, Some("service_content"))
}

/// What the session holds now, as one number. None: nobody can say.
pub(super) fn version(tx: &Transaction<'_>, s: &str) -> Result<Option<u64>> {
    // A read has a connection of its own, without the table.
    if let Some(known) = ledger::mark(s) {
        return Ok(known);
    }
    if !tx
        .prepare("SELECT 1 FROM sqlite_temp_schema WHERE name='service_content'")?
        .exists([])?
    {
        return Ok(None);
    }
    Ok(tx
        .query_row(
            "SELECT version FROM service_content WHERE session=?",
            [s],
            |r| r.get(0),
        )
        .optional()?)
}

#[cfg(test)]
mod tests {
    use super::super::purge::tests::Shelf;
    use super::*;
    use rusqlite::Connection;

    /// What a row of `a` has in this column, or any value that fits.
    fn value(table: &str, column: &str, kind: &str) -> String {
        let a = "'a'";
        let of = match (table, column) {
            ("log", "actor") | ("deliveries", "recipient") => "'steer:a'",
            ("effects", "receipt") | ("interruptions", "held_input") => "1",
            ("service_invalid_events", "issue") => "1",
            ("push_queue", "body") => "CAST('{\"session\":\"a\"}' AS BLOB)",
            ("link_private", "raw") => "'{\"frame\":{\"session_id\":\"a\"}}'",
            ("reader_cache", "owner" | "key") => "'k'",
            ("hidden_calls" | "agent_image_rounds", "call") => "'call'",
            ("agent_call_wait", "attempt")
            | ("link_targets", "id")
            | ("service_reasked", "answer")
            | ("service_checkpoints", "effect") => "'t'",
            _ => "",
        };
        let own = match TABLES.iter().find(|(name, _)| *name == table) {
            Some((_, Rule::Own(columns))) => columns.first() == Some(&column),
            Some((_, Rule::Where(..) | Rule::Apart(_))) => ["session", "parent"].contains(&column),
            _ => table == "attempts" && column == "destination",
        };
        match kind {
            _ if !of.is_empty() => of.into(),
            _ if own => a.into(),
            "INTEGER" | "REAL" => "77".into(),
            "BLOB" => "x'77'".into(),
            _ => "'77'".into(),
        }
    }
    fn number(db: &Connection, s: &str) -> Result<Option<u64>> {
        Ok(db
            .query_row(
                "SELECT version FROM service_content WHERE session=?",
                [s],
                |r| r.get(0),
            )
            .optional()?)
    }
    /// All tables of every release, with what the rows of `a` lead through.
    fn ledger() -> Result<(tempfile::TempDir, Connection, Vec<ledger::Table>)> {
        let (dir, db) = super::super::return_check::reference()?;
        db.execute_batch(
            "PRAGMA foreign_keys=OFF; PRAGMA ignore_check_constraints=ON; PRAGMA recursive_triggers=ON;",
        )?;
        let names = db
            .prepare(
                "SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite%'",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        let mut tables = Vec::new();
        for name in names {
            let columns = db
                .prepare("SELECT name FROM pragma_table_info(?)")?
                .query_map([&name], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            tables.push(ledger::Table { name, columns });
        }
        db.execute_batch(
            "INSERT INTO service_sessions VALUES('a',x''),('b',x'');
             INSERT INTO log VALUES(1,'session:a',1,'i',1,x'');
             INSERT INTO deliveries(id,recipient,input_id,payload,due_at_ms) VALUES(1,'session:a','i',x'',0);
             INSERT INTO attempts VALUES('t','s',1,'a',0,1,NULL);
             INSERT INTO service_unbound VALUES(1,'a','w',1);
             INSERT INTO agent_calls(call,caller,child,operation,input_digest,purpose,account,prompt,text_digest,created_ms,state,notice)
             VALUES('call','a','c','o','','task','','','',0,'finished','');
             INSERT INTO reader_sources VALUES('k','k','a');",
        )?;
        Ok((dir, db, tables))
    }

    /// Every write to every table that has anything of a session, by whoever.
    #[test]
    fn no_write_to_any_table_is_missed() -> Result<()> {
        let (_dir, db, tables) = ledger()?;
        db.execute_batch(&watch(&tables))?;
        assert!(tables.len() > 130, "{}", tables.len());
        let (mut open, mut seen) = (Vec::new(), 0);
        for table in &tables {
            let name = &table.name;
            let free = match TABLES.iter().find(|(known, _)| known == name) {
                Some((_, Rule::Not)) => true,
                Some((_, Rule::Apart(_))) => {
                    ["service_orders", "service_uploads", "service_deletions"]
                        .contains(&name.as_str())
                }
                _ => WHOLE.contains(&name.as_str()),
            };
            // `service_sessions` makes the number itself.
            if free || name == "service_sessions" {
                continue;
            }
            seen += 1;
            let kinds = db
                .prepare("SELECT type FROM pragma_table_info(?)")?
                .query_map([name], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            let values: Vec<String> = table
                .columns
                .iter()
                .zip(&kinds)
                .map(|(c, k)| value(name, c, k))
                .collect();
            db.execute_batch("SAVEPOINT one")?;
            db.execute(&format!("DELETE FROM \"{name}\""), [])?;
            let mut last = (number(&db, "a")?, number(&db, "b")?);
            let mut raised = |what: String| -> Result<()> {
                let now = (number(&db, "a")?, number(&db, "b")?);
                if !what.is_empty() && (now.0 <= last.0 || now.1 != last.1) {
                    open.push(format!("{what} {name}"));
                }
                last = now;
                Ok(())
            };
            let insert = format!("INSERT INTO \"{name}\" VALUES({})", values.join(","));
            db.execute(&insert, []).with_context(|| insert.clone())?;
            raised("insert".into())?;
            // The deletion finds the same row.
            if let Some((_, rule)) = TABLES.iter().find(|(known, _)| known == name) {
                let find = match rule {
                    Rule::Own(columns) => format!("{}=?1", columns[0]),
                    Rule::Where(sql, _) => (*sql).to_owned(),
                    _ => "?1 IS NOT NULL".into(),
                };
                let found: u64 = db.query_row(
                    &format!("SELECT count(*) FROM {name} WHERE {find}"),
                    ["a"],
                    |r| r.get(0),
                )?;
                assert_eq!(found, 1, "{name}");
            }
            for (column, kind) in table.columns.iter().zip(&kinds) {
                if QUIET.contains(&(name.as_str(), column.as_str())) {
                    continue;
                }
                let other = match kind.as_str() {
                    "INTEGER" | "REAL" => "78",
                    "BLOB" => "x'78'",
                    _ => "'78'",
                };
                db.execute_batch("SAVEPOINT two")?;
                db.execute(&format!("UPDATE \"{name}\" SET \"{column}\"={other}"), [])?;
                raised(format!("{column} of"))?;
                db.execute_batch("ROLLBACK TO two; RELEASE two")?;
                raised(String::new())?;
            }
            db.execute(&format!("DELETE FROM \"{name}\""), [])?;
            raised("delete".into())?;
            db.execute_batch("ROLLBACK TO one; RELEASE one")?;
        }
        assert!(seen > 90, "{seen}");
        assert!(open.is_empty(), "{open:?}");
        // The wait alone is no change, and neither is a write that changes nothing.
        db.execute_batch(
            "INSERT INTO service_trash_moves VALUES('a',1,1,NULL,0);
             INSERT INTO service_drafts VALUES('a','d',1,x'01');",
        )?;
        let before = number(&db, "a")?;
        db.execute_batch(
            "UPDATE service_trash_moves SET waited=9; UPDATE service_drafts SET body=x'01';",
        )?;
        assert_eq!(number(&db, "a")?, before);
        Ok(())
    }

    #[test]
    fn a_row_that_another_one_replaces_counts() -> Result<()> {
        let shelf = Shelf::new()?;
        for s in ["a", "b", "c"] {
            shelf.add(s, &json!([]), &json!([]))?;
        }
        shelf.run("INSERT INTO service_continuations VALUES('a','c')")?;
        let plan = shelf.plan(&["a"])?;
        // `c` can be continued only once, so the row of `a` goes unnamed.
        shelf.run("INSERT OR REPLACE INTO service_continuations VALUES('b','c')")?;
        assert_eq!(shelf.erase_as("one", &plan)?.gone.len(), 0);
        assert_eq!(shelf.left()?, ["a", "b", "c"]);
        Ok(())
    }

    #[test]
    fn what_came_after_the_question_stays() -> Result<()> {
        let draft = "INSERT INTO service_drafts VALUES('child','late',1,x'01')";
        type Write<'a> = &'a dyn Fn(&Shelf) -> Result<()>;
        let writes: [Write<'_>; 5] = [
            &|shelf| shelf.run(draft),
            // The journal writes this one itself.
            &|shelf| {
                let input = serde_json::from_value(json!({"tag":"message","payload":"more"}))?;
                shelf.db().accept("steer:child", "two", &input).map(|_| ())
            },
            &|shelf| shelf.run("UPDATE service_activity SET title='another' WHERE session='child'"),
            &|shelf| shelf.run("DELETE FROM service_activity WHERE session='child'"),
            // A table that came later: nobody saw its first row.
            &|shelf| {
                shelf.db().write_with(|tx| {
                    super::super::transfer::install(tx)?;
                    tx.execute(
                        "INSERT INTO service_link_uploads VALUES('owner','child','d',1)",
                        [],
                    )?;
                    Ok(())
                })
            },
        ];
        for (n, write) in writes.into_iter().enumerate() {
            let shelf = Shelf::new()?;
            for s in ["child", "other", "parent"] {
                shelf.add(s, &json!([]), &json!([]))?;
            }
            shelf.run("INSERT INTO service_activity(session,created,changed,title) VALUES('child',0,0,'one')")?;
            let plan = shelf.plan(&["child", "parent"])?;
            write(&shelf)?;
            let answer = shelf.erase_as("one", &plan)?;
            assert_eq!(answer.done, Some(false), "{n}");
            assert!(answer.kept[0].reason.contains("changed since"), "{n}");
            assert_eq!(shelf.left()?, ["child", "other", "parent"]);
            if n == 1 {
                continue; // It waits for that one now.
            }
            // Seen as it is now, it goes, and the number of it goes too.
            assert_eq!(shelf.erase(&["child", "parent"])?, ["child", "parent"]);
            assert_eq!(shelf.db().read_with(|tx| version(tx, "child"))?, None);
        }
        Ok(())
    }

    #[test]
    fn a_restart_makes_what_was_shown_old() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (path, witness) = (dir.path().join("ledger"), dir.path().join("witness"));
        let read = |db: &Journal| db.read_with(|tx| version(tx, "a"));
        let db = Journal::create(&path, &witness)?;
        Joined::install_events(&db)?;
        db.write_with(|tx| Ok(tx.execute_batch("INSERT INTO service_sessions VALUES('a',x'')")?))?;
        let before = read(&db)?;
        assert!(before.is_some());
        let waited = |db: &Journal| {
            db.read_with(|tx| {
                Ok(
                    tx.query_row("SELECT waited FROM service_trash_moves", [], |r| {
                        r.get::<_, u64>(0)
                    })?,
                )
            })
        };
        db.write_with(|tx| Ok(tx.execute_batch("INSERT INTO service_trash VALUES('a',1); INSERT INTO service_trash_moves VALUES('a',1,1,NULL,0); UPDATE service_trash_moves SET waited=7")?))?;
        drop(db);
        let db = Journal::open(&path, &witness)?;
        assert_eq!(read(&db)?, None);
        Joined::install_events(&db)?;
        assert!(read(&db)?.is_some_and(|now| Some(now) != before));
        // Its waiting time goes on, until something is written to it.
        assert_eq!(waited(&db)?, 7);
        db.write_with(|tx| {
            Ok(tx.execute_batch("INSERT INTO service_drafts VALUES('a','late',1,x'01')")?)
        })?;
        assert_eq!(waited(&db)?, 0);
        // Nothing of this is in the file, where an older release would find it.
        assert!(
            db.read_with(|tx| Ok(tx
                .prepare(
                    "SELECT 1 FROM main.sqlite_schema WHERE name LIKE '%content%' OR type='trigger'"
                )?
                .exists([])?))
                .is_ok_and(|found| !found)
        );
        Ok(())
    }
}
