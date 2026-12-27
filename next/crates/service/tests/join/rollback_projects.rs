// Run with the installed release, a staged candidate Pack and a disposable ledger.
use super::*;

async fn history(host: &Process, session: &str, expected: &[&str]) -> Result<Value> {
    let page = api(host, &json!({"tag":"history","session":session})).await?;
    let texts: Vec<_> = page["items"]
        .as_array()
        .context("missing history")?
        .iter()
        .map(|item| item["text"].as_str().unwrap())
        .collect();
    assert_eq!(texts, expected, "{session}");
    Ok(page["summary"].clone())
}

pub(crate) async fn check(install: &Path) -> Result<()> {
    let root = tempfile::tempdir()?;
    let root = root.path();
    let binary = install.join("bin/service");
    let previous = initialize_account(
        root,
        "codex",
        true,
        &binary,
        &install.join("share/matrix-next/session"),
    )?;
    let page = install.join("share/matrix-next/page");
    let mut installed: Value = serde_json::from_slice(&fs::read(&previous)?)?;
    installed["page"] = json!(page);
    fs::write(&previous, installed.to_string())?;
    let original = fs::read(&previous)?;
    let mut config: Value = serde_json::from_slice(&original)?;
    assert!(config.get("projects").is_none());
    let old = Process::start_with(&previous, &binary).await?;
    let create = json!({
        "tag":"create","operation":"one","provider":"codex","session":"n-before","first":"legacy"
    });
    api(&old, &create).await?;
    old.stop().await?;
    let legacy = registration(root, "n-before")?;

    // A binary upgrade alone must accept the exact previous configuration.
    let host = Process::start(&previous).await?;
    for (route, file) in [
        ("/", "index.html"),
        ("/app.js", "app.js"),
        ("/app.css", "app.css"),
    ] {
        assert_eq!(
            host.http(route, None).await?,
            (200, fs::read_to_string(page.join(file))?)
        );
    }
    history(&host, "n-before", &["legacy"]).await?;
    host.stop().await?;

    let staged = PathBuf::from(std::env::var("SESSION_FIXTURE")?).canonicalize()?;
    config["plugins"][0]["directory"] = json!(staged);
    config["plugins"][0]["digest"] = json!(Directory::read(&staged)?.digest());
    add_placement(root, &mut config, false, "antigravity")?;
    config["additional_origins"] = json!(["https://second.test"]);
    config["projects"] = json!([{"name":"demo","machine":"fixture","source_path":"/source"}]);
    let next = root.join("next.json");
    fs::write(&next, config.to_string())?;
    let host = Process::start(&next).await?;
    let sessions = [
        ("n-project", "codex", UUID),
        ("n-google", "antigravity", SECOND),
    ];
    for (s, provider, id) in sessions {
        let create = json!({
            "tag":"create","provider":provider,"session":s,"operation":"one","project":"demo","first":s
        });
        scoped(&host, id, &create).await?;
        scoped(
            &host,
            id,
            &json!({"tag":"prompt","session":s,"operation":"two","text":"queued"}),
        )
        .await?;
        assert_eq!(history(&host, s, &[s, "queued"]).await?["project"], "demo");
    }
    host.stop().await?;
    assert_eq!(fs::read(&previous)?, original);
    let mut incompatible: Value = serde_json::from_slice(&original)?;
    incompatible["additional_origins"] = json!(["https://second.test"]);
    fs::write(&previous, incompatible.to_string())?;
    assert!(Process::start_with(&previous, &binary).await.is_err());
    fs::write(&previous, original)?;
    let old = Process::start_with(&previous, &binary).await?;
    for (s, _, _) in sessions {
        let summary = history(&old, s, &[s, "queued"]).await?;
        assert_eq!(summary["start"]["tag"], "held", "{summary}");
        let reason = summary["start"]["reason"].as_str().context("hold reason")?;
        assert!(reason.contains("another account"), "{summary}");
        let blocked = json!({
            "tag":"prompt","session":s,"operation":"forbidden","text":"must not reach legacy cwd"
        });
        let refusal = api(&old, &blocked).await.unwrap_err();
        assert!(
            refusal.to_string().contains("belongs to another account"),
            "{refusal}"
        );
    }
    api(
        &old,
        &json!({"tag":"prompt","session":"n-before","operation":"two","text":"after"}),
    )
    .await?;
    old.stop().await?;
    assert_eq!(registration(root, "n-before")?, legacy);
    let host = Process::start(&next).await?;
    history(&host, "n-before", &["legacy", "after"]).await?;
    for (s, _, _) in sessions {
        assert_eq!(history(&host, s, &[s, "queued"]).await?["project"], "demo");
    }
    host.stop().await
}
