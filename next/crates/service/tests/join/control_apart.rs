// What is wrong with one session stays with that one: the others are sent
// their prompts, and the faulty one is shown there and in the health answer.
use super::*;

impl Rig {
    async fn health(&self) -> Result<Value> {
        let (_, body) = self.host.request("/healthz", None, "").await?;
        Ok(serde_json::from_str(&body)?)
    }
    async fn erase(&mut self, session: &str) -> Result<()> {
        let ask = json!({"tag":"history","session":session});
        for n in 0..10 {
            self.pump(1000).await?;
            let row = api_reading(&self.host, &ask, "trash_kept").await?["summary"].clone();
            let item = json!({"session":session,"version":row["trash_version"],"content":row["trash_content"]});
            let ask = json!({"tag":"erase","operation":format!("erase-{n}"),"sessions":[item]});
            let head = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
            let (_, body) = self
                .host
                .request("/v1/trash", Some(&ask.to_string()), &head)
                .await?;
            if body.contains(r#""done":true"#) {
                return Ok(());
            }
        }
        anyhow::bail!("not erased")
    }
    /// The broken session says so where it is opened and in the list, which
    /// still has all the others.
    async fn seen_broken(&mut self) -> Result<()> {
        let issue = self.hist(TARGET).await?["summary"]["issue"].clone();
        assert_eq!(issue["input_id"], "dispatch", "{issue}");
        let list = self.person(json!({"tag":"list"})).await?;
        let rows = list["sessions"].as_array().context("no list")?.clone();
        let row = |s: &str| rows.iter().find(|r| r["session"] == s).cloned();
        let broken = row(TARGET).context("gone from the list")?;
        assert_eq!(broken["issue"]["input_id"], "dispatch", "{broken}");
        ensure!(row("n-a").is_some_and(|r| r["issue"].is_null()), "{list}");
        Ok(())
    }
    fn run_sql(&self, sql: &str) -> Result<()> {
        let root = self.cfg.parent().context("no root")?;
        let db = rusqlite::Connection::open(root.join("ledger/ledger.sqlite"))?;
        db.busy_timeout(Duration::from_secs(5))?;
        Ok(db.execute_batch(sql)?)
    }
    /// A new session is started and gets its prompt.
    async fn others_go_on(&mut self, name: &str) -> Result<()> {
        self.person(create(name)).await?;
        self.until("another session was held up", |r| !r.texts(name).is_empty())
            .await?;
        self.finish(name, "EndTurn").await?;
        // Its turn must be over before a restart: this account runs two.
        self.pump(500).await
    }
}

fn every(v: &mut Value) {
    for flag in [
        "agent_sessions",
        "delete_permanently",
        "draft_order",
        "drafts",
        "folder_trash",
        "folders",
        "hibernate",
        "queue_control",
        "queue_lease",
        "schedule_draft",
        "session_reload",
        "trash",
        "trash_children",
    ] {
        v[flag] = json!(true);
    }
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_reload_whose_caller_was_deleted_stops_nobody() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), every).await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    r.holds = true;
    let reload = json!({"name":"sessions.reload","input":{"session_id":TARGET}});
    let sent = r.apply("reload", reload).await?;
    assert_eq!(sent["value"]["http_status"], 202, "{sent}");
    r.finish("n-a", "EndTurn").await?;
    r.pump(1000).await?;
    r.person(json!({"tag":"trash","session":"n-a","operation":"trash"}))
        .await?;
    r.holds = false;
    r.pump(1000).await?;
    r.erase("n-a").await?;
    r.asleep(TARGET.into()).await?;
    r.pump(2000).await?;
    r.others_go_on("n-c").await?;
    // The wish ended with who had it. The next prompt starts the worker.
    ensure!(r.health().await?["dispatch_faults"].is_null());
    r.person(json!({"tag":"prompt","session":TARGET,"operation":"next","text":"next"}))
        .await?;
    r.until("the target did not go on", |r| r.texts(TARGET).len() == 2)
        .await?;
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn one_broken_session_holds_up_no_other_one() -> Result<()> {
    let person = r#"CAST('{"Person":"owner"}' AS BLOB)"#;
    let junk = "CAST('no record' AS BLOB)";
    let record = "UPDATE service_sessions SET registration=CAST('{}' AS BLOB) WHERE session='n-b';";
    let wish = |table: &str, by: &str| {
        format!(
            "INSERT OR REPLACE INTO {table}(session,epoch,operation,caller) VALUES('n-b',1,'op',{by});"
        )
    };
    let update = |by: &str| {
        format!(
            "INSERT OR REPLACE INTO service_provider_updates VALUES('n-b',1,'op',{by},'old','new',0);"
        )
    };
    let clean = "DELETE FROM service_reloads; DELETE FROM service_again; DELETE FROM service_provider_updates;
        DELETE FROM queue_edit_wakes; DELETE FROM service_idle_queue; DELETE FROM draft_timers; DELETE FROM service_drafts;
        DELETE FROM service_steers;";
    let steer = "INSERT INTO service_steers SELECT 'n-b','op',account,CAST('x' AS BLOB),'p',1,'w','t','effect','x',0,0,NULL,0,'waiting'
        FROM (SELECT json_extract(CAST(body AS TEXT),'$.binding.account') AS account FROM link_views LIMIT 1);";
    let timer = format!(
        "INSERT INTO service_drafts VALUES('n-b','d',1,{junk});
         INSERT INTO draft_timers SELECT 'n-b','d',1,1,{junk},'timer-late-1',json_extract(CAST(body AS TEXT),'$.binding.account') FROM link_views LIMIT 1;"
    );
    // The record of a session, alone and with work of every kind waiting for
    // it, and each kind of work with a row that cannot be read.
    let all = [
        wish("service_reloads", person),
        wish("service_again", person),
        update(person),
        steer.into(),
        "INSERT INTO queue_edit_wakes VALUES('n-b','owner');
         INSERT INTO service_idle_queue VALUES('n-b',1);"
            .into(),
        timer.clone(),
    ]
    .concat();
    let cases = [
        ("record", format!("{record}{all}"), true),
        ("reload", wish("service_reloads", junk), false),
        ("again", wish("service_again", junk), false),
        ("update", update(junk), false),
        ("timer", timer, false),
        ("steer", steer.into(), false),
        (
            "view",
            format!(
                "UPDATE link_views SET body={junk} WHERE session='n-b';{}",
                wish("service_reloads", person)
            ),
            false,
        ),
    ];
    for (case, sql, shown) in cases {
        broken(case, &sql, clean, shown)
            .await
            .with_context(|| case.to_owned())?;
    }
    Ok(())
}

async fn broken(case: &str, sql: &str, clean: &str, shown: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), every).await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    let (record, view): (Vec<u8>, Vec<u8>) = {
        let path = r.cfg.parent().context("no root")?;
        let db = rusqlite::Connection::open(path.join("ledger/ledger.sqlite"))?;
        db.query_row(
            "SELECT registration,body FROM service_sessions JOIN link_views USING(session) WHERE session='n-b'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?
    };
    r.restart(sql).await?;
    r.others_go_on("n-c").await.context("the others")?;
    let health = r.health().await?["dispatch_faults"].clone();
    if shown {
        assert_eq!(health["sessions"], 1, "{health}");
    }
    if matches!(case, "record" | "view") {
        r.seen_broken().await?;
    }
    // A wish that nobody can read ends, and the next prompt is not held up.
    if case == "again" {
        ensure!(health.is_null(), "{health}");
        let issue = r.hist(TARGET).await?["summary"]["issue"].clone();
        ensure!(issue.is_null(), "{issue}");
    }
    let quoted = |bytes| anyhow::Ok(String::from_utf8(bytes)?.replace('\'', "''"));
    let (record, view) = (quoted(record)?, quoted(view)?);
    r.restart(&format!(
        "UPDATE service_sessions SET registration=CAST('{record}' AS BLOB) WHERE session='n-b';
         UPDATE link_views SET body=CAST('{view}' AS BLOB) WHERE session='n-b';{clean}"
    ))
    .await
    .context("the repair")?;
    let health = r.health().await?;
    ensure!(health["dispatch_faults"].is_null(), "{health}");
    r.person(json!({"tag":"prompt","session":TARGET,"operation":"next","text":"next"}))
        .await?;
    r.until("the healed session did not go on", |r| {
        r.texts(TARGET).len() == 2
    })
    .await
    .context("the repaired one")?;
    r.host.stop().await
}

/// Its turn ends while nobody can read its record, and no step of a pass has
/// anything to do with it.
#[tokio::test]
#[ignore = "staged service"]
async fn a_running_session_that_cannot_be_read_is_shown() -> Result<()> {
    for (table, column) in [("link_views", "body"), ("service_sessions", "registration")] {
        let root = tempfile::tempdir()?;
        let mut r = pair(root.path(), every).await?;
        r.run_sql(&format!(
            "CREATE TABLE kept AS SELECT {column} AS b FROM {table} WHERE session='n-b';
             UPDATE {table} SET {column}=CAST('no record' AS BLOB) WHERE session='n-b';"
        ))?;
        r.finish(TARGET, "EndTurn").await?;
        r.pump(2500).await?;
        let health = r.health().await?["dispatch_faults"].clone();
        ensure!(
            health["sessions"] == 1 && health["steps"].to_string().contains("line"),
            "{table}: {health}"
        );
        assert_eq!(health["marks"].as_array().map(Vec::len), Some(1));
        ensure!(!health.to_string().contains(TARGET), "{health}");
        r.seen_broken().await?;
        r.run_sql(&format!(
            "UPDATE {table} SET {column}=(SELECT b FROM kept) WHERE session='n-b'; DROP TABLE kept;"
        ))?;
        r.pump(1500).await?;
        let health = r.health().await?;
        ensure!(health["dispatch_faults"].is_null(), "{table}: {health}");
        r.host.stop().await?;
    }
    Ok(())
}

/// Only an appointment that cannot be read itself is given up.
#[tokio::test]
#[ignore = "staged service"]
async fn an_appointment_outlives_a_moment_without_its_session() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), every).await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    let due = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis() as u64
        + 1000;
    r.run_sql(&format!(
        r#"CREATE TABLE kept AS SELECT registration AS b FROM service_sessions WHERE session='n-b';
        UPDATE service_sessions SET registration=CAST('no record' AS BLOB) WHERE session='n-b';
        INSERT INTO service_drafts VALUES('n-b','d',1,CAST('{{"text":"later"}}' AS BLOB));
        INSERT INTO draft_timers SELECT 'n-b','d',1,{due},CAST('{{"fire_at_ms":{due},"delivery":"back"}}' AS BLOB),
            'timer-1',json_extract(CAST(body AS TEXT),'$.binding.account') FROM link_views LIMIT 1;"#
    ))?;
    r.pump(3000).await?;
    r.run_sql("UPDATE service_sessions SET registration=(SELECT b FROM kept) WHERE session='n-b'; DROP TABLE kept;")?;
    r.until("the appointment was lost", |r| {
        r.texts(TARGET) == ["keep", "later"]
    })
    .await?;
    r.host.stop().await
}

/// A report about an account is not skipped: it may say that the account is
/// used up. So its sessions wait, and that is shown.
#[tokio::test]
#[ignore = "staged service"]
async fn an_account_that_waits_for_its_reports_is_shown() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), every).await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    r.run_sql(
        "INSERT INTO link_reports(scope,body) SELECT json_extract(CAST(body AS TEXT),'$.binding.account'),
         CAST('no report' AS BLOB) FROM link_views LIMIT 1;",
    )?;
    r.pump(2500).await?;
    let health = r.health().await?["dispatch_faults"].clone();
    assert_eq!(health["whole"], json!(["reports"]), "{health}");
    r.restart("DELETE FROM link_reports WHERE body=CAST('no report' AS BLOB);")
        .await?;
    r.others_go_on("n-c").await?;
    r.pump(1500).await?;
    let health = r.health().await?;
    ensure!(health["dispatch_faults"].is_null(), "{health}");
    r.host.stop().await
}

/// A new version may not read the record of a session at rest. No Machine
/// tells anything of it, and no step of a pass has anything to do with it.
#[tokio::test]
#[ignore = "staged service"]
async fn a_session_at_rest_that_cannot_be_read_is_shown() -> Result<()> {
    for (table, column) in [("link_views", "body"), ("service_sessions", "registration")] {
        let root = tempfile::tempdir()?;
        let mut r = pair(root.path(), every).await?;
        r.finish(TARGET, "EndTurn").await?;
        r.pump(1000).await?;
        ensure!(r.health().await?["dispatch_faults"].is_null());
        r.restart(&format!(
            "CREATE TABLE kept AS SELECT {column} AS b FROM {table} WHERE session='n-b';
             UPDATE {table} SET {column}=CAST('no record' AS BLOB) WHERE session='n-b';"
        ))
        .await?;
        let mut health = Value::Null;
        for _ in 0..20 {
            r.pump(250).await?;
            health = r.health().await?;
            if health["records_checked"] == true {
                break;
            }
        }
        assert_eq!(health["records_checked"], true, "{health}");
        assert_eq!(health["dispatch_faults"]["sessions"], 1, "{health}");
        r.run_sql(&format!(
            "UPDATE {table} SET {column}=(SELECT b FROM kept) WHERE session='n-b'; DROP TABLE kept;"
        ))?;
        r.pump(2500).await?;
        let health = r.health().await?;
        ensure!(health["dispatch_faults"].is_null(), "{table}: {health}");
        r.host.stop().await?;
    }
    Ok(())
}
