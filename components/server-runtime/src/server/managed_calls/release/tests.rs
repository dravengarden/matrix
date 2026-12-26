use super::*;

fn fixture() -> Claim {
    let commit = "a".repeat(40);
    Claim {
        purpose: PURPOSE.into(),
        digest: fixed(&commit, "request").unwrap().digest(),
        commit,
        tree: "b".repeat(40),
        base: "c".repeat(40),
        parent: "session".into(),
        call: "call".into(),
        requester: "claude-code".into(),
        provider: "codex".into(),
        preset: "astra-6-3-medium".into(),
        document: "rules".into(),
    }
}

#[test]
fn review_record_closed_request_and_durable_tree_refusal() -> Result<()> {
    let mut claim = fixture();
    let mut args = json!({"purpose":PURPOSE,"commit":claim.commit});
    let Some(Action::Start {
        request,
        provider,
        preset,
        ..
    }) = action(&args, "request")
    else {
        panic!()
    };
    assert_eq!(request.instruction, PROMPT);
    assert_eq!(provider, "auto");
    assert!(preset.is_none());
    args["instruction"] = json!("override");
    assert!(action(&args, "request").is_none());
    assert!(fixed("main", "request").is_err());
    let dir = tempfile::tempdir()?;
    claim.reserve(dir.path())?;
    assert!(claim.reserve(dir.path()).is_err());
    claim.commit = "e".repeat(40);
    assert!(claim.reserve(dir.path()).is_err());
    claim.tree = "f".repeat(40);
    claim.reserve(dir.path())?;
    Ok(())
}

#[test]
fn review_record_exact_completed_verdict() -> Result<()> {
    let mut c = fixture();
    let mut r: Record = serde_json::from_value(json!({
        "schema":1,"call_id":c.call,"request_id":"request","request_digest":c.digest,
        "provider":c.provider,"purpose":"review","access":"read-only","labels":{(LABEL):c.commit},
        "placement":{"service_id":"service","parent_session_id":c.parent,"parent_revision":"r",
            "machine_id":"machine","workspace_id":"project","cwd":"/project"},
        "child_session_id":"child","state":"completed","revision":5,"created_at_ms":1,"updated_at_ms":2,
        "configuration":{"model":"gpt-6.3-astra"},"provider_generation_digest":"generation",
        "preset":c.preset,"input_revision":c.revision(),"result":null
    }))?;
    r.provider_account_id = Some(Default::default());
    let mut v =
        json!({"review_complete":true,"verdict":"approve","summary":"checked","findings":[]});
    r.result = Some(json!({"release":c.binding(&r)?,"text":v.to_string(),"truncated":false}));
    assert_eq!(c.evidence(&r)?["tree"], c.tree);
    for severity in ["high", "critical", "unknown"] {
        v["findings"] = json!([{"severity":severity,"title":"wrong","body":"details"}]);
        assert!(approved(&v.to_string()).is_err());
    }
    v["findings"] = json!([]);
    v["verdict"] = json!("needs-attention");
    assert!(approved(&v.to_string()).is_err());
    v["review_complete"] = json!(false);
    v["verdict"] = json!("approve");
    assert!(approved(&v.to_string()).is_err());
    c.requester = "codex-other".into();
    assert!(c.binding(&r).is_err());
    c.requester = "claude-code".into();
    r.state = State::Failed;
    assert!(c.evidence(&r).is_err());
    r.state = State::Completed;
    c.document.push('!');
    assert!(c.evidence(&r).is_err());
    Ok(())
}

#[tokio::test]
async fn review_record_fetches_remote_only_and_detects_rewrites() -> Result<()> {
    let repo = tempfile::tempdir()?;
    let git = |args: &[&str]| -> Result<String> {
        let output = std::process::Command::new("git")
            .current_dir(repo.path())
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args([
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args)
            .output()?;
        ensure!(output.status.success(), "fixture failed");
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    };
    git(&["init", "-q", "-b", "main"])?;
    let view = repo.path().join("actors/upgrade-overview");
    fs::create_dir_all(&view)?;
    for file in ["rules.ts", "plugins.ts"] {
        fs::write(view.join(file), "initial")?;
    }
    git(&["add", "."])?;
    git(&["commit", "-qm", "base"])?;
    let p = Policy {
        remote: repo.path().to_str().unwrap().into(),
        approved_base: git(&["rev-parse", "HEAD"])?,
        controller_uid: 1,
        reader_uid: 2,
    };
    fs::write(view.join("rules.ts"), "candidate")?;
    git(&["commit", "-qam", "rules"])?;
    let id = git(&["rev-parse", "HEAD"])?;
    fs::write(view.join("rules.ts"), "local edit")?;
    let (tree, doc) = capture::from_remote(tempfile::tempdir()?.path(), &p, &id).await?;
    assert_eq!(tree, git(&["rev-parse", "HEAD^{tree}"])?);
    assert!(doc.contains("candidate") && !doc.contains("local edit"));
    fs::write(view.join("worker.ts"), "outside")?;
    git(&["add", "."])?;
    git(&["commit", "-qm", "outside"])?;
    for commit in [id, git(&["rev-parse", "HEAD"])?] {
        assert!(
            capture::from_remote(tempfile::tempdir()?.path(), &p, &commit)
                .await
                .is_err()
        );
    }
    Ok(())
}
