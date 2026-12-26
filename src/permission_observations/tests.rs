use super::*;
use serde_json::json;

fn set(owner: &Observations, settings: &mut Settings, role: AdminRole) {
    owner.mutate(settings, |s| {
        s.insert(PERMISSIONS_SETTING.into(), json!({"default_role":role}));
    });
}

#[test]
fn one_owner_and_one_bounded_account_share_a_lifetime() {
    let owner = Observations::default();
    let settings = Settings::new();
    let first = owner.observe(&settings, " User ").unwrap();
    let second = owner.observe(&settings, "user").unwrap();
    assert!(Arc::ptr_eq(&first.state, &second.state));
    assert!(first.current(&owner, " USER "));
    assert!(!first.current(&Observations::default(), "user"));
    assert!(!first.current(&owner, "other"));
    assert!(!first.current(&owner, &format!("user{}", " ".repeat(61))));
    assert!(owner.observe(&settings, " \t").is_none());
    assert!(owner.observe(&settings, &"x".repeat(65)).is_none());
    assert!(owner.observe(&settings, &"x".repeat(64)).is_some());
}

#[test]
fn a_role_reversal_without_polling_ends_all_clones() {
    let owner = Observations::default();
    let mut settings = Settings::new();
    set(&owner, &mut settings, AdminRole::Owner);
    let original = owner.observe(&settings, "user").unwrap();
    assert_eq!(original.role(), AdminRole::Owner);
    let shared = original.clone();
    set(&owner, &mut settings, AdminRole::Viewer);
    let viewer = owner.observe(&settings, "user").unwrap();
    set(&owner, &mut settings, AdminRole::Owner);
    assert!(!shared.current(&owner, "user"));
    assert!(!original.current(&owner, "user"));
    assert!(!viewer.current(&owner, "user"));
    assert!(
        owner
            .observe(&settings, "user")
            .unwrap()
            .current(&owner, "user")
    );
}

#[test]
fn only_effective_changes_end_observations() {
    let owner = Observations::default();
    let mut settings = Settings::new();
    set(&owner, &mut settings, AdminRole::Operator);
    let same = owner.observe(&settings, "user").unwrap();
    let other = owner.observe(&settings, "other").unwrap();
    owner.mutate(&mut settings, |s| {
        s.insert("unrelated".into(), json!(true));
    });
    assert!(same.current(&owner, "user"));
    owner.mutate(&mut settings, |s| {
        s.insert(
            PERMISSIONS_SETTING.into(),
            json!({"default_role":"viewer",
            "grants":[{"account":"user","role":"operator"}]}),
        );
    });
    assert!(same.current(&owner, "user"));
    assert!(!other.current(&owner, "other"));
    set(&owner, &mut settings, AdminRole::Operator);
    assert!(Arc::ptr_eq(
        &same.state,
        &owner.observe(&settings, "user").unwrap().state
    ));
    owner.mutate(&mut settings, |s| {
        s.insert(PERMISSIONS_SETTING.into(), json!("malformed"));
    });
    assert!(!same.current(&owner, "user"));
}

#[test]
fn removal_during_unwind_ends_the_observation_before_unlock() {
    let owner = Observations::default();
    let settings = Mutex::new(Settings::new());
    let mut guard = settings.lock();
    set(&owner, &mut guard, AdminRole::Operator);
    let original = owner.observe(&guard, "user").unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        owner.mutate(&mut guard, |s| {
            s.remove(PERMISSIONS_SETTING);
            panic!("interrupted write");
        });
    }));
    assert!(result.is_err());
    assert!(!original.current(&owner, "user"));
    assert_eq!(
        owner.observe(&guard, "user").unwrap().role(),
        AdminRole::Viewer
    );
}

#[test]
fn distinct_subjects_are_bounded_without_evicting_live_observations() {
    let owner = Observations::default();
    let settings = Settings::new();
    let mut retained: Vec<_> = (0..MAX_OBSERVATIONS)
        .map(|i| owner.observe(&settings, &format!("user-{i}")).unwrap())
        .collect();
    for _ in 0..MAX_OBSERVATIONS {
        assert!(owner.observe(&settings, "user-0").is_some());
    }
    assert!(owner.observe(&settings, "overflow").is_none());
    assert!(retained[0].current(&owner, "user-0"));
    retained.pop();
    assert!(owner.observe(&settings, "fresh").is_some());
    assert!(retained[0].current(&owner, "user-0"));
    assert!(owner.0.lock().current.len() <= MAX_OBSERVATIONS);
    assert!(owner.0.lock().retained.len() <= MAX_OBSERVATIONS);
}

#[test]
fn ended_generations_keep_their_budget_until_their_actual_holders_drop() {
    let owner = Observations::default();
    let mut settings = Settings::new();
    let mut retained = Vec::new();
    for i in 0..MAX_OBSERVATIONS {
        set(
            &owner,
            &mut settings,
            if i % 2 == 0 {
                AdminRole::Owner
            } else {
                AdminRole::Viewer
            },
        );
        retained.push(owner.observe(&settings, "user").unwrap());
    }
    set(&owner, &mut settings, AdminRole::Operator);
    assert!(retained.iter().all(|scope| !scope.current(&owner, "user")));
    assert!(owner.observe(&settings, "user").is_none());
    assert!(owner.observe(&settings, "other").is_none());
    retained.pop();
    assert!(
        owner
            .observe(&settings, "user")
            .unwrap()
            .current(&owner, "user")
    );
    assert!(retained.iter().all(|scope| !scope.current(&owner, "user")));
}
