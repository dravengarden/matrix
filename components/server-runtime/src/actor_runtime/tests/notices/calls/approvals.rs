//! The same calls about approvals to a Store that has them, and to one whose rows have
//! moved to `approvals:<parent>`.
use super::{super::workflows::located, *};
use crate::store::{
    ApprovalDecision, ApprovalDecisionInput, ApprovalNoticeInput, ApprovalNoticeOutcome,
    ApprovalScopeKind, NewApproval, approval_notice_completion_id,
};

pub(super) async fn say(
    host: &Host,
    op: &str,
    parent: &str,
    command: steps::Command,
) -> Result<steps::Reply> {
    let actor = format!("approvals:{parent}");
    let turn = Turn {
        component: Some("approvals"),
        input: json!(command),
        ..request(host.ledger().epoch(), &actor, op, 0)
    };
    let reply = host.turn_reply(&turn, None).await?.reply;
    Ok(serde_json::from_value(reply.context("no reply")?)?)
}

/// Those that were asked so far, with their parent and request.
type Known = Vec<(String, String, usize)>;

fn ask(rng: &mut StdRng, step: usize, parent: &str, now: i64) -> NewApproval {
    let scope = [ApprovalScopeKind::Policy, ApprovalScopeKind::Preset][rng.gen_range(0..2)];
    NewApproval {
        approval_id: format!("apr-{step}"),
        parent_session_id: parent.into(),
        request_id: format!("r{}", rng.gen_range(0..4)),
        scope_kind: scope,
        scope_value: "strong".into(),
        request_fingerprint: ["f", "f", "f", "other"][rng.gen_range(0..4)].into(),
        agent: "codex".into(),
        purpose_json: "{}".into(),
        summary: "look".into(),
        reason: "hard".into(),
        preset: None,
        deferred_call_json: rng.gen_bool(0.6).then(|| "{}".into()),
        expires_at_ms: now + rng.gen_range(5..80),
        now_ms: now,
    }
}

fn notice(step: usize) -> ApprovalNoticeInput {
    ApprovalNoticeInput {
        notice_text: format!("no {step}"),
        clear_generation: 0,
    }
}

/// One thing that the host does, and what the Store answers.
async fn does(store: &Store, rng: &mut StdRng, step: usize, known: &Known) -> Result<String> {
    let now = 1_000 + 3 * i64::try_from(step)?;
    let parent = ["a", "a", "a", "b", "gone"][rng.gen_range(0..5)];
    let kind = rng.gen_range(0..14);
    if kind < 4 || known.is_empty() {
        let new = ask(rng, step, parent, now);
        return Ok(format!(
            "ask {:?}",
            store.record_pending_approval(&new).await?
        ));
    }
    let newest = known.len().min(6);
    let (id, own, request) = &known[known.len() - rng.gen_range(1..=newest)];
    // Mostly its own parent.
    let parent = if rng.gen_bool(0.9) { own } else { parent };
    Ok(match kind {
        4..=6 => {
            let decision = [
                ApprovalDecision::Once,
                ApprovalDecision::Session,
                ApprovalDecision::Decline,
            ][rng.gen_range(0..3)];
            let forgotten = rng.gen_bool(0.1);
            let decide = |id: &str| ApprovalDecisionInput {
                approval_id: id.into(),
                decision,
                decline_notice: (!forgotten).then(|| notice(step)),
            };
            let mut decisions = vec![decide(id)];
            if rng.gen_bool(0.4) {
                decisions.push(decide(&known[known.len() - 1].0));
            }
            let ttl = rng.gen_range(10..60);
            let decided = store.decide_approval_batch(parent, &decisions, ttl, now);
            // A refused batch changes nothing.
            match decided.await {
                Ok(decided) => format!("decide {decided:?}"),
                Err(error) => format!("refused {error}"),
            }
        }
        7 => format!("seen {}", store.mark_approval_seen(parent, id, now).await?),
        8 => {
            let admitted = store.mark_approval_admitted(parent, id, "f", now);
            format!("admitted {}", admitted.await?)
        }
        9 => {
            let applied = store.mark_approval_policy_applied(parent, id, now);
            format!("applied {}", applied.await?)
        }
        10 => {
            let request = if rng.gen_bool(0.8) { *request } else { 0 };
            let call = format!("{own}-call-{request}");
            let sent = store.settle_deferred_approval_dispatched(parent, id, "f", &call, now);
            format!("dispatched {}", sent.await?)
        }
        11 => {
            let notice = notice(step);
            let failed = store.settle_deferred_approval_failed(parent, id, &notice, now);
            format!("failed {:?}", failed.await?)
        }
        12 if rng.gen_bool(0.5) => {
            let gone = store.discard_deferred_approval(parent, id, now);
            format!("discarded {}", gone.await?)
        }
        12 => {
            let before = now - rng.gen_range(0..200);
            let pruned = store.prune_terminal_approvals(before).await?;
            format!("pruned {}", pruned.min(1))
        }
        _ => format!("expired {:?}", store.expire_approvals(now).await?),
    })
}

/// Where the notices are actors, only the session keeps the text of one, and a settled
/// one stays when its approval is pruned. Nobody can ask for it then.
async fn shown(store: &Store, known: &Known, now: i64) -> Result<Vec<String>> {
    let mut all = Vec::new();
    for parent in ["a", "b", "gone"] {
        all.push(format!("{}", store.approval_prompt_revision(parent).await?));
    }
    for (id, parent, _) in known {
        let approval = store.managed_call_approval(parent, id).await?;
        all.push(format!("{approval:?}"));
        if approval.is_none() {
            continue;
        }
        for outcome in [
            ApprovalNoticeOutcome::Declined,
            ApprovalNoticeOutcome::Failed,
        ] {
            let notice = approval_notice_completion_id(id, outcome);
            let notice = store.approval_notice(parent, &notice).await?;
            let shown = notice.map(|one| (one.ledger.state, one.outcome));
            all.push(format!("{shown:?}"));
        }
    }
    let open = store.load_recoverable_approvals(now).await?;
    all.extend(open.iter().map(|one| one.approval_id.clone()));
    Ok(all)
}

/// Any order of questions and answers, before and after the move. Nothing is launched.
#[tokio::test]
async fn moved_approvals_answer_as_they_did() -> Result<()> {
    let mut kinds = BTreeSet::new();
    for seed in 0..16 {
        let (old, new, home) = (tempdir()?, tempdir()?, tempdir()?);
        let main = main_store(old.path()).await?;
        let mut other = main_store(new.path()).await?;
        for store in [&main, &other] {
            for (parent, n) in PARENTS
                .iter()
                .flat_map(|parent| (0..3).map(move |n| (parent, n)))
            {
                let call = format!("{parent}-call-{n}");
                let (child, asks) = (format!("{parent}-child-{n}"), format!("r{n}"));
                let call = managed_call([*parent, &call, &child, &asks], "look", true, 10);
                store.admit_managed_call(&call.0, &call.1).await?;
            }
        }
        let host = Arc::new(calls_home(home.path()).await?);
        let mut known = Known::new();
        for step in 0..200 {
            if step == 40 {
                // Some notices were settled before the move.
                let settled = "UPDATE approval_notices SET state='consumed' WHERE rowid % 2 = 0";
                for store in [&main, &other] {
                    store.execute_for_test(settled).await?;
                }
                super::super::moved::import(&other, &host, home.path()).await?;
                drop(other);
                other = located(new.path(), home.path(), &host).await?;
            }
            if step == 120 {
                for store in [&main, &other] {
                    let trashed = "UPDATE sessions SET trashed_at_ms=5 WHERE id='b'";
                    store.execute_for_test(trashed).await?;
                }
            }
            let mut answers = Vec::new();
            for store in [&main, &other] {
                let mut rng = StdRng::seed_from_u64(seed * 1_000 + step as u64);
                answers.push(does(store, &mut rng, step, &known).await?);
            }
            let case = format!("seed {seed} step {step}");
            assert_eq!(answers[1], answers[0], "{case}");
            let words: Vec<_> = answers[0].split([' ', '{', '(']).take(2).collect();
            kinds.insert(words.join(" "));
            for parent in PARENTS {
                let id = format!("apr-{step}");
                if let Some(one) = main.managed_call_approval(parent, &id).await? {
                    known.push((id, parent.into(), one.request_id[1..].parse()?));
                }
            }
            settle(&host).await?;
            let now = 1_000 + 3 * step as i64;
            let (shown, today) = (shown(&other, &known, now), shown(&main, &known, now));
            assert_eq!(shown.await?, today.await?, "{case} {}", answers[0]);
        }
        let mut texts = 0;
        for parent in PARENTS {
            for (id, text) in session(&host, &format!("session:{parent}")).told {
                // Its approval may be pruned.
                let Some(today) = main.approval_notice(parent, &id).await? else {
                    continue;
                };
                assert_eq!(today.ledger.notice_text, text, "{id}");
                texts += 1;
            }
        }
        assert!(texts > 0, "seed {seed}");
        assert_eq!(host.scalar("SELECT count(*) FROM effects"), 0);
        assert!(host.parked_deliveries(10)?.is_empty());
        host.shutdown().await?;
    }
    for kind in [
        "ask Recorded",
        "ask Existing",
        "ask Conflict",
        "ask ParentUnavailable",
        "decide Decided",
        "decide ParentUnavailable",
        "refused declining",
        "seen true",
        "admitted true",
        "applied true",
        "dispatched true",
        "failed Settled",
        "failed NotPending",
        "failed ParentUnavailable",
        "discarded true",
        "pruned 1",
        "expired [\"a\"]",
    ] {
        assert!(kinds.contains(kind), "{kind}: {kinds:?}");
    }
    Ok(())
}

/// A question speaks only about its own answer. It holds no lease, so it ends none.
#[test]
fn a_question_speaks_for_itself() {
    let outcome = ApprovalNoticeOutcome::Declined;
    let tell = |id: &str, subject: &str, ends| Command::Tell {
        notice: approval_notice_completion_id(id, outcome),
        subject: subject.into(),
        text: "x".into(),
        source: NoticeSource::ApprovalNotice,
        clear_generation: 0,
        ends,
    };
    let may = call_actor::approvals::may_say;
    assert!(may("approvals:s", &tell("a", "a", None)));
    assert!(!may("approvals:s", &tell("a", "b", None)));
    assert!(!may("call:s", &tell("a", "a", None)));
    let call = Work {
        kind: WorkKind::Call,
        id: "a".into(),
    };
    assert!(!may("approvals:s", &tell("a", "a", Some(call))));
}
