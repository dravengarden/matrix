use super::*;
use cardea_core::kernel_v4::hybrid::{SEED_LEN, SigningKey, sign_jws};
use rand::{RngCore, rngs::OsRng};
use serde_json::{Value, json};
use std::fs;

mod crash;
mod load;

// The generated example view descriptor in package 1. Only the host contract
// is pinned. Each build below has different artifact and module bytes.
const CONTRACT: &str = "a3e7377210565deaa8eb2c84152aaf8db020eacfdcd53505630f5f5195cb80b7";

fn key() -> Box<SigningKey> {
    let mut seed = [0; SEED_LEN];
    OsRng.fill_bytes(&mut seed);
    Box::new(SigningKey::from_seed(&seed))
}

fn policy(key: &SigningKey) -> Policy {
    Policy {
        key: Arc::new(PublicKey::from_bytes(key.alg(), key.public_key()).unwrap()),
        component: "sample".into(),
        host: "local".into(),
        contract: CONTRACT.into(),
        floor: 1,
        memory_mb: 128,
        allow_read: true,
    }
}

fn artifact(number: u64) -> Value {
    let source = r#"export default {async fetch(req) {
        const path = new URL(req.url).pathname;
        if (path === '/healthz') return new Response('ok');
        if (path !== '/view' || req.method !== 'POST') return new Response(null,{status:404});
        const {facts} = await req.json();
        return Response.json({labels:facts.map(f => f.label + '-VERSION')});
    }}"#
    .replace("VERSION", &number.to_string());
    json!({
        "schema":"dravengarden.matrix.actor-pack/v1", "component_id":"sample", "host_id":"local",
        "generation_id":hex_sha256(source.as_bytes()), "module_source":source,
        "origin":"FirstParty", "capabilities":["read"], "reader_version":1,"writer_version":1,
        "memory_mb":64, "skills_manifest":"[]", "mcp_bindings":"{}"
    })
}

fn signed(key: &SigningKey, number: u64, pack: Value, contract: &str) -> Release {
    let artifact = pack.to_string();
    let claims = Claims {
        issuance: rand::random(),
        commit: format!("{number:040x}"),
        calls: ["first".into(), "second".into()],
        component: "sample".into(),
        number,
        contract: contract.into(),
        artifact: hex_sha256(artifact.as_bytes()),
    };
    let signature = sign_jws(
        key,
        TYPE,
        &serde_json::to_vec(&claims).unwrap(),
        &rand::random(),
    );
    Release {
        artifact,
        signature,
    }
}

fn release(key: &SigningKey, number: u64) -> Release {
    signed(key, number, artifact(number), CONTRACT)
}

struct InMemory;
impl Prepare for InMemory {
    type View = String;
    fn prepare(&self, pack: &ActorPackArtifact) -> Result<String> {
        Ok(pack.module_source.clone())
    }
}

#[test]
fn refuses_wrong_key_old_number_changed_bytes_and_wider_rights_before_preflight() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("view");
    let signer = key();
    let mut home = Home::create(&path, policy(&signer), InMemory, release(&signer, 2))?;
    let before = fs::read(path.join("selection"))?;
    let mut changed = release(&signer, 3);
    changed.artifact.push(' ');
    let mut invalid = vec![
        (release(&key(), 3), "invalid release signature"),
        (release(&signer, 1), "release not newer"),
        (release(&signer, 2), "release not newer"),
        (release(&signer, MAX_NUMBER + 1), "invalid release number"),
        (changed, "artifact changed"),
        (
            signed(&signer, 3, artifact(3), &"a".repeat(64)),
            "contract changed",
        ),
    ];
    for (field, value, reason) in [
        ("memory_mb", json!(96), "view rights increased"),
        (
            "capabilities",
            json!(["read", "write"]),
            "not a read-only view",
        ),
        (
            "mcp_bindings",
            json!("{\"op\":true}"),
            "not a read-only view",
        ),
        ("skills_manifest", json!("[1]"), "not a read-only view"),
        ("host_id", json!("elsewhere"), "wrong target"),
        ("origin", json!("ThirdParty"), "wrong target"),
    ] {
        let mut pack = artifact(3);
        pack[field] = value;
        invalid.push((signed(&signer, 3, pack, CONTRACT), reason));
    }
    for (release, reason) in invalid {
        let error = home
            .switch(Change::Forward(release), |_| panic!("unexpected preflight"))
            .unwrap_err();
        assert_eq!(error.to_string(), reason);
    }
    assert_eq!(fs::read(path.join("selection"))?, before);
    assert_eq!(home.active.read()?.number, 2);
    assert!(Home::open(&path, policy(&signer), InMemory).is_err());
    Ok(())
}

#[test]
fn rollback_floor_replay_restart_and_corrupt_record() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("view");
    let signer = key();
    let mut home = Home::create(&path, policy(&signer), InMemory, release(&signer, 1))?;
    for n in 2..=4 {
        home.switch(Change::Forward(release(&signer, n)), |_| {})?;
    }
    home.switch(Change::Previous, |_| {})?;
    drop(home);
    let mut current = policy(&signer);
    current.floor = 3;
    let mut home = Home::open(&path, current.clone(), InMemory)?;
    assert_eq!(home.active.read()?.number, 3);
    assert!(
        home.switch(Change::Forward(release(&signer, 4)), |_| {})
            .is_err()
    );
    assert!(home.switch(Change::Baseline, |_| {}).is_err());
    drop(home);
    current.allow_read = false;
    assert!(Home::open(&path, current, InMemory)?.active.read().is_err());
    assert!(
        Home::open(&path, policy(&key()), InMemory)?
            .active
            .read()
            .is_err()
    );
    let mut home = Home::open(&path, policy(&signer), InMemory)?;
    home.switch(Change::Baseline, |_| {})?;
    drop(home);
    let mut home = Home::open(&path, policy(&signer), InMemory)?;
    assert_eq!(home.active.read()?.number, 1);
    assert!(
        home.switch(Change::Forward(release(&signer, 4)), |_| {})
            .is_err()
    );
    drop(home);
    fs::write(path.join("selection"), b"truncated")?;
    assert!(Home::open(&path, policy(&signer), InMemory).is_err());
    assert!(Home::create(&path, policy(&signer), InMemory, release(&signer, 1)).is_err());
    Ok(())
}

#[test]
fn recovery_rollback_restores_a_larger_accepted_view_within_policy() -> Result<()> {
    let signer = key();
    let mut large = artifact(1);
    large["memory_mb"] = json!(128);
    for rollback in [Change::Previous, Change::Baseline] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("view");
        let baseline = signed(&signer, 1, large.clone(), CONTRACT);
        let mut home = Home::create(&path, policy(&signer), InMemory, baseline)?;
        home.switch(Change::Forward(release(&signer, 2)), |_| {})?;
        drop(home);
        let mut limited = policy(&signer);
        limited.memory_mb = 64;
        let mut home = Home::open(&path, limited, InMemory)?;
        assert!(home.switch(Change::Previous, |_| {}).is_err());
        assert!(home.switch(Change::Baseline, |_| {}).is_err());
        drop(home);
        let mut home = Home::open(&path, policy(&signer), InMemory)?;
        home.switch(rollback, |_| {})?;
        assert_eq!(home.active.read()?.memory_mb, 128);
        assert_eq!(home.active.read()?.number, 1);
    }
    Ok(())
}

#[test]
fn recovery_after_contract_floor_or_key_change_keeps_the_highest_number() -> Result<()> {
    let signer = key();
    let replacement = key();
    let mut contract = policy(&signer);
    contract.contract = "b".repeat(64);
    let mut floor = policy(&signer);
    floor.floor = 4;
    for (current, signing) in [
        (contract, &signer),
        (floor, &signer),
        (policy(&replacement), &replacement),
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("view");
        let mut home = Home::create(&path, policy(&signer), InMemory, release(&signer, 1))?;
        for number in 2..=4 {
            home.switch(Change::Forward(release(&signer, number)), |_| {})?;
        }
        home.switch(Change::Previous, |_| {})?;
        drop(home);
        let before = fs::read(path.join("selection"))?;
        let mut home = Home::open(&path, current.clone(), InMemory)?;
        assert!(home.active.read().is_err());
        assert_eq!(home.journal.record()?.highest, 4);
        assert!(Home::open(&path, current.clone(), InMemory).is_err());
        let forward = |n| Change::Forward(signed(signing, n, artifact(n), &current.contract));
        for change in [Change::Previous, Change::Baseline, forward(4)] {
            assert!(
                home.switch(change, |_| panic!("unexpected preflight"))
                    .is_err()
            );
        }
        assert_eq!(fs::read(path.join("selection"))?, before);
        assert!(home.active.read().is_err());
        home.switch(forward(5), |_| {})?;
        assert_eq!(home.active.read()?.number, 5);
        assert_eq!(home.journal.record()?.highest, 5);
        drop(home);
        let restored = Home::open(&path, current, InMemory)?;
        assert_eq!(restored.active.read()?.number, 5);
        assert_eq!(restored.active.read()?.generation, 6);
    }
    Ok(())
}
