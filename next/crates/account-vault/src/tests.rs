//! Ported from the old vault; every credential here is synthetic.
use super::*;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, os::unix::fs::PermissionsExt};
use x25519_dalek::{PublicKey, StaticSecret};

struct Fake;
impl Signer for Fake {
    fn public_key(&self) -> String {
        "ssh-ed25519 synthetic".into()
    }
    fn sign(&self, _: &str, proof: &[u8]) -> provider_plugins::Result<String> {
        Ok(format!("{:x}", Sha256::digest(proof)))
    }
}

fn id(last: char) -> ProviderAccountId {
    format!("00000000-0000-4000-8000-00000000000{last}")
        .try_into()
        .unwrap()
}

fn codex() -> Contract {
    Contract {
        provider: "codex".into(),
        fingerprint: format!("sha256:{}", "a".repeat(64)),
        portable_schema: "codex-auth-v1".into(),
        projection_schema: "codex-home-v1".into(),
        method: "chatgpt".into(),
        values: BTreeSet::from(["auth_json".into()]),
    }
}

fn bundle(json: &str) -> Bundle {
    Bundle {
        portable_schema: "codex-auth-v1".into(),
        method_id: "chatgpt".into(),
        values: BTreeMap::from([("auth_json".into(), STANDARD.encode(json))]),
    }
}

fn token(value: &str) -> Bundle {
    bundle(&format!(r#"{{"token":"{value}"}}"#))
}

/// What the Machine with this secret reads from an envelope.
fn open(secret: &StaticSecret, envelope: &SealedProviderAuth) -> Option<Vec<u8>> {
    let peer: [u8; 32] = STANDARD
        .decode(&envelope.ephemeral_public_key)
        .unwrap()
        .try_into()
        .unwrap();
    let key = Sha256::new()
        .chain_update(b"cowboy-provider-auth-seal-v1\0")
        .chain_update(secret.diffie_hellman(&PublicKey::from(peer)))
        .finalize();
    let nonce: [u8; 24] = STANDARD
        .decode(&envelope.nonce)
        .unwrap()
        .try_into()
        .unwrap();
    let action = match envelope.action {
        ProviderAuthAction::Apply => "apply",
        ProviderAuthAction::Wipe => "wipe",
    };
    let aad = format!(
        "2\n{}\n{}\n{}\n{}\n{action}\n{}\n",
        envelope.provider_id,
        envelope.auth_generation,
        envelope.auth_contract_fingerprint,
        envelope.projection_schema,
        envelope.account_id.as_str()
    );
    XChaCha20Poly1305::new(&key)
        .decrypt(
            (&nonce).into(),
            Payload {
                msg: &STANDARD.decode(&envelope.ciphertext).unwrap(),
                aad: aad.as_bytes(),
            },
        )
        .ok()
}

fn held(account: &Account) -> Bundle {
    let stored = account.providers.read().unwrap()["codex"].clone();
    bundle::decode(&account.decrypt(&stored).unwrap()).unwrap()
}

#[test]
fn one_sign_in_serves_every_machine_and_only_one_refresh_wins() {
    let root = tempfile::tempdir().unwrap();
    let vault = Vault::open(root.path()).unwrap();
    let account = vault.account(&id('1')).unwrap();
    // The account had native sign-ins up to generation 12.
    let first = account.commit(&codex(), &token("one"), None, 12).unwrap();
    assert_eq!((first.generation, first.state), (13, State::Ready));

    let machines = [3, 4].map(|seed| StaticSecret::from([seed; 32]));
    let seal = |secret| {
        account
            .seal("codex", PublicKey::from(secret).to_bytes(), &Fake)
            .unwrap()
    };
    let sealed = [seal(&machines[0]), seal(&machines[1])];
    for (secret, envelope) in machines.iter().zip(&sealed) {
        assert_eq!(envelope.auth_generation, 13);
        let read: Bundle = serde_json::from_slice(&open(secret, envelope).unwrap()).unwrap();
        assert_eq!(read, token("one"));
    }
    assert!(
        open(&machines[1], &sealed[0]).is_none(),
        "sealed to one Machine"
    );

    // Both refresh generation 13. The second offer never replaces the first.
    let won = account.refresh(&codex(), &token("two"), 13).unwrap();
    assert!(matches!(won, Refresh::Updated(status)
        if (status.generation, status.sign_in) == (14, 13)));
    let lost = account.refresh(&codex(), &token("three"), 13).unwrap();
    let stale = |lost| Refresh::Stale { current: 14, lost };
    assert_eq!(lost, stale(true));
    assert!(account.refresh_refused("codex", "falcon", 13).unwrap());
    assert!(!account.refresh_refused("codex", "falcon", 13).unwrap());
    // The line broke before the winner had its answer: it offers it again.
    let again = account.refresh(&codex(), &token("two"), 13).unwrap();
    assert_eq!(again, stale(false));
    assert_eq!(held(&account), token("two"));

    // A later sign-in stays above the lineage, not only above the floor.
    let later = account.commit(&codex(), &token("four"), None, 12).unwrap();
    assert_eq!((later.generation, later.sign_in), (15, 15));
    assert!(
        account
            .commit(&codex(), &token("five"), Some(14), 0)
            .is_err()
    );
    assert_eq!(held(&account), token("four"));
}

#[test]
fn concurrent_refreshes_of_one_generation_have_one_winner() {
    let root = tempfile::tempdir().unwrap();
    let vault = Vault::open(root.path()).unwrap();
    let account = vault.account(&id('1')).unwrap();
    account.commit(&codex(), &token("start"), None, 0).unwrap();
    let results: Vec<_> = std::thread::scope(|scope| {
        let runs: Vec<_> = (0..8)
            .map(|n| {
                let account = &account;
                scope.spawn(move || {
                    account
                        .refresh(&codex(), &token(&n.to_string()), 1)
                        .unwrap()
                })
            })
            .collect();
        runs.into_iter().map(|run| run.join().unwrap()).collect()
    });
    let winner = results
        .iter()
        .position(|result| matches!(result, Refresh::Updated(_)))
        .unwrap();
    for (n, result) in results.iter().enumerate() {
        assert!(
            n == winner
                || *result
                    == Refresh::Stale {
                        current: 2,
                        lost: true
                    }
        );
    }
    assert_eq!(held(&account), token(&winner.to_string()));
}

#[test]
fn only_changed_tokens_are_a_refresh() {
    let root = tempfile::tempdir().unwrap();
    let vault = Vault::open(root.path()).unwrap();
    let account = vault.account(&id('1')).unwrap();
    account.commit(&codex(), &token("one"), None, 0).unwrap();
    let mut other = token("one");
    other.method_id = "api-key".into();
    assert!(account.refresh(&codex(), &other, 1).is_err());
    for same in [token("one"), bundle(r#"{"token":"one","version":2}"#)] {
        assert!(matches!(
            account.refresh(&codex(), &same, 1).unwrap(),
            Refresh::Unchanged(status) if status.generation == 1
        ));
    }
    assert!(matches!(
        account.refresh(&codex(), &bundle(r#"{"other":"one"}"#), 1),
        Ok(Refresh::Updated(status)) if status.generation == 2
    ));
}

#[test]
fn a_refused_generation_expires_alone_and_a_valid_refresh_repairs_it() {
    let root = tempfile::tempdir().unwrap();
    let vault = Vault::open(root.path()).unwrap();
    let account = vault.account(&id('1')).unwrap();
    account.commit(&codex(), &token("one"), None, 0).unwrap();
    assert_eq!(
        account.expire("codex", 1).unwrap().unwrap().state,
        State::Expired
    );
    assert!(account.with_ready("codex", 1, || ()).is_err());
    drop(account);
    drop(vault);

    let vault = Vault::open(root.path()).unwrap();
    let account = vault.existing(&id('1')).unwrap();
    assert_eq!(account.status("codex").unwrap().state, State::Expired);
    // Expired is not signed out: the credential still goes to every Machine.
    let key = PublicKey::from(&StaticSecret::from([3; 32])).to_bytes();
    let envelope = account.seal("codex", key, &Fake).unwrap();
    assert_eq!(envelope.action, ProviderAuthAction::Apply);
    assert!(matches!(
        account.refresh(&codex(), &token("two"), 1).unwrap(),
        Refresh::Updated(status) if status.generation == 2 && status.state == State::Ready
    ));
    assert!(account.expire("codex", 1).unwrap().is_none(), "late report");
    assert!(account.with_ready("codex", 2, || ()).is_ok());
}

#[test]
fn a_sign_out_reaches_a_machine_that_was_away() {
    let root = tempfile::tempdir().unwrap();
    let vault = Vault::open(root.path()).unwrap();
    let account = vault.account(&id('1')).unwrap();
    account.commit(&codex(), &token("one"), None, 0).unwrap();
    let machines = [
        ("hawk".to_owned(), "k1".to_owned()),
        ("falcon".to_owned(), "k2".to_owned()),
    ];
    for (machine, key) in &machines {
        account.delivered("codex", (machine, key), 1).unwrap();
    }
    assert_eq!(account.sign_out("codex").unwrap().generation, 2);
    // Asking twice makes no second wipe.
    assert_eq!(account.sign_out("codex").unwrap().generation, 2);
    account.wiped("codex", ("hawk", "k1"), 2).unwrap();
    drop(account);
    drop(vault);

    let vault = Vault::open(root.path()).unwrap();
    let account = vault.existing(&id('1')).unwrap();
    assert_eq!(account.missing("codex", &machines), ["falcon"]);
    assert_eq!(
        account.unwiped("codex", &BTreeSet::new()),
        ["falcon"],
        "also after a restart"
    );
    // It comes back with a refresh of the old generation: too late.
    assert_eq!(
        account.refresh(&codex(), &token("late"), 1).unwrap(),
        Refresh::Stale {
            current: 2,
            lost: true
        }
    );
    assert!(account.refresh(&codex(), &token("late"), 2).is_err());
    let secret = StaticSecret::from([3; 32]);
    let key = PublicKey::from(&secret).to_bytes();
    let wipe = account
        .seal_wipe((&codex(), true), "falcon", key, &Fake)
        .unwrap();
    assert_eq!(
        (wipe.action.clone(), wipe.auth_generation),
        (ProviderAuthAction::Wipe, 2)
    );
    assert_eq!(open(&secret, &wipe).unwrap(), b"");
    let file = fs::read_to_string(account.root.join("providers/codex.json")).unwrap();
    let stored: Stored = serde_json::from_str(&file).unwrap();
    assert_eq!(STANDARD.decode(stored.ciphertext).unwrap().len(), TAG);
    // A new sign-in continues above the wipe.
    account.commit(&codex(), &token("new"), Some(2), 0).unwrap();
    // Also then: a Machine without a place never gets it.
    let wipe = account
        .seal_wipe((&codex(), true), "falcon", key, &Fake)
        .unwrap();
    assert_eq!(
        (wipe.action, wipe.auth_generation),
        (ProviderAuthAction::Wipe, 4)
    );
    assert_eq!(account.status("codex").unwrap().generation, 3);
}

#[test]
fn acknowledgements_drive_the_resend() {
    let root = tempfile::tempdir().unwrap();
    let vault = Vault::open(root.path()).unwrap();
    let account = vault.account(&id('1')).unwrap();
    account.commit(&codex(), &token("one"), None, 0).unwrap();
    account.refresh(&codex(), &token("two"), 1).unwrap();
    let machines = [
        ("hawk".to_owned(), "k1".to_owned()),
        ("falcon".to_owned(), "k2".to_owned()),
    ];
    let failed = BTreeSet::from(["falcon".to_owned()]);
    let state = |failed: &BTreeSet<String>| account.distribution("codex", &machines, failed);
    assert_eq!(state(&BTreeSet::new()), Distribution::Pending);
    account.delivered("codex", ("hawk", "k1"), 1).unwrap();
    assert_eq!(state(&failed), Distribution::Failed, "generation 1 is old");
    account.delivered("codex", ("hawk", "k1"), 2).unwrap();
    assert_eq!(state(&failed), Distribution::Partial);
    account.delivered("codex", ("falcon", "k2"), 2).unwrap();
    account.delivered("codex", ("falcon", "k2"), 1).unwrap();
    assert_eq!(state(&BTreeSet::new()), Distribution::Current);
    let anew = [("falcon".to_owned(), "k3".to_owned())];
    assert_eq!(account.missing("codex", &anew), ["falcon"], "enrolled anew");

    // A late observation cannot remove an equal, newer acknowledgement.
    let seen = account.delivery("codex", "hawk").unwrap();
    assert!(account.undelivered("codex", "hawk", &seen).unwrap());
    account.delivered("codex", ("hawk", "k1"), 2).unwrap();
    assert!(!account.undelivered("codex", "hawk", &seen).unwrap());
    assert!(account.missing("codex", &machines).is_empty());
}

#[test]
fn claude_credentials_cannot_enter() {
    let root = tempfile::tempdir().unwrap();
    let vault = Vault::open(root.path()).unwrap();
    let account = vault.account(&id('1')).unwrap();
    let refuse = |change: &dyn Fn(&mut Contract)| {
        let mut contract = codex();
        change(&mut contract);
        let mut bundle = token("synthetic");
        bundle.portable_schema = contract.portable_schema.clone();
        let error = account.commit(&contract, &bundle, None, 0).unwrap_err();
        assert_eq!(error.to_string(), "native_owned_credentials_required");
    };
    refuse(&|c| c.provider = "claude-code".into());
    refuse(&|c| c.provider = "claude-code.anthropic".into());
    for schema in [
        "claude-code-auth-v1",
        "claude-config-v1",
        "anthropic-oauth-v99",
        "anthropic.subscription",
    ] {
        refuse(&|c| c.portable_schema = schema.into());
        refuse(&|c| c.projection_schema = schema.into());
    }
    assert_eq!(
        fs::read_dir(account.root.join("providers"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn files_are_private_owned_once_and_never_a_link() {
    let root = tempfile::tempdir().unwrap();
    let vault = Vault::open(root.path()).unwrap();
    let account = vault.account(&id('1')).unwrap();
    account
        .commit(&codex(), &token("SYNTHETIC"), None, 0)
        .unwrap();
    account.delivered("codex", ("hawk", "k1"), 1).unwrap();
    let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
    for directory in [&vault.root, &account.root, &account.root.join("providers")] {
        assert_eq!(mode(directory), 0o700);
    }
    for file in [
        "vault.key",
        "owner.lock",
        "deliveries.json",
        "providers/codex.json",
    ] {
        assert_eq!(mode(&account.root.join(file)), 0o600, "{file}");
    }
    let file = fs::read_to_string(account.root.join("providers/codex.json")).unwrap();
    for plain in [
        "SYNTHETIC",
        "auth_json",
        &STANDARD.encode(r#"{"token":"SYNTHETIC"}"#),
    ] {
        assert!(!file.contains(plain));
    }
    assert_eq!(format!("{:?}", token("SYNTHETIC")), "Bundle(private)");
    assert!(Vault::open(root.path()).is_err(), "one owner");

    let target = root.path().join("elsewhere");
    fs::create_dir(&target).unwrap();
    std::os::unix::fs::symlink(&target, vault.root.join("accounts").join(id('2').as_str()))
        .unwrap();
    assert!(vault.account(&id('2')).is_err());
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    assert!(vault.existing(&id('3')).is_none());
    assert!(vault.account(&ProviderAccountId::default()).is_err());
}

#[test]
fn a_changed_entry_disables_only_its_own_account() {
    let root = tempfile::tempdir().unwrap();
    let vault = Vault::open(root.path()).unwrap();
    for account in ['1', '2'] {
        let account = vault.account(&id(account)).unwrap();
        account.commit(&codex(), &token("one"), None, 0).unwrap();
    }
    let path = vault
        .account(&id('1'))
        .unwrap()
        .root
        .join("providers/codex.json");
    drop(vault);
    let intact = fs::read_to_string(&path).unwrap();
    for (from, to) in [
        ("\"generation\":1", "\"generation\":9"),
        ("codex-home-v1", "codex-home-v2"),
        ("\"ready\"", "\"signed_out\""),
        ("{", ""),
    ] {
        assert!(intact.contains(from));
        fs::write(&path, intact.replacen(from, to, 1)).unwrap();
        let vault = Vault::open(root.path()).unwrap();
        assert_eq!(vault.unavailable(), [id('1')]);
        assert!(vault.account(&id('1')).is_err());
        let other = vault.existing(&id('2')).unwrap();
        assert!(other.with_ready("codex", 1, || ()).is_ok());
    }
    fs::write(&path, intact).unwrap();
    assert!(Vault::open(root.path()).unwrap().unavailable().is_empty());
}

#[test]
fn what_remains_of_a_credential_is_read_beside_the_running_service() {
    let root = tempfile::tempdir().unwrap();
    let ask = |last| remains(root.path(), &id(last), "codex");
    // A wrong directory is no proof.
    assert!(ask('1').is_err());
    let vault = Vault::open(root.path()).unwrap();
    assert_eq!(ask('1').unwrap(), Remains::Nothing);
    let account = vault.account(&id('1')).unwrap();
    account.commit(&codex(), &token("one"), None, 0).unwrap();
    account.offered("codex", ("far", "enrolled")).unwrap();
    assert_eq!(ask('1').unwrap(), Remains::SignedIn);
    let held = |last, machine| held_by(root.path(), &id(last), "codex", machine).unwrap();
    assert!(held('1', "far") && !held('1', "near") && !held('2', "far"));
    assert_eq!(ask('2').unwrap(), Remains::Nothing);
    account.expire("codex", 1).unwrap();
    assert_eq!(ask('1').unwrap(), Remains::SignedIn);
    let out = account.sign_out("codex").unwrap().generation;
    assert_eq!(ask('1').unwrap(), Remains::Machines(vec!["far".into()]));
    account.wiped("codex", ("far", "enrolled"), out).unwrap();
    assert!(!held('1', "far"));
    assert_eq!(ask('1').unwrap(), Remains::Nothing);
    account.commit(&codex(), &token("two"), None, 0).unwrap();
    assert_eq!(ask('1').unwrap(), Remains::SignedIn);
    account.sign_out("codex").unwrap();
    let home = root
        .path()
        .join("account-vault/accounts")
        .join(id('1').as_str());
    fs::write(home.join("deliveries.json"), "{").unwrap();
    assert!(ask('1').is_err());
}
