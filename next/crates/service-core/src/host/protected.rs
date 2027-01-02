//! The provider whose account moves from another service. Its own rules hold
//! in every build. A build without `claude-open` admits it nowhere.
use super::{Account, ac};
use anyhow::{Result, ensure};

pub(super) fn covers(provider: &str) -> bool {
    machine_link::vendor(provider) == Some(machine_link::Vendor::Anthropic)
}

/// Exactly one name, never an alias.
pub(super) fn admits(provider: &str) -> bool {
    cfg!(feature = "claude-open") && provider == "claude-code"
}

/// The reviewed policy in full. The host only adds the places of the account.
/// An account of its own has the numbers of the previous Matrix.
pub(super) fn policy(policy: &ac::Policy, own: bool) -> Result<()> {
    let mut reviewed: ac::Policy = serde_json::from_str(if own {
        include_str!("../../../../host/accounts/claude-own.json")
    } else {
        include_str!("../../../../host/accounts/claude-code.json")
    })?;
    reviewed.places.clone_from(&policy.places);
    ensure!(*policy == reviewed, "changed account policy");
    ensure!(policy.places.len() == 1, "one account placement required");
    Ok(())
}

/// What the import tool took over, if that is exactly this account on this
/// Machine, from the evidence the first step names. Steps alone are only words.
pub(super) fn imported<'a>(a: &Account, state: &'a ac::State) -> Option<&'a ac::Import> {
    let Some(ac::Step::Disabled { proof }) = state.steps.first() else {
        return None;
    };
    state.imported.as_ref().filter(|it| {
        proof.strip_prefix("cutover:") == Some(it.evidence.as_str())
            && it.number == state.handover
            && it.provider == a.provider
            && it.account == a.uuid()
            && it.machine == a.place.machine
            && it.generation > 0
    })
}

pub(super) fn approval(a: &Account) -> String {
    format!("fresh:{}:{}", a.uuid(), a.place.machine)
}

/// The first sign-in of the owner opens the account. The operator declared it
/// in the configuration, and only an account without any history fits, or one
/// whose history an older copy of the ledger made unknown.
pub(super) fn open(a: &Account, authority: &super::Authority, key: &str, who: &str) -> Result<()> {
    let state = || (authority.state(key)).map_err(|_| anyhow::anyhow!("no account"));
    let before = state()?;
    if independent(a, &before) {
        return Ok(());
    }
    ensure!(
        a.fresh()
            && who
                .strip_prefix("person:")
                .is_some_and(|s| !s.trim().is_empty())
            && before.steps.is_empty()
            && before.import_gate.is_none()
            && before.imported.is_none(),
        "independent subscription required"
    );
    let approval = approval(a);
    let _ = authority
        .handover(
            key,
            before.handover.saturating_add(1),
            ac::Step::OwnLogin { approval },
        )
        .map_err(|_| anyhow::anyhow!("account unavailable"))?;
    ensure!(
        independent(a, &state()?),
        "independent subscription required"
    );
    Ok(())
}

/// A new subscription never inherits an imported receipt, even after reconfiguration.
pub(super) fn independent(a: &Account, state: &ac::State) -> bool {
    a.fresh()
        && state.owner == ac::Owner::New
        && state.import_gate.is_none()
        && state.imported.is_none()
        && matches!(state.steps.as_slice(), [ac::Step::OwnLogin { approval: grant }] if grant == &approval(a))
}

/// Imported accounts still require the full handover and its original profile.
pub(super) fn moved(a: &Account, state: &ac::State) -> bool {
    use ac::Step::*;
    !covers(&a.provider)
        || a.gateway_account()
        || independent(a, state)
        || (state.import_gate == Some(ac::ImportGate::Open)
            && a.claude_handover == Some(state.handover)
            && matches!(
                state.steps.as_slice(),
                [
                    Disabled { .. },
                    TurnsEnded { .. },
                    Uncertain { .. },
                    Recorded { .. },
                    Enabled
                ]
            )
            && imported(a, state).is_some_and(|it| {
                state
                    .logins
                    .get(&it.machine)
                    .is_none_or(|login| login.generation == it.generation)
            }))
}

/// The first step names the reviewed evidence by its digest. What the first
/// service knew is never told by hand, so each restriction starts at its
/// strictest and a person lifts it.
pub(super) fn step(a: &Account, state: &ac::State, step: &ac::Step) -> bool {
    match step {
        ac::Step::Disabled { proof } => proof.strip_prefix("cutover:").is_some_and(|hash| {
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        }),
        ac::Step::Recorded { carried } => {
            *carried == ac::Carried::default() && imported(a, state).is_some()
        }
        ac::Step::Enabled => imported(a, state).is_some(),
        ac::Step::OwnLogin { .. } => false,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps() -> Vec<ac::Step> {
        vec![
            ac::Step::Disabled {
                proof: format!("cutover:{}", "a".repeat(64)),
            },
            ac::Step::TurnsEnded {
                proof: "end".into(),
            },
            ac::Step::Uncertain { items: vec![] },
            ac::Step::Recorded {
                carried: ac::Carried::default(),
            },
            ac::Step::Enabled,
        ]
    }

    fn account(provider: &str) -> Account {
        use super::super::settings;
        serde_json::from_value(serde_json::json!({
            "policy":settings::policy(),"place":settings::place(),"plugin":{},
            "provider_directory":"/test","provider_policy":"/policy",
            "auth_contract_fingerprint":"contract","admitted":true,"claude_handover":1,"provider":provider,
            "provider_account_id":"11111111-2222-3333-4444-555555555555",
            "provider_version":"1","provider_generation_digest":"digest",
            "generation":"build","cwd":"/"}))
        .unwrap()
    }

    fn import(a: &Account) -> ac::Import {
        ac::Import {
            evidence: "a".repeat(64),
            number: 1,
            provider: a.provider.clone(),
            account: a.uuid().into(),
            machine: a.place.machine.clone(),
            generation: 4,
            request: "old".into(),
            version: "1".into(),
            package: "package".into(),
            identity: "b".repeat(64),
        }
    }

    fn state(steps: Vec<ac::Step>, imported: Option<ac::Import>) -> ac::State {
        ac::State {
            handover: 1,
            steps,
            import_gate: imported.as_ref().map(|_| ac::ImportGate::Open),
            imported,
            ..Default::default()
        }
    }

    /// Every part of the binding, each with another value.
    fn others(good: &ac::Import) -> Vec<Option<ac::Import>> {
        let mut all = vec![None];
        for change in [
            |it: &mut ac::Import| it.evidence = "c".repeat(64),
            |it: &mut ac::Import| it.number = 2,
            |it: &mut ac::Import| it.provider = "codex".into(),
            |it: &mut ac::Import| it.account = "another".into(),
            |it: &mut ac::Import| it.machine = "elsewhere".into(),
            |it: &mut ac::Import| it.generation = 0,
        ] {
            let mut it = good.clone();
            change(&mut it);
            all.push(Some(it));
        }
        all
    }

    #[test]
    fn only_the_whole_record_of_the_first_service_counts() {
        let a = account("claude-code");
        let codex = account("codex");
        let good = import(&a);
        for count in 0..5 {
            let part = state(steps()[..count].to_vec(), Some(good.clone()));
            assert!(!moved(&a, &part), "{count}");
            assert!(moved(&codex, &part));
        }
        assert!(moved(&a, &state(steps(), Some(good.clone()))));
        for other in others(&good) {
            assert!(!moved(&a, &state(steps(), other.clone())), "{other:?}");
        }
        let mut signed = state(steps(), Some(good.clone()));
        let mut restored = a.clone();
        restored.claude_handover = Some(2);
        assert!(!moved(&restored, &signed));
        for gate in [
            None,
            Some(ac::ImportGate::Prepared),
            Some(ac::ImportGate::Sealed),
        ] {
            let mut locked = signed.clone();
            locked.import_gate = gate;
            assert!(!moved(&a, &locked));
        }
        for generation in [3, 4, 5] {
            signed.logins.insert(
                a.place.machine.clone(),
                ac::SignedIn {
                    generation,
                    usable: true,
                },
            );
            assert_eq!(moved(&a, &signed), generation == 4);
        }
        let own = ac::Step::OwnLogin {
            approval: "yes".into(),
        };
        let own_state = state(vec![own.clone()], Some(good));
        assert!(!moved(&a, &own_state));
        assert!(!step(&a, &own_state, &own));
    }

    /// The person signs in again after a restore. Nothing else opens it, and the
    /// sign-in of the lost service does not count.
    #[test]
    fn the_owner_opens_an_own_account_again_after_a_restore() -> Result<()> {
        let mut a = account("claude-code");
        a.claude_handover = None;
        a.fresh_subscription = true;
        // The other build has no account of its own.
        assert_eq!(a.fresh(), cfg!(feature = "claude-open"));
        if !a.fresh() {
            return Ok(());
        }
        let mut before = state(
            vec![ac::Step::OwnLogin {
                approval: approval(&a),
            }],
            None,
        );
        before.owner = ac::Owner::New;
        before.import_gate = None;
        before.logins.insert(
            a.place.machine.clone(),
            ac::SignedIn {
                generation: 4,
                usable: true,
            },
        );
        assert!(independent(&a, &before));
        let (_dir, db) = crate::join::restored::tests::returned("claude-code", &before)?;
        let floor = db.older("scope")?.unwrap();
        let authority = account_authority::Authority::new(db.clone(), super::super::Time::new());
        let mut policy = a.policy.clone();
        policy.own_login_allowed = true;
        authority.open("scope", policy, &[], Some(floor)).unwrap();
        let lost = authority.state("scope").unwrap();
        assert!(!independent(&a, &lost));
        for who in ["local", "session:n-1", "person:"] {
            assert!(open(&a, &authority, "scope", who).is_err(), "{who}");
        }
        for _ in 0..2 {
            open(&a, &authority, "scope", "person:me")?;
        }
        let again = authority.state("scope").unwrap();
        assert!(independent(&a, &again));
        assert_eq!(again.handover, lost.handover + 1);
        assert!(again.logins.values().all(|login| !login.usable));
        assert!(again.holds.iter().any(|h| h.reason == "older_copy"));
        let mut login = ac::Login {
            machine: a.place.machine.clone(),
            generation: 5,
        };
        // Only a sign-in above every number of the lost service counts.
        authority.logged_in("scope", login.clone()).unwrap();
        assert!(!authority.state("scope").unwrap().logins[&login.machine].usable);
        login.generation = floor + 1;
        authority.logged_in("scope", login.clone()).unwrap();
        assert!(authority.state("scope").unwrap().logins[&login.machine].usable);
        Ok(())
    }

    /// The lost service could have given the account back, or lost it.
    #[test]
    fn no_account_is_open_after_a_restore() -> Result<()> {
        for provider in ["claude-code", "codex", "antigravity"] {
            let a = account(provider);
            let mut before = state(steps(), Some(import(&a)));
            before.owner = ac::Owner::New;
            before.logins.insert(
                a.place.machine.clone(),
                ac::SignedIn {
                    generation: 4,
                    usable: true,
                },
            );
            assert!(moved(&a, &before));
            let (_dir, db) = crate::join::restored::tests::returned(provider, &before)?;
            let floor = db.older("scope")?.unwrap();
            assert!(floor > 1_000);
            let authority =
                account_authority::Authority::new(db.clone(), super::super::Time::new());
            authority
                .open("scope", a.policy.clone(), &[], Some(floor))
                .unwrap();
            let after = authority.state("scope").unwrap();
            assert_eq!(after.owner, ac::Owner::Unknown, "{provider}");
            assert!(after.steps.is_empty() && after.imported.is_none());
            assert_eq!(after.import_gate, None);
            assert!(after.logins.values().all(|login| !login.usable));
            assert!(
                after
                    .holds
                    .iter()
                    .any(|h| h.reason == "older_copy" && h.lift == ac::Lift::Person)
            );
            // Above every number of the lost service, so the next one counts.
            assert!(after.handover >= floor && after.next_hold > floor);
            if covers(provider) {
                // Neither the old configuration nor the steps alone open it.
                assert!(!moved(&a, &after));
                let mut again = after.clone();
                again.steps = steps()[..3].to_vec();
                assert!(!step(&a, &again, &steps()[3]) && !step(&a, &again, &steps()[4]));
            }
        }
        Ok(())
    }

    #[test]
    fn a_step_names_the_evidence_and_tells_no_restriction_away() {
        let a = account("claude-code");
        let good = import(&a);
        let now = state(steps()[..3].to_vec(), Some(good.clone()));
        for one in steps() {
            assert!(step(&a, &now, &one), "{one:?}");
        }
        for other in others(&good) {
            let now = state(steps()[..3].to_vec(), other.clone());
            for one in &steps()[3..] {
                assert!(!step(&a, &now, one), "{other:?}");
            }
        }
        for proof in ["", "done", "cutover:", "cutover:abc"] {
            let proof = proof.to_owned();
            assert!(!step(&a, &now, &ac::Step::Disabled { proof }));
        }
        let carried = ac::Carried {
            holds: Some(vec![]),
            ..Default::default()
        };
        assert!(!step(&a, &now, &ac::Step::Recorded { carried }));
    }

    #[test]
    fn the_policy_is_the_reviewed_one() {
        let mut good: ac::Policy =
            serde_json::from_str(include_str!("../../../../host/accounts/claude-code.json"))
                .unwrap();
        assert!(policy(&good, false).is_err(), "no place");
        good.places.insert(super::super::settings::place());
        policy(&good, false).unwrap();
        let mut loose = good.clone();
        loose.own_login_allowed = true;
        assert!(policy(&loose, false).is_err());
        let mut loose = good.clone();
        loose.limits.sessions_at_once = 2;
        assert!(policy(&loose, false).is_err());
        let mut loose = good;
        loose.admission_needed = false;
        assert!(policy(&loose, false).is_err());
    }

    #[test]
    fn only_an_opened_build_admits_the_exact_name() {
        assert_eq!(admits("claude-code"), cfg!(feature = "claude-open"));
        for alias in [
            "claude",
            "Claude-Code",
            "claude-code.anthropic",
            "anthropic",
        ] {
            assert!(!admits(alias), "{alias}");
            assert!(covers(alias), "{alias}");
        }
        assert!(!admits("codex") && !covers("codex"));
    }
}
