use super::*;

fn plan() -> Result<Plan> {
    Ok(serde_json::from_value(serde_json::json!({
        "agents": [
            {"name":"codex","provider":"codex","model":null,"effort":null,"allow_session_override":false},
            {"name":"codex-high","provider":"codex","model":"m","effort":"high","allow_session_override":false},
            {"name":"other","provider":"antigravity","model":null,"effort":null,"allow_session_override":true},
        ],
        "folders": [{"name":"Work","agent":"codex-high","defaults":[{"field":"project","value":"work"}]}],
        "usage_order": ["antigravity","codex"],
        "usage_top_bar_hidden": ["codex::group"],
    }))?)
}

fn ledger(root: &std::path::Path) -> Result<Journal> {
    let db = Journal::create(&root.join("ledger"), &root.join("witness"))?;
    Joined::install_events(&db)?;
    db.write_with(|tx| {
        super::super::super::folders::install(tx)?;
        seed(tx, "me", &Accounts::from([("codex".into(), "main".into())]))
    })?;
    Ok(db)
}

fn count(db: &Journal, table: &str) -> Result<u64> {
    db.read_with(|tx| Ok(tx.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?))
}

#[test]
fn it_is_made_once_and_goes_back() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (db, plan) = (ledger(root.path())?, plan()?);
    let go = |step| db.write_with(|tx| run(tx, "me", &plan, step));
    let new = [
        "kept: agent codex was there already",
        "new: agent codex-high",
        "left out: agent other, no account of antigravity",
        "new: defaults of folder Work",
        "new: usage bar order",
    ];
    assert_eq!(db.read_with(|tx| run(tx, "me", &plan, Step::Check))?, new);
    assert_eq!(count(&db, "service_agents")?, 1, "a check makes nothing");
    assert_eq!(go(Step::Apply)?, new);
    let again = go(Step::Apply)?;
    assert!(
        again.iter().all(|line| !line.starts_with("new")),
        "{again:?}"
    );
    assert_eq!(count(&db, "service_agents")?, 2);
    db.read_with(|tx| {
        let agent = find(tx, "me", "codex-high")?.ok_or_else(|| anyhow::anyhow!("no agent"))?;
        let folder: String = tx.query_row("SELECT id FROM service_folders", [], |r| r.get(0))?;
        let settings = serde_json::to_value(folder_defaults::read(tx, &folder)?)?;
        assert_eq!(settings[0]["value"], "work");
        assert_eq!(settings[1]["value"], agent.id);
        let body: String = tx.query_row("SELECT body FROM service_about_layout", [], |r| r.get(0))?;
        assert_eq!(
            serde_json::from_str::<Value>(&body)?,
            serde_json::json!({"usage_order":["bound-main"],"usage_top_bar_hidden":["bound-main::group"]})
        );
        Ok(())
    })?;
    assert_eq!(
        go(Step::Back)?,
        [
            "taken back: usage bar order",
            "taken back: folder Work",
            "taken back: agent codex-high"
        ]
    );
    for (table, rows) in [
        ("service_agents", 1),
        ("service_agent_receipts", 0),
        ("service_folders", 0),
        ("service_folder_defaults", 0),
        ("service_about_layout", 0),
        ("service_folder_ops", 2),
    ] {
        assert_eq!(count(&db, table)?, rows, "{table}");
    }
    assert!(go(Step::Back)?.is_empty());
    assert_eq!(go(Step::Apply)?, new, "and it can be made once more");
    Ok(())
}

#[test]
fn what_a_person_changed_since_stays() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (db, plan) = (ledger(root.path())?, plan()?);
    let go = |step| db.write_with(|tx| run(tx, "me", &plan, step));
    go(Step::Apply)?;
    db.write_with(|tx| {
        tx.execute(
            "UPDATE service_folder_defaults SET settings=replace(settings,'work','else')",
            [],
        )?;
        tx.execute("UPDATE service_about_layout SET revision=2", [])?;
        Ok(())
    })?;
    assert_eq!(
        go(Step::Back)?,
        [
            "kept: the defaults of folder Work were changed",
            "kept: agent codex-high is used or was changed"
        ]
    );
    assert_eq!(count(&db, "service_agents")?, 2);
    assert_eq!(count(&db, "service_about_layout")?, 1);
    Ok(())
}
