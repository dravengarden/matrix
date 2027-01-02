use super::*;

fn hash(v: &Value) -> String {
    let mut sorted = v.clone();
    sorted.sort_all_objects();
    format!("sha256:{:x}", Sha256::digest(sorted.to_string()))
}

// Sign a complete synthetic release. For the negative case even the
// publisher signs the incorrect artifact digest and the operator pins it.
pub fn package(root: &Path, wrong: bool, browser: bool) -> Result<Value> {
    signed(root, wrong, browser, ["demo", "1", "test"])
}
pub fn signed(
    root: &Path,
    wrong: bool,
    browser: bool,
    [id, version, publisher]: [&str; 3],
) -> Result<Value> {
    let key = root.join("publisher");
    ensure!(
        Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .status()?
            .success()
    );
    let public = fs::read_to_string(key.with_extension("pub"))?
        .split_whitespace()
        .take(2)
        .collect::<Vec<_>>()
        .join(" ");
    let (kind, schema, sdk, parts) = if browser {
        let part = json!({"kind":"machine_browser_runtime","slot":"runtime","dependency":"demo","version":"1","command":"demo",
            "artifact_url":"https://example.invalid/runtime","artifact_digest":format!("sha256:{}", "1".repeat(64)),"artifact_format":"tar_gz",
            "entrypoint":"launcher","probe":{"args":["--probe"],"timeout_ms":5000}});
        ("machine_browser", 7, "1.30.0", json!([part]))
    } else {
        ("workspace_extension", 3, "1.9.0", json!([]))
    };
    let platform = json!({"os":"linux","architecture":"x86_64"});
    let contract =
        json!({"id":id,"version":version,"schema_version":1,"supported_platforms":[platform]});
    let manifest = json!({"kind":kind,"id":id,"version":version,"schema_version":1,"component_release":"one","publisher":publisher,"components":[{"id":"cowboy.plugin-sdk","version":sdk}]});
    let mut package = json!({"manifest":manifest,"component_release":"one","payload":{"kind":kind,"contract":contract}});
    let fingerprint = hash(&package);
    package["contract_fingerprint"] = json!(fingerprint);
    package["package_schema"] = json!(1);
    let bytes = serde_json::to_vec(&package)?;
    let digest = format!("sha256:{:x}", Sha256::digest(&bytes));
    let mut release = json!({"release_schema":schema,"plugin_id":id,"plugin_version":version,"plugin_kind":kind,"package_digest":digest,"publisher":publisher,"contract_fingerprint":fingerprint,"component_release":"one","supported_platforms":[platform],"runtime_artifacts":[{"os":"linux","architecture":"x86_64","components":parts}]});
    let artifact = if wrong {
        format!("sha256:{}", "0".repeat(64))
    } else {
        hash(&release)
    };
    let ns = "cowboy-plugin-release-v1";
    let mut proof = format!("{ns}\n");
    for field in [
        id,
        version,
        &digest,
        &artifact,
        publisher,
        &fingerprint,
        "one",
    ] {
        proof.push_str(&format!("{}:{field}\n", field.len()));
    }
    let path = root.join("proof");
    fs::write(&path, proof)?;
    ensure!(
        Command::new("ssh-keygen")
            .args(["-Y", "sign", "-n", ns, "-f"])
            .arg(key)
            .arg(path)
            .status()?
            .success()
    );
    release["artifact_digest"] = json!(artifact);
    release["artifact_url"] = json!("https://example.invalid/package");
    release["signature"] = json!(fs::read_to_string(root.join("proof.sig"))?);
    let file = root.join("pin");
    fs::write(&file,json!({"release":release,"publisher_public_key":public,"package_base64":STANDARD.encode(bytes)}).to_string())?;
    Ok(json!({"file":file,"publisher_public_key":public,"artifact_digest":artifact,"plugin_id":id}))
}

async fn check(case: &str) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let path = setup(root)?;
    let mut config: Value = serde_json::from_slice(&fs::read(&path)?)?;
    config["extension_catalog"] = json!([package(root, case == "digest", case == "browser")?]);
    fs::write(&path, config.to_string())?;
    service::host::initialize(&Config::read(&path)?).await?;
    let expires = clock::wall()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs()
        + 300;
    fs::write(
        root.join("auth/persons")
            .join(format!("{:x}", Sha256::digest("synthetic"))),
        json!({"issuer":config["signin"]["issuer"],"subject":"person","expires":expires})
            .to_string(),
    )?;
    let mut bare = None;
    match case {
        "missing" => fs::remove_file(root.join("pin"))?,
        "changed" => fs::write(root.join("pin"), b"{}")?,
        "verifier" => {
            for tool in ["workerd", "bash", "setpriv"] {
                let path = std::env::split_paths(&std::env::var_os("PATH").context("PATH")?)
                    .map(|p| p.join(tool))
                    .find(|p| p.is_file())
                    .context("missing test tool")?;
                std::os::unix::fs::symlink(path, root.join(tool))?;
            }
            let mut program = tokio::process::Command::new(BIN);
            program.env("PATH", root);
            bare = Some(program);
        }
        _ => {}
    }
    let host = match bare {
        Some(program) => Process::launch(&path, program).await?,
        None => Process::start(&path).await?,
    };
    host.health().await?;
    if case == "verifier" {
        // The synthetic Machine still signs on the test side. The service
        // process has only the Pack tools and must check the proof itself.
        let (key, encryption) = websocket::enroll(&host, root).await?;
        let socket = online(&host, &key, &encryption).await?;
        drop(socket);
    }
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (status, body) = host.request("/v1/projects", None, &headers).await?;
    assert_eq!(status, 200);
    let offers: Value = serde_json::from_str(&body)?;
    let code = host
        .request("/v1/extension-management", None, &headers)
        .await?
        .0;
    if case == "browser" {
        let (_, body) = host
            .request("/v1/extension-management", None, &headers)
            .await?;
        let body: Value = serde_json::from_str(&body)?;
        assert_eq!(body["plugins"][0]["plugin_kind"], "machine_browser");
    }
    if matches!(case, "valid" | "browser") {
        assert_eq!(offers["settings_extension_management"], true);
        assert_eq!(code, 200);
    } else {
        assert!(offers["settings_extension_management"].is_null());
        assert!(
            offers["extension_management_reason"]
                .as_str()
                .is_some_and(|s| s.contains("extension"))
        );
        assert_ne!(code, 200);
    }
    host.stop().await
}
#[tasks::test]
async fn valid_pin_is_offered() -> Result<()> {
    check("valid").await
}
#[tasks::test]
async fn pinned_machine_browser_is_offered() -> Result<()> {
    check("browser").await
}
#[tasks::test]
async fn missing_pin_closes_only_extensions() -> Result<()> {
    check("missing").await
}
#[tasks::test]
async fn changed_pin_closes_only_extensions() -> Result<()> {
    check("changed").await
}
#[tokio::test]
async fn missing_verifier_closes_only_extensions() -> Result<()> {
    check("verifier").await
}
#[tasks::test]
async fn signed_but_wrong_release_digest_is_refused() -> Result<()> {
    check("digest").await
}
