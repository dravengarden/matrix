use super::*;
use crate::package::digest;
use base64::{Engine, engine::general_purpose::STANDARD};
use machine_wire::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

struct Fixture {
    root: PathBuf,
    manifest: Value,
    program: Value,
    desired: Value,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
fn key() -> String {
    let mut b = b"\0\0\0\x0bssh-ed25519\0\0\0\x20".to_vec();
    b.extend([7; 32]);
    format!("ssh-ed25519 {}", STANDARD.encode(b))
}
fn fixture(version: &str) -> Fixture {
    let root = std::env::temp_dir().join(format!("package-{}", getrandom::u64().unwrap()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    fs::create_dir(root.join("plugin")).unwrap();
    Fixture {
        root,
        manifest: json!({"id":"sample","version":version,"actors":[],"contract_version":"1","requested_rights":["start_worker","login"],"settings_schema":"{}","machine_program":"program.json"}),
        program: json!({"publisher":"sample-publisher","release":"release.json","method":"device","portable_schema":"data","projection_schema":"home"}),
        desired: json!({"release":{
            "release_schema":1,"plugin_id":"sample","plugin_version":version,"plugin_kind":"agent_provider",
            "package_digest":digest(b"package"),"artifact_digest":digest(version.as_bytes()),"artifact_url":"",
            "publisher":"sample-publisher","contract_fingerprint":"contract","component_release":"1",
            "signature":"fake","supported_platforms":[{"os":"linux","architecture":"x86_64"}],
            "runtime_artifacts":[{"os":"linux","architecture":"x86_64","components":[{
                "kind":"agent_cli","slot":"cli","dependency":"runtime","version":"1","command":"sample","artifact_url":"",
                "artifact_digest":digest(b"runtime"),"artifact_format":"raw","probe":{"args":[],"timeout_ms":100}
            }]}]
        },"package_base64":STANDARD.encode(b"package"),"publisher_public_key":key()}),
    }
}
fn load(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}
impl Fixture {
    fn dir(&self) -> PathBuf {
        self.root.join("plugin")
    }
    fn policy(&self, rights: Value) -> Policy {
        let write = |name: &str, v: &Value| {
            let bytes = serde_json::to_vec(v).unwrap();
            fs::write(self.dir().join(name), &bytes).unwrap();
            digest(&bytes)
        };
        let grant = json!({"id":self.manifest["id"],"publisher":self.program["publisher"],"public_key":key(),"rights":rights,
            "manifest_sha256":write("manifest.json",&self.manifest),"program_sha256":write("program.json",&self.program),
            "release_sha256":write("release.json",&self.desired)});
        let file = self.root.join("grant");
        fs::write(&file, grant.to_string()).unwrap();
        Policy::load(&file).unwrap()
    }
    fn check(&self) -> Result<Package> {
        self.policy(self.manifest["requested_rights"].clone())
            .check(&self.dir())
    }
    fn inventory(&self) -> PluginInventory {
        serde_json::from_value(json!({"plugin_id":self.manifest["id"],"plugin_version":self.manifest["version"],"plugin_kind":"agent_provider",
            "generation_digest":self.desired["release"]["artifact_digest"],"contract_fingerprint":"contract",
            "state":"active","active_session_leases":0,"replica_state":"absent","materialization_state":"not_installed"})).unwrap()
    }
    fn install(&self, registry: &mut Registry) {
        registry
            .install(self.check().unwrap(), &self.inventory())
            .unwrap();
    }
}
#[test]
fn directory_only() {
    let mut registry = Registry::default();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    for entry in fs::read_dir(root).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.join("program.json").exists() {
            continue;
        }
        let mut f = fixture("1");
        f.manifest = load(&dir.join("manifest.json"));
        f.program = load(&dir.join("program.json"));
        let id = dir.file_name().unwrap().to_str().unwrap();
        assert_eq!(id, f.manifest["id"]);
        let r = &mut f.desired["release"];
        r["plugin_id"] = json!(id);
        r["plugin_version"] = f.manifest["version"].clone();
        r["publisher"] = f.program["publisher"].clone();
        r["artifact_digest"] = json!(digest(id.as_bytes()));
        f.install(&mut registry);
        assert!(registry.current(id).unwrap().allows("login"));
    }
    let previous = registry.active.len();
    assert!(previous >= 2);
    let f = fixture("1");
    f.install(&mut registry);
    assert_eq!(registry.current("sample").unwrap().manifest().version, "1");
    registry.retire(&digest(b"1")).unwrap();
    assert!(registry.current("sample").is_none());
    assert_eq!(registry.active.len(), previous);
}
#[test]
fn more_rights_stay_inactive() {
    let mut registry = Registry::default();
    fixture("1").install(&mut registry);
    let mut f = fixture("2");
    f.manifest["requested_rights"] = json!(["start_worker", "login", "extra"]);
    assert!(
        f.policy(json!(["start_worker", "login"]))
            .check(&f.dir())
            .is_err()
    );
    assert_eq!(registry.current("sample").unwrap().manifest().version, "1");
    f.install(&mut registry);
    assert!(registry.current("sample").unwrap().allows("extra"));
}
#[test]
fn checks_shape_and_identity() {
    let mut f = fixture("1");
    f.manifest["contract_version"] = json!("2");
    assert!(f.check().is_err());
    f.manifest["contract_version"] = json!("1");
    f.manifest["extra"] = json!(true);
    assert!(f.check().is_err());
    f.manifest.as_object_mut().unwrap().remove("extra");
    f.desired["publisher_public_key"] = json!("different");
    assert!(f.check().is_err());
    f.desired["publisher_public_key"] = json!(key());
    f.desired["package_base64"] = json!(STANDARD.encode("different"));
    assert!(f.check().is_err());
    f.desired["package_base64"] = json!(STANDARD.encode("package"));
    let policy = f.policy(json!(["start_worker", "login"]));
    f.program["method"] = json!("changed");
    fs::write(f.dir().join("program.json"), f.program.to_string()).unwrap();
    assert!(policy.check(&f.dir()).is_err());
}
#[test]
fn stale_inventory() {
    let f = fixture("1");
    let mut observed = f.inventory();
    observed.generation_digest = digest(b"2");
    let mut registry = Registry::default();
    assert!(registry.install(f.check().unwrap(), &observed).is_err());
    assert!(registry.current("sample").is_none());
}
#[test]
fn turns_change_only_after_detach() {
    let mut registry = Registry::default();
    let old = fixture("1");
    old.install(&mut registry);
    let first = digest(b"1");
    assert!(matches!(
        registry.begin("s", "sample", "a"),
        Ok(Start::Ready(_))
    ));
    fixture("2").install(&mut registry);
    assert!(registry.begin("s", "sample", "b").is_err());
    assert!(registry.detached("s", &first).is_err());
    assert!(registry.finished("s", &first, "stale").is_err());
    registry.finished("s", &first, "a").unwrap();
    assert!(registry.retire(&first).is_err());
    assert!(matches!(registry.begin("s","sample","b"),Ok(Start::Hibernate(d)) if d==first));
    registry.detached("s", &first).unwrap();
    assert!(
        matches!(registry.begin("s","sample","b"),Ok(Start::Ready(p)) if p.manifest().version=="2")
    );
    old.install(&mut registry);
    assert_eq!(registry.current("sample").unwrap().manifest().version, "1");
    assert!(registry.retire(&digest(b"2")).is_err());
}
#[test]
fn offline_cache_and_trust() {
    let f = fixture("1");
    let package = f.check().unwrap();
    let target = &package.desired().release.supported_platforms[0];
    let hash = digest(b"runtime");
    let file = f.dir().join(&hash[7..]);
    fs::write(&file, b"broken").unwrap();
    assert!(package.preload(&f.root, &f.dir(), target).is_err());
    fs::write(&file, b"runtime").unwrap();
    package.preload(&f.root, &f.dir(), target).unwrap();
    package.preload(&f.root, &f.dir(), target).unwrap();
    let cache = f.root.join("artifact-cache").join(&hash[7..]);
    assert!(cache.metadata().unwrap().permissions().readonly());
    assert_eq!(fs::read(cache).unwrap(), b"runtime");
    let pin = f.root.join("plugins/trust/sample-publisher.pub");
    assert_eq!(fs::read_to_string(&pin).unwrap(), key());
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&pin, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(package.preload(&f.root, &f.dir(), target).is_err());
    fs::remove_file(&pin).unwrap();
    fs::write(&pin, "other").unwrap();
    fs::set_permissions(&pin, fs::Permissions::from_mode(0o400)).unwrap();
    assert!(package.preload(&f.root, &f.dir(), target).is_err());
    assert_eq!(fs::read_to_string(pin).unwrap(), "other");
}

fn named() -> ProviderAccountId {
    "11111111-1111-4111-8111-111111111111"
        .to_string()
        .try_into()
        .unwrap()
}
fn destination(recipient: [u8; 32]) -> Destination {
    Destination {
        machine: "fixture".into(),
        connection: 1,
        recipient,
        fingerprint: "auth".into(),
    }
}
#[test]
fn native_only() {
    let p = fixture("1").check().unwrap();
    assert!(
        p.login("request".into(), ProviderAccountId::default(), 1)
            .is_err()
    );
    let (frame, _) = p
        .login("request".into(), named(), 1)
        .unwrap()
        .begin("fixture".into(), "auth".into())
        .unwrap();
    assert_eq!(
        frame,
        json!({"type":"command","command":{"command":"begin_native_login","request_id":"request","provider":"sample","account_id":named(),
        "spec":{"generation":1,"method":"device","provider_version":"1","generation_digest":digest(b"1")}}})
    );
    assert!(
        p.service_login("request".into(), named(), 1, destination([1; 32]))
            .is_err()
    );
}

struct Fake;
impl Signer for Fake {
    fn public_key(&self) -> String {
        key()
    }
    fn sign(&self, ns: &str, proof: &[u8]) -> Result<String> {
        assert_eq!(ns, "cowboy-provider-auth-v1");
        assert!(proof.starts_with(b"cowboy-provider-auth-envelope-v1\n1:2\n6:sample\n"));
        assert!(proof.ends_with(format!("36:{}\n", named().as_str()).as_bytes()));
        Ok(digest(proof))
    }
}
fn candidate() -> MachineEvent {
    MachineEvent::ServiceAuthCandidate {
        request_id: "request".into(),
        provider_id: "sample".into(),
        account_id: named(),
        native_identity: None,
        auth_method: "device".into(),
        provider_version: "1".into(),
        generation_digest: digest(b"1"),
        auth_contract_fingerprint: "auth".into(),
        portable_schema: "data".into(),
        bundle: BTreeMap::from([("item".into(), STANDARD.encode(b"synthetic"))]),
        account_label: None,
    }
}
#[test]
fn sealing_binds_request_and_recipient() {
    use chacha20poly1305::{
        KeyInit, XChaCha20Poly1305,
        aead::{Aead, Payload},
    };
    use x25519_dalek::{EphemeralSecret, PublicKey};
    let mut f = fixture("1");
    f.manifest["requested_rights"] = json!(["login", "service_login"]);
    let p = f.check().unwrap();
    let secret = EphemeralSecret::random_from_rng(rand_core::OsRng);
    let public = PublicKey::from(&secret).to_bytes();
    let pending = |recipient| {
        p.service_login("request".into(), named(), 2, destination(recipient))
            .unwrap()
            .1
    };
    assert!(
        pending(public)
            .seal("fixture", 2, candidate(), &Fake)
            .is_err()
    );
    assert!(
        pending(public)
            .seal("other", 1, candidate(), &Fake)
            .is_err()
    );
    let mut wrong = candidate();
    if let MachineEvent::ServiceAuthCandidate { request_id, .. } = &mut wrong {
        *request_id = "other".into();
    }
    assert!(pending(public).seal("fixture", 1, wrong, &Fake).is_err());
    assert!(
        pending([0; 32])
            .seal("fixture", 1, candidate(), &Fake)
            .is_err()
    );
    let envelope = pending(public)
        .seal("fixture", 1, candidate(), &Fake)
        .unwrap();
    let peer: [u8; 32] = STANDARD
        .decode(envelope.ephemeral_public_key)
        .unwrap()
        .try_into()
        .unwrap();
    let shared = secret.diffie_hellman(&PublicKey::from(peer));
    let key = Sha256::new()
        .chain_update(b"cowboy-provider-auth-seal-v1\0")
        .chain_update(shared.as_bytes())
        .finalize();
    let nonce: [u8; 24] = STANDARD.decode(envelope.nonce).unwrap().try_into().unwrap();
    let aad = format!("2\nsample\n2\nauth\nhome\napply\n{}\n", named().as_str());
    let plain = XChaCha20Poly1305::new(&key)
        .decrypt(
            (&nonce).into(),
            Payload {
                msg: &STANDARD.decode(envelope.ciphertext).unwrap(),
                aad: aad.as_bytes(),
            },
        )
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&plain).unwrap(),
        json!({"portable_schema":"data","method_id":"device","values":{"item":STANDARD.encode(b"synthetic")}})
    );
}

#[test]
fn grant_cannot_add_an_unrequested_start() {
    let mut f = fixture("1");
    f.manifest["requested_rights"] = json!(["login"]);
    let package = f
        .policy(json!(["start_worker", "login"]))
        .check(&f.dir())
        .unwrap();
    let mut registry = Registry::default();
    registry.install(package, &f.inventory()).unwrap();
    assert!(registry.begin("s", "sample", "a").is_err());
}
#[test]
fn restored_attempt_remains_pinned() {
    let mut registry = Registry::default();
    fixture("1").install(&mut registry);
    let first = digest(b"1");
    registry.restore("s", &first, Some("a".into())).unwrap();
    assert!(registry.restore("s", &first, None).is_err());
    assert!(registry.begin("s", "sample", "a").is_err());
    assert!(registry.retire(&first).is_err());
}

#[test]
fn lost_login_completion_uses_only_lookup() {
    let p = fixture("1").check().unwrap();
    let mut pending = p
        .login("request".into(), named(), 1)
        .unwrap()
        .track("fixture".into(), "auth".into())
        .unwrap();
    let profile = json!({"request_id":"request","provider_id":"sample","account_id":named(),"generation":1,"method":"device","provider_version":"1",
        "generation_digest":digest(b"1"),"auth_contract_fingerprint":"auth","identity":{"authority":"issuer","subject":"subject"}});
    let completed =
        json!({"type":"event","event":{"event":"native_profile_completed","profile":profile}})
            .to_string();
    assert!(
        pending
            .evidence("fixture", completed.as_bytes(), None)
            .is_ok()
    );
    let frame = pending.query("query".into()).unwrap();
    assert_eq!(frame["command"]["command"], "query_native_profile");
    assert_eq!(frame["command"]["login_request_id"], "request");
    assert!(
        pending
            .evidence("fixture", completed.as_bytes(), None)
            .is_err()
    );
    let mut reply = json!({"type":"event","event":{"event":"native_profile_observed","request_id":"query","profile":profile}});
    let read = |source: &str, v: &Value| pending.evidence(source, v.to_string().as_bytes(), None);
    assert_eq!(read("fixture", &reply).unwrap().subject, "subject");
    assert!(read("other", &reply).is_err());
    reply["event"]["profile"]["generation"] = json!(2);
    assert!(read("fixture", &reply).is_err());
    reply["event"]["profile"] = json!(null);
    assert!(read("fixture", &reply).is_err());
}
