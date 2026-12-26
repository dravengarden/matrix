use super::*;

pub(super) fn fixture() -> Claim {
    let commit = "a".repeat(40);
    Claim {
        purpose: PURPOSE.into(),
        digest: fixed(&commit, "request").unwrap().digest(),
        commit,
        tree: "b".repeat(40),
        base: "c".repeat(40),
        parent: "session".into(),
        call: "viewcall-fixture".into(),
        requester: "claude-code".into(),
        provider: "codex".into(),
        preset: "astra-6-3-medium".into(),
        model: "gpt-6.3-astra".into(),
        document: "{}".into(),
        required: vec![],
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
    claim.call = "new".into();
    claim.reserve(dir.path())?;
    Ok(())
}

pub(super) fn record(c: &Claim) -> Result<Record> {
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
    Ok(r)
}

#[test]
fn review_record_exact_completed_verdict() -> Result<()> {
    let mut c = fixture();
    let mut r = record(&c)?;
    let mut v =
        json!({"review_complete":true,"verdict":"approve","summary":"checked","findings":[]});
    r.result = Some(json!({"release":c.binding(&r)?,"text":v.to_string(),"truncated":false}));
    assert_eq!(c.evidence(&r)?["tree"], c.tree);
    let mut missing = r.clone();
    missing.labels.remove(LABEL);
    let mut output = json!({"text":"approve","structured":{"verdict":"approve"}});
    let failure = bind(&missing, &mut output).unwrap();
    assert_eq!(failure.code, "release_review_binding_failed");
    assert_eq!(output["release_error"], failure.code);
    assert!(output["structured"].is_null());
    assert_eq!(output["text"], "approve");
    let event = EVENTS.with(|e| e.borrow_mut().pop().unwrap());
    assert_eq!(event["cause"], "missing release commit");
    assert_eq!(event["call"], c.call);
    for severity in ["high", "critical", "unknown"] {
        v["findings"] = json!([{"severity":severity,"title":"wrong","body":"details"}]);
        assert!(approved(&v.to_string(), &[]).is_err());
    }
    v["findings"] = json!([]);
    v["verdict"] = json!("needs-attention");
    assert!(approved(&v.to_string(), &[]).is_err());
    v["review_complete"] = json!(false);
    v["verdict"] = json!("approve");
    assert!(approved(&v.to_string(), &[]).is_err());
    c.requester = "codex-other".into();
    assert!(c.binding(&r).is_ok());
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
    assert_eq!(capture::main_tip(&p.remote).await?, id);
    fs::write(view.join("rules.ts"), "local edit")?;
    let (tree, doc) = capture::from_remote(tempfile::tempdir()?.path(), &p, &id).await?;
    assert_eq!(tree, git(&["rev-parse", "HEAD^{tree}"])?);
    assert!(doc.contains("candidate") && !doc.contains("local edit"));
    fs::write(view.join("worker.ts"), "outside")?;
    git(&["add", "."])?;
    git(&["commit", "-qm", "outside"])?;
    assert_ne!(capture::main_tip(&p.remote).await?, id);
    for commit in [id, git(&["rev-parse", "HEAD"])?] {
        assert!(
            capture::from_remote(tempfile::tempdir()?.path(), &p, &commit)
                .await
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn review_record_logs_reservation_and_admission_causes() -> Result<()> {
    let c = fixture();
    let req = fixed(&c.commit, "request")?;
    let dir = tempfile::tempdir()?;
    c.reserve(dir.path())?;
    for (reason, cause) in [
        (
            "release_review_already_reserved",
            c.reserve(dir.path()).unwrap_err(),
        ),
        (
            "release_review_storage_error",
            c.reserve(&dir.path().join("missing")).unwrap_err(),
        ),
        (
            "release_review_unavailable",
            anyhow::anyhow!("main changed"),
        ),
    ] {
        let code = if reason == "release_review_unavailable" {
            admission(&req, &c.parent, &c.call, &cause)
        } else {
            reservation(&req, &c.parent, &c.call, &cause)
        };
        assert_eq!(code, reason);
        let event = EVENTS.with(|e| e.borrow_mut().pop().unwrap());
        assert_eq!(
            event,
            json!({"commit":c.commit,"session":c.parent,"call":c.call,"reason":reason,"cause":format!("{cause:#}")})
        );
    }
    Ok(())
}

#[test]
fn signer_review_7_generic_label_is_not_a_release() {
    let ordinary = Request::parse(&serde_json::to_vec(&json!({
        "schema":1,"request_id":"ordinary","purpose":"analysis","instruction":"Read the files",
        "context":{"scope":"current-worktree"},"conversation":{"mode":"fresh"},"access":"read-only",
        "labels":{"release_commit":"a".repeat(40)}
    })).unwrap()).unwrap();
    let dedicated = fixed(&"a".repeat(40), "review").unwrap();
    assert!(!requested(&dedicated));
    let mut r = record(&fixture()).unwrap();
    r.call_id = mint_call_id(&dedicated);
    assert!(!recorded(&r));
    ADMISSION.sync_scope(dedicated.digest(), || {
        assert!(requested(&dedicated));
        assert!(!requested(&ordinary));
        r.call_id = mint_call_id(&dedicated);
    });
    let restored: Record = serde_json::from_slice(&serde_json::to_vec(&r).unwrap()).unwrap();
    assert!(recorded(&restored));
    assert!(!requested(&dedicated));
    assert!(!requested(&ordinary));
    assert!(independent_presets(&ordinary, "codex", &mut json!([])).is_ok());
}

#[test]
fn signer_review_1_routing_and_binding_use_executed_model() -> Result<()> {
    let mut presets = json!([{"values":{"model":"claude-opus-5-5"}},{"values":{"model":"unknown"}},{"values":{"model":"gemini-3-neon"}}]);
    filter_vendor("antigravity", &mut presets, Some("anthropic"))?;
    assert_eq!(presets, json!([{"values":{"model":"gemini-3-neon"}}]));
    let mut c = fixture();
    c.provider = "antigravity".into();
    c.model = "gemini-3-neon".into();
    let mut call = record(&c)?;
    call.configuration
        .as_mut()
        .unwrap()
        .insert("model".into(), "claude-opus-5-5".into());
    assert!(c.binding(&call).is_err());
    c.model = "claude-opus-5-5".into();
    assert_eq!(c.binding(&call)?["vendor"], "anthropic");
    Ok(())
}
