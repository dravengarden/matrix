//! Exact offline envelopes. Authority comes from a separate host pin, never a browser or a package.
use super::hash;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use machine_wire::{DesiredPlugin, PluginKind};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::host) struct Pin {
    file: PathBuf,
    publisher_public_key: String,
    artifact_digest: String,
    plugin_id: String,
}
pub(super) struct Release {
    pub desired: DesiredPlugin,
    pub public: Value,
}
const NS: &str = "cowboy-plugin-release-v1";
impl Pin {
    pub(super) fn load(&self) -> Result<Release> {
        let mut bytes = Vec::new();
        ensure!(
            self.file.is_absolute() && self.file.symlink_metadata()?.is_file(),
            "expected release file"
        );
        fs::File::open(&self.file)?
            .take(2097153)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= super::fetch::MAX_BYTES,
            "extension too large"
        );
        let desired: DesiredPlugin = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("invalid extension envelope"))?;
        self.check(desired)
    }
    fn check(&self, desired: DesiredPlugin) -> Result<Release> {
        ensure!(
            desired.release.plugin_id == self.plugin_id
                && desired.release.artifact_digest == self.artifact_digest
                && desired.publisher_public_key == self.publisher_public_key,
            "not a pinned extension"
        );
        inspect(desired)
    }
}
/// Everything that the envelope alone can prove. Whose key it carries is for
/// the caller to judge: here it only signs these exact bytes.
pub(super) fn inspect(desired: DesiredPlugin) -> Result<Release> {
    let r = &desired.release;
    let browser = r.plugin_kind == PluginKind::MachineBrowser;
    ensure!(
        r.plugin_kind.managed()
            && desired.host_bundle_base64.is_none()
            && r.host_bundle_digest.is_none()
            && r.artifact_url.starts_with("https://")
            && r.runtime_artifacts.len() == r.supported_platforms.len()
            && r.runtime_artifacts.iter().all(|a| if browser {
                a.components.len() == 1
            } else {
                a.components.is_empty()
            })
            && r.supported_platforms.iter().all(|p| r
                .runtime_artifacts
                .iter()
                .filter(|a| a.os == p.os && a.architecture == p.architecture)
                .count()
                == 1)
            && !r.supported_platforms.is_empty()
            && if browser {
                r.release_schema == 7
            } else {
                matches!(r.release_schema, 3 | 8)
            },
        "not a supported extension"
    );
    let bytes = STANDARD.decode(&desired.package_base64)?;
    ensure!(hash(&bytes) == r.package_digest, "wrong extension bytes");
    let pkg: Value = serde_json::from_slice(&bytes)?;
    let m = &pkg["manifest"];
    let payload = &pkg["payload"];
    let c = &payload["contract"];
    let kind = if browser {
        "machine_browser"
    } else {
        "workspace_extension"
    };
    ensure!(
        c["supported_platforms"] == json!(r.supported_platforms)
            && m["kind"] == kind
            && payload["kind"] == kind
            && m["id"] == r.plugin_id
            && c["id"] == r.plugin_id
            && m["version"] == r.plugin_version
            && c["version"] == r.plugin_version
            && pkg["contract_fingerprint"] == r.contract_fingerprint
            && m["publisher"] == r.publisher
            && pkg["component_release"] == r.component_release
            && m["component_release"] == r.component_release
            && pkg["package_schema"] == 1
            && m["schema_version"] == 1
            && matches!(
                (r.release_schema, c["schema_version"].as_u64()),
                (3, Some(1 | 2)) | (7, Some(1)) | (8, Some(3))
            ),
        "extension contract mismatch"
    );
    let mut identity = serde_json::to_value(r)?;
    let obj = identity.as_object_mut().context("release")?;
    for k in ["artifact_digest", "artifact_url", "signature"] {
        obj.remove(k);
    }
    identity.sort_all_objects();
    let mut contract =
        json!({"manifest":m,"component_release":r.component_release,"payload":payload});
    contract.sort_all_objects();
    ensure!(
        hash(&serde_json::to_vec(&identity)?) == r.artifact_digest
            && hash(&serde_json::to_vec(&contract)?) == r.contract_fingerprint,
        "extension digest mismatch"
    );
    let mut proof = format!("{NS}\n");
    for field in [
        &r.plugin_id,
        &r.plugin_version,
        &r.package_digest,
        &r.artifact_digest,
        &r.publisher,
        &r.contract_fingerprint,
        &r.component_release,
    ] {
        proof.push_str(&format!("{}:{field}\n", field.len()));
    }
    verify(
        &desired.publisher_public_key,
        &r.signature,
        proof.as_bytes(),
    )?;
    let sdk = m["components"]
        .as_array()
        .context("extension components")?
        .iter()
        .find(|v| v["id"] == "cowboy.plugin-sdk")
        .context("missing sdk")?;
    let public = json!({"package_digest":r.package_digest,"plugin_kind":kind,"plugin_id":r.plugin_id,"plugin_version":r.plugin_version,"artifact_digest":r.artifact_digest,
            "release_state":"ready","supported_platforms":r.supported_platforms,"publisher":r.publisher,
            "compatibility_requirements":{"manifest_schema":m["schema_version"],"package_schema":pkg["package_schema"],"release_schema":r.release_schema,
                "plugin_sdk_version":sdk["version"],"plugin_kind":kind,"payload_schema":c["schema_version"]}});
    Ok(Release { desired, public })
}
fn verify(key: &str, signature: &str, proof: &[u8]) -> Result<()> {
    super::super::trust::signing_key(key)?;
    ensure!(signature.len() <= 16384, "signature too long");
    let signature = if signature.starts_with("-----BEGIN SSH SIGNATURE-----") {
        signature.as_bytes().to_vec()
    } else {
        STANDARD.decode(signature)?
    };
    ensure!(
        signature.starts_with(b"-----BEGIN SSH SIGNATURE-----") && signature.len() <= 8192,
        "unsigned extension"
    );
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("allowed"), format!("publisher {key}\n"))?;
    fs::write(dir.path().join("signature"), signature)?;
    let path = std::env::var_os("PATH").context("missing PATH")?;
    let verifier = std::env::split_paths(&path)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("ssh-keygen"))
        .find(|p| p.is_file())
        .context("missing verifier")?;
    let mut child = Command::new(verifier)
        .env_clear()
        .current_dir(dir.path())
        .args([
            "-Y",
            "verify",
            "-f",
            "allowed",
            "-I",
            "publisher",
            "-n",
            NS,
            "-s",
            "signature",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let sent = child.stdin.take().context("missing pipe")?.write_all(proof);
    ensure!(
        child.wait()?.success() && sent.is_ok(),
        "invalid extension signature"
    );
    Ok(())
}

#[test]
fn publisher_proof_checks_the_exact_release_and_key() -> Result<()> {
    let root = tempfile::tempdir()?;
    let key = root.path().join("signer");
    ensure!(
        Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .status()?
            .success(),
        "key generation"
    );
    let public = fs::read_to_string(key.with_extension("pub"))?
        .split_whitespace()
        .take(2)
        .collect::<Vec<_>>()
        .join(" ");
    let proof = root.path().join("release");
    fs::write(&proof, b"signed input")?;
    ensure!(
        Command::new("ssh-keygen")
            .args(["-Y", "sign", "-n", NS, "-f"])
            .arg(&key)
            .arg(&proof)
            .status()?
            .success(),
        "signing"
    );
    let signature = fs::read_to_string(proof.with_extension("sig"))?;
    verify(&public, &signature, b"signed input")?;
    verify(&public, &STANDARD.encode(&signature), b"signed input")?;
    assert!(verify(&public, &signature, b"different input").is_err());
    assert!(verify(&public, "", b"signed input").is_err());
    assert!(verify("untrusted", &signature, b"signed input").is_err());
    Ok(())
}

// Check the signed hello before transfer even if the caller bypasses the picker.
pub(super) fn compatible(release: &Value, machine: &Value) -> bool {
    use semver::Version;
    let requirements = &release["compatibility_requirements"];
    let contracts = &machine["plugin_contracts"];
    let version = |v: &Value| {
        v["plugin_sdk_version"]
            .as_str()
            .and_then(|s| Version::parse(s).ok())
    };
    let (Some(required), Some(installed)) = (version(requirements), version(contracts)) else {
        return false;
    };
    let minimum = match requirements["payload_schema"].as_u64() {
        Some(1) if requirements["plugin_kind"] == "machine_browser" => Version::new(1, 14, 0),
        Some(1) => Version::new(1, 9, 0),
        Some(2) => Version::new(1, 10, 0),
        Some(3) => Version::new(1, 26, 0),
        _ => return false,
    };
    installed.major == required.major
        && required >= minimum
        && installed >= required
        && ["manifest", "package", "release"].into_iter().all(|name| {
            let min = contracts[format!("min_{name}_schema")].as_u64();
            let max = contracts[format!("max_{name}_schema")].as_u64();
            let requested = requirements[format!("{name}_schema")].as_u64();
            matches!((min,max,requested),(Some(lo),Some(hi),Some(n)) if lo>0 && lo<=n && n<=hi)
        })
        && release["supported_platforms"]
            .as_array()
            .is_some_and(|rows| {
                rows.iter().any(|p| {
                    p["os"] == machine["platform"] && p["architecture"] == machine["architecture"]
                })
            })
}

#[test]
fn extension_transfer_requires_the_current_machine_contract() {
    let release = json!({"compatibility_requirements":{"plugin_sdk_version":"1.26.0","manifest_schema":1,
        "package_schema":1,"release_schema":8,"payload_schema":3},"supported_platforms":[{"os":"linux","architecture":"x86_64"}]});
    let machine = json!({"platform":"linux","architecture":"x86_64","plugin_contracts":{"plugin_sdk_version":"1.30.0",
        "min_release_schema":1,"max_release_schema":8,"min_manifest_schema":1,"max_manifest_schema":1,"min_package_schema":1,"max_package_schema":1}});
    assert!(compatible(&release, &machine));
    for (key, value) in [
        ("plugin_sdk_version", json!("1.25.0")),
        ("plugin_sdk_version", json!("2.0.0")),
        ("max_release_schema", json!(7)),
        ("min_package_schema", Value::Null),
    ] {
        let mut old = machine.clone();
        old["plugin_contracts"][key] = value;
        assert!(!compatible(&release, &old));
    }
    let mut other = machine;
    other["architecture"] = json!("aarch64");
    assert!(!compatible(&release, &other));
}
