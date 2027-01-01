use anyhow::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};
fn hash(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}
pub fn package(root: &Path) -> Result<(Value, String)> {
    named(root, "codex")
}
pub fn named(root: &Path, provider: &str) -> Result<(Value, String)> {
    let mut key = b"\0\0\0\x0bssh-ed25519\0\0\0\x20".to_vec();
    key.extend([7; 32]);
    let key = format!("ssh-ed25519 {}", STANDARD.encode(key));
    let write = |name: &str, text: &[u8]| {
        fs::write(root.join(name), text).unwrap();
        hash(text)
    };
    let (manifest, program): (&[u8], &[u8]) = match provider {
        "matrix-pi-anthropic" => (
            include_bytes!("../../../../plugins/matrix-pi-anthropic/manifest.json"),
            include_bytes!("../../../../plugins/matrix-pi-anthropic/program.json"),
        ),
        "matrix-pi-openai" => (
            include_bytes!("../../../../plugins/matrix-pi-openai/manifest.json"),
            include_bytes!("../../../../plugins/matrix-pi-openai/program.json"),
        ),
        "codex-deepseek" => (
            include_bytes!("../../../../plugins/codex-deepseek/manifest.json"),
            include_bytes!("../../../../plugins/codex-deepseek/program.json"),
        ),
        "claude-deepseek" => (
            include_bytes!("../../../../plugins/claude-deepseek/manifest.json"),
            include_bytes!("../../../../plugins/claude-deepseek/program.json"),
        ),
        "deepseek-harness" => (
            include_bytes!("../../../../plugins/deepseek-harness/manifest.json"),
            include_bytes!("../../../../plugins/deepseek-harness/program.json"),
        ),
        "matrix-pi-deepseek" => (
            include_bytes!("../../../../plugins/matrix-pi-deepseek/manifest.json"),
            include_bytes!("../../../../plugins/matrix-pi-deepseek/program.json"),
        ),
        "grok" => (
            include_bytes!("../../../../plugins/grok/manifest.json"),
            include_bytes!("../../../../plugins/grok/program.json"),
        ),
        "antigravity" => (
            include_bytes!("../../../../plugins/antigravity/manifest.json"),
            include_bytes!("../../../../plugins/antigravity/program.json"),
        ),
        "claude-code" => (
            include_bytes!("../../../../plugins/claude-code/manifest.json"),
            include_bytes!("../../../../plugins/claude-code/program.json"),
        ),
        _ => (
            include_bytes!("../../../../plugins/codex/manifest.json"),
            include_bytes!("../../../../plugins/codex/program.json"),
        ),
    };
    let version = serde_json::from_slice::<Value>(manifest)?["version"].clone();
    let digest = hash(b"generation");
    let release = json!({"release":{
        "release_schema":1,"plugin_id":provider,"plugin_version":version,"plugin_kind":"agent_provider",
        "package_digest":hash(b"package"),"artifact_digest":digest,"artifact_url":"",
        "publisher":"cowboy-first-party","contract_fingerprint":"contract","component_release":"1",
        "signature":"fixture","supported_platforms":[{"os":"linux","architecture":"x86_64"}],
        "runtime_artifacts":[{"os":"linux","architecture":"x86_64","components":[{
            "kind":"agent_cli","slot":"cli","dependency":"runtime","version":"1","command":"sample","artifact_url":"",
            "artifact_digest":hash(b"runtime"),"artifact_format":"raw","probe":{"args":[],"timeout_ms":100}
        }]}]},"package_base64":STANDARD.encode(b"package"),"publisher_public_key":key});
    let grant = json!({"id":provider,"publisher":"cowboy-first-party","public_key":key,"rights":["start_worker","login","service_login"],
        "manifest_sha256":write("manifest.json",manifest),"program_sha256":write("program.json",program),
        "release_sha256":write("release.json",release.to_string().as_bytes())});
    write("grant", grant.to_string().as_bytes());
    Ok((version, digest))
}
