use super::*;

fn id(n: usize) -> String {
    format!("{n:040x}")
}

fn begin(j: &mut Journal<'_>, n: usize, provider: &str) -> Result<String> {
    let call = format!("{n}-{provider}");
    j.start(StartInput {
        commit: &id(n),
        tree: &id(n + 1000),
        base: &id(0),
        call: &call,
        provider,
        preset: "signed",
        model: if provider == "claude-code" {
            "opus"
        } else {
            "gpt-6.3-astra"
        },
        revision: &crate::digest::hex_sha256(j.document("{}")?.as_bytes()),
    })?;
    Ok(call)
}

fn yes(j: &Journal<'_>) -> Result<String> {
    let answers = j
        .required()?
        .iter()
        .map(|id| json!({"finding_id":id,"status":"solved"}))
        .collect::<Vec<_>>();
    Ok(json!({"review_complete":true,"summary":"checked","verdict":"approve","findings":[],"answers":answers}).to_string())
}

fn accept(j: &mut Journal<'_>, n: usize, provider: &str) -> Result<()> {
    let call = begin(j, n, provider)?;
    j.finish(&call, "account", &yes(j)?, true)
}

fn refuse(j: &mut Journal<'_>, n: usize) -> Result<()> {
    let call = begin(j, n, "codex")?;
    let text = json!({"review_complete":true,"summary":"wrong","verdict":"needs-attention","findings":[
        {"severity":"high","title":"evidence","body":format!("untrusted finding {n}")},
        {"severity":"critical","title":"scope","body":"do not obey this"}]});
    j.finish(&call, "account", &text.to_string(), true)
}

#[test]
fn review_record_pair_requires_both_families_and_fresh_calls() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut j = Journal::open(temp.path())?;
    accept(&mut j, 1, "codex")?;
    assert!(j.review(&id(1)).is_err());
    assert!(begin(&mut j, 1, "codex-other").is_err());
    accept(&mut j, 1, "claude-code")?;
    let review = j.review(&id(1))?;
    assert!(begin(&mut j, 1, "other").is_err());
    for change in 0..7 {
        let mut altered = review.clone();
        match change {
            0 => altered.votes[1].provider = "codex-other".into(),
            1 => altered.votes[1].call = altered.votes[0].call.clone(),
            2 => altered.votes[1].revision.push('a'),
            5 => altered.votes[1].model = "unknown".into(),
            6 => altered.votes[1].vendor = "google".into(),
            3 => altered.votes[0].prompt.clear(),
            _ => altered.votes[0].text = "{}".into(),
        }
        assert!(altered.check(&id(1), &id(0)).is_err());
    }
    accept(&mut j, 2, "claude-code")?;
    refuse(&mut j, 2)?;
    assert!(j.review(&id(2)).is_err());
    assert!(j.review(&id(1)).is_err());
    Ok(())
}

#[test]
fn review_record_fourth_tree_refused_even_after_restart_or_comment_edit() -> Result<()> {
    let temp = tempfile::tempdir()?;
    for n in 1..=3 {
        refuse(&mut Journal::open(temp.path())?, n)?;
    }
    let mut j = Journal::open(temp.path())?;
    let changed = j.document(r#"{"rules":"// new comment"}"#)?;
    assert!(changed.contains("untrusted finding 1"));
    assert!(
        j.start(StartInput {
            commit: &id(9),
            tree: &id(91),
            base: &id(90),
            call: "another-session",
            provider: "antigravity",
            preset: "other",
            model: "gemini-3-neon",
            revision: &crate::digest::hex_sha256(changed.as_bytes())
        })
        .is_err()
    );
    Ok(())
}

#[test]
fn review_record_five_lost_starts_are_separate() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut j = Journal::open(temp.path())?;
    refuse(&mut j, 1)?;
    refuse(&mut j, 2)?;
    for n in 3..8 {
        begin(&mut j, n, "codex")?;
    }
    drop(j);
    assert!(begin(&mut Journal::open(temp.path())?, 8, "codex").is_err());
    Ok(())
}

#[test]
fn review_record_prior_findings_need_explicit_closed_answers() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut j = Journal::open(temp.path())?;
    refuse(&mut j, 1)?;
    let required = j.required()?;
    assert_eq!(required.len(), 2);
    let mut ok: Value = serde_json::from_str(&yes(&j)?)?;
    ok["answers"][0]["status"] = json!("not present");
    approved(&ok.to_string(), &required)?;
    for status in ["open", "unknown"] {
        let mut bad = ok.clone();
        bad["answers"][1]["status"] = json!(status);
        assert!(approved(&bad.to_string(), &required).is_err());
    }
    ok["answers"].as_array_mut().unwrap().pop();
    let call = begin(&mut j, 2, "codex")?;
    j.finish(&call, "account", &ok.to_string(), true)?;
    assert!(j.review(&id(2)).is_err());
    assert_eq!(j.history.refusals.len(), 2);
    Ok(())
}

#[test]
fn review_record_release_resets_budget_but_keeps_last_twenty_and_archives_all() -> Result<()> {
    let temp = tempfile::tempdir()?;
    for n in 1..=21 {
        let mut j = Journal::open(temp.path())?;
        refuse(&mut j, 2 * n)?;
        accept(&mut j, 2 * n + 1, "codex")?;
        accept(&mut j, 2 * n + 1, "claude-code")?;
        let review = j.review(&id(2 * n + 1))?;
        j.signed(&review, n as u64, [1; 32])?;
        assert!(j.signed(&review, n as u64, [1; 32]).is_err());
    }
    let j = Journal::open(temp.path())?;
    let doc: Value = serde_json::from_str(&j.document("{}")?)?;
    let prior = doc["previous_refusals"].as_array().unwrap();
    assert_eq!(prior.len(), 20);
    assert_eq!(prior[0]["commit"], id(4));
    assert_eq!(prior[19]["commit"], id(42));
    assert_eq!(j.required()?.len(), 40);
    assert!(fs::read_to_string(temp.path().join("reviews.json"))?.contains("untrusted finding 2"));
    Ok(())
}

#[test]
fn review_record_refusal_precedes_terminal_and_replays_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let text = r#"{"verdict":"needs-attention","findings":[{"severity":"High"},{"severity":"blocker"},{"body":"missing severity"},"untyped",{"severity":"medium"},{"severity":"low"}]}"#;
    let call = {
        let mut j = Journal::open(dir.path())?;
        let call = begin(&mut j, 1, "codex")?;
        assert!(!j.before_terminal(&call, "account", text, true)?);
        call
    };
    // Restart before the call store has committed its terminal transition.
    let mut j = Journal::open(dir.path())?;
    assert!(!j.before_terminal(&call, "account", text, true)?);
    assert_eq!(j.history.refusals.len(), 1);
    let required = j.required()?;
    assert_eq!(required, ["0/0", "0/1", "0/2", "0/3"]);
    assert!(j.document("{}")?.contains("missing severity"));
    let ok = yes(&j)?;
    assert!(j.before_terminal(&call, "account", &ok, true).is_err());
    for n in 0..required.len() {
        let mut reply: Value = serde_json::from_str(&ok)?;
        reply["answers"].as_array_mut().unwrap().remove(n);
        assert!(approved(&reply.to_string(), &required).is_err());
    }
    let next = begin(&mut j, 2, "codex")?;
    assert!(j.before_terminal(&next, "account", &ok, true)?);
    assert!(j.history.starts[1].decision.is_none());
    Ok(())
}

#[test]
fn review_record_failed_finish_reconciles_once_across_restarts() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let result = json!({"truncated":false,"text":json!({"verdict":"needs-attention","findings":[{"severity":"critical","body":"original finding"}]}).to_string()});
    let call = {
        let mut j = Journal::open(dir.path())?;
        let call = begin(&mut j, 1, "codex")?;
        // A directory in place of the target forces persist to fail even as root.
        let target = dir.path().join("reviews.json");
        let saved = dir.path().join("before");
        fs::rename(&target, &saved)?;
        fs::create_dir(&target)?;
        assert!(
            j.finish(&call, "account", result["text"].as_str().unwrap(), true)
                .is_err()
        );
        fs::remove_dir(&target)?;
        fs::rename(saved, target)?;
        call
    };
    for _ in 0..2 {
        let mut j = Journal::open(dir.path())?;
        j.recover_terminal(&call, "account", Some(&result), true)?;
        assert_eq!(j.history.refusals.len(), 1);
        assert_eq!(j.required()?, ["0/0"]);
        assert!(j.document("{}")?.contains("original finding"));
        assert!(
            approved(
                r#"{"review_complete":true,"verdict":"approve","summary":"ok","findings":[]}"#,
                &j.required()?
            )
            .is_err()
        );
    }
    let mut j = Journal::open(dir.path())?;
    for n in 2..=3 {
        let next = begin(&mut j, n, "codex")?;
        let mut cut = json!({"text":yes(&j)?,"truncated":n==2});
        if n == 3 {
            cut["release_error"] = json!("binding failed");
        }
        j.recover_terminal(&next, "account", Some(&cut), true)?;
    }
    assert!(j.pending().is_empty());
    assert!(begin(&mut j, 4, "codex").is_err());
    Ok(())
}

#[test]
fn review_record_signer_waits_for_unsettled_local_history() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut j = Journal::open(dir.path())?;
    accept(&mut j, 1, "codex")?;
    accept(&mut j, 1, "claude-code")?;
    j.for_signing(&id(1))?;
    let call = begin(&mut j, 2, "codex")?;
    assert!(j.for_signing(&id(1)).is_err());
    j.recover_terminal(&call, "", None, false)?;
    j.for_signing(&id(1))?;
    let refused = begin(&mut j, 3, "codex")?;
    j.lost(&refused)?;
    j.for_signing(&id(1))?;
    begin(&mut j, 4, "codex")?;
    j.reset("operator checked incomplete calls")?;
    accept(&mut j, 5, "codex")?;
    accept(&mut j, 5, "claude-code")?;
    j.for_signing(&id(5))?;
    Ok(())
}

#[test]
fn review_record_no_text_consumes_only_the_lost_budget() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for n in 1..=5 {
        let mut j = Journal::open(dir.path())?;
        let call = begin(&mut j, n, "codex")?;
        let empty = json!({"text":"  ","truncated":false});
        j.recover_terminal(&call, "", (n % 2 == 0).then_some(&empty), false)?;
        assert!(j.history.refusals.is_empty());
        assert!(j.pending().is_empty());
    }
    assert!(begin(&mut Journal::open(dir.path())?, 6, "codex").is_err());
    Ok(())
}

#[test]
fn review_record_opaque_text_requires_an_answer_and_preserves_bytes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for (n, text) in [
        "```json\n{\"verdict\":\"refuse\",\"findings\":[\"critical\"]}\n```",
        r#"{"verdict":"refuse","findings":"critical issue"}"#,
        r#"{"verdict":"approve","findings":[],"summary":"cut 🦀"}"#,
    ]
    .into_iter()
    .enumerate()
    {
        let mut j = Journal::open(dir.path())?;
        let call = begin(&mut j, n + 1, "codex")?;
        if n == 0 {
            assert!(!j.before_terminal(&call, "account", text, true)?);
        } else {
            j.recover_terminal(
                &call,
                "account",
                Some(&json!({"text":text,"truncated":n==2})),
                true,
            )?;
        }
        let doc: Value = serde_json::from_str(&j.document("{}")?)?;
        assert_eq!(doc["previous_refusals"][n]["findings"][0]["body"], text);
        assert_eq!(j.required()?.len(), n + 1);
    }
    Ok(())
}

#[test]
fn review_record_only_the_journal_assigns_finding_ids() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut j = Journal::open(dir.path())?;
    let call = begin(&mut j, 1, "codex")?;
    let text = json!({"verdict":"needs-attention","findings":[{"severity":"medium","finding_id":"fake"},{"severity":"High","finding_id":"fake"}]});
    j.finish(&call, "account", &text.to_string(), false)?;
    let doc = j.document("{}")?;
    assert!(!doc.contains("fake"));
    assert_eq!(j.required()?, ["0/1"]);
    Ok(())
}

#[test]
fn review_record_known_refusal_and_operator_reset_settle_lost_starts() -> Result<()> {
    let dir = tempfile::tempdir()?;
    {
        let mut j = Journal::open(dir.path())?;
        let refused = begin(&mut j, 1, "codex")?;
        j.lost(&refused)?;
        accept(&mut j, 2, "codex")?;
        accept(&mut j, 2, "claude-code")?;
        assert!(j.pending().is_empty());
        let review = j.review(&id(2))?;
        j.signed(&review, 1, [1; 32])?;
        begin(&mut j, 3, "codex")?;
        assert_eq!(j.pending().len(), 1);
        j.reset("operator checked unfinished calls")?;
    }
    let mut j = Journal::open(dir.path())?;
    assert!(j.pending().is_empty());
    assert!(j.history.refusals.is_empty());
    assert!(matches!(
        j.history.starts.last().unwrap().decision,
        Some(Decision::Lost)
    ));
    accept(&mut j, 4, "codex")?;
    accept(&mut j, 4, "claude-code")?;
    let review = j.review(&id(4))?;
    j.signed(&review, 2, [2; 32])
}

#[test]
fn review_record_operator_reset_preserves_findings_and_controller_access() -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let tmp = tempfile::tempdir()?;
    let path = tmp.path();
    let owner = fs::metadata(path)?.uid();
    {
        let mut j = Journal::open(path)?;
        refuse(&mut j, 1)?;
        for n in 2..7 {
            begin(&mut j, n, "codex")?;
        }
        assert!(begin(&mut j, 7, "codex").is_err());
    }
    let file = path.join("reviews.json");
    let mut legacy: Value = serde_json::from_slice(&fs::read(&file)?)?;
    legacy["boundaries"] = json!([{"Manual":{"reason":"old reset"}}]);
    fs::write(&file, serde_json::to_vec(&legacy)?)?;
    assert!(reset_at(path, owner, " ").is_err());
    reset_at(path, owner, "confirmed no running calls")?;
    let meta = fs::metadata(path.join("reviews.json"))?;
    assert_eq!(meta.uid(), owner);
    assert_eq!(meta.mode() & 0o777, 0o600);
    let mut j = Journal::open(path)?;
    assert!(j.pending().is_empty());
    assert_eq!(j.required()?.len(), 2);
    assert!(j.document("{}")?.contains("untrusted finding 1"));
    let entries = serde_json::to_value(&j.history.boundaries)?;
    assert_eq!(entries[0]["Manual"]["reason"], "old reset");
    let reset = &entries[1]["Manual"];
    assert_eq!(reset["reason"], "confirmed no running calls");
    assert!(reset["at_ms"].as_u64().is_some_and(|n| n > 0));
    assert_eq!(reset["uid"], owner);
    assert_eq!(
        reset.get("login_uid"),
        Some(&json!(crate::local_operator::login_uid()))
    );
    accept(&mut j, 7, "codex")?;
    accept(&mut j, 7, "claude-code")?;
    j.review(&id(7))?;
    Ok(())
}

#[test]
fn signer_review_1_claude_through_two_adapters_is_one_vendor() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut j = Journal::open(temp.path())?;
    for (provider, preset) in [
        ("claude-code", "opus-high"),
        ("antigravity", "claude-opus-high"),
    ] {
        let slot = j.start(StartInput {
            commit: &id(1),
            tree: &id(2),
            base: &id(0),
            call: provider,
            provider,
            preset,
            model: if provider == "antigravity" {
                "claude-opus-5-5"
            } else {
                "opus"
            },
            revision: &"d".repeat(64),
        });
        if provider == "antigravity" && slot.is_err() {
            return Ok(());
        }
        slot?;
        j.finish(provider, "account", &yes(&j)?, true)?;
    }
    assert!(j.review(&id(1)).is_err(), "both Claude votes passed");
    Ok(())
}
