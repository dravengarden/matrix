use super::*;
use std::{fs, os::unix::fs::PermissionsExt};

#[test]
fn extension_dispatch_rechecks_browser_proof() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let file = root.join("client");
    fs::write(
        &file,
        include_bytes!("../../../../signin/testdata/client.json"),
    )?;
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
    let auth = SignIn::open(signin::Config {
        issuer: "https://issuer.test/oauth2/v4".into(),
        client_id: "AQEBAQEBAQEBAQEBAQEBAQ".into(),
        registration: signin::Registration::V4 {
            account_epoch: 5,
            key_generation: 3,
            capability_generation: 2,
        },
        owner: "person".into(),
        public_origin: "https://service.invalid".into(),
        session_seconds: 600,
        state_dir: root.join("auth"),
        client_secret_file: file,
    })?;
    let db = Journal::create(&root.join("db"), &root.join("stamp"))?;
    let mut headers = HeaderMap::new();
    headers.insert(header::ORIGIN, "https://service.invalid".parse()?);
    headers.insert(header::COOKIE, "__Host-session=gone".parse()?);
    let authorize = dispatch_guard(auth, Approval::Browser("person".into(), headers), db, None);
    assert_eq!(authorize(&Value::Null).unwrap_err(), Code::FORBIDDEN);
    Ok(())
}

#[test]
fn foreign_receipt_with_matching_request_digest_is_refused() {
    let step = InstallStep {
        schema: 1,
        operation_id: "installation-00000001".into(),
        service_id: "service".into(),
        machine_id: "fixture".into(),
        plan_digest: hash(b"plan"),
        plugin_id: "demo".into(),
        plugin_kind: PluginKind::WorkspaceExtension,
        plugin_version: "1".into(),
        generation_digest: hash(b"generation"),
        contract_fingerprint: hash(b"contract"),
        envelope_digest: hash(b"envelope"),
        expected: InstallTarget::Vacant {},
        expires_at_ms: 1234,
    };
    let request = digest(&step).unwrap();
    verify_step(&step, &step, &request).unwrap();
    let mut other = step.clone();
    other.machine_id = "other".into();
    assert_eq!(verify_step(&step, &other, &request), Err(UNKNOWN));
    assert_eq!(
        verify_step(&step, &step, &digest(&other).unwrap()),
        Err(UNKNOWN)
    );
}
