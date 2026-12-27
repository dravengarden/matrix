
#[test]
#[ignore = "disposable guest only"]
fn guest_setup() -> Result<()> {
    ensure!(Path::new("/run/real-program-guest").is_file());
    let root = std::env::current_dir()?;
    let path = prepare_for(&root, "codex")?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let other = root.join("second");
    fs::create_dir(&other)?;
    let second: Value = serde_json::from_slice(&fs::read(setup_account(&other, "antigravity", false)?)?)?;
    let mut a = second["account"].clone();
    a["provider_account_id"] = json!("22222222-2222-4222-8222-222222222222");
    let db = Journal::open(&root.join("ledger"), &root.join("witness"))?;
    db.write_with(|tx| {
        let binding = json!({"machine":"fixture","provider":"antigravity","account_id":a["provider_account_id"],
            "method":"google-subscription","provider_version":a["provider_version"],
            "generation_digest":a["provider_generation_digest"],"fingerprint":a["auth_contract_fingerprint"]});
        tx.execute("INSERT INTO native_logins VALUES('other','second',1,?,'person:person',0,'completed',?)",
            (binding.to_string(),format!("{:x}",Sha256::digest(b"second"))))?;
        Ok(())
    })?;
    let auth = Authority::new(db, Time);
    auth.open("other", policy(), &[], None).unwrap();
    auth.handover("other", 1, Step::OwnLogin { approval: "test".into() }).unwrap();
    auth.logged_in("other", Login {machine: "fixture".into(), generation: 1}).unwrap();
    auth.close().unwrap();
    cfg["accounts"] = json!({"other":a});
    cfg["plugins"].as_array_mut().unwrap().push(second["plugins"][1].clone());
    cfg["provider_kinds"][second["plugins"][1]["digest"].as_str().unwrap()] = json!("antigravity");
    fs::write(path, cfg.to_string())?;
    Ok(())
}
