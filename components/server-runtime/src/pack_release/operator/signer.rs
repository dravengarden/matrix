//! One request per service process. Only the protected service unit sets the
//! toolchain, origin, transport and credential directory. No caller arguments.
use super::*;
use crate::local_operator::{read_host_toml, uid};
use std::{io::Write, os::unix::fs::MetadataExt, process::Command};

const SETTINGS: &str = "/etc/matrix/view-signer.toml";
const SSH: &str = "/etc/matrix/view-reader.ssh";
const STATE: &str = "/var/lib/matrix-view-signer";

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Settings {
    enabled: bool,
    signer_uid: u32,
    approved_base: String,
}

fn signing_policy() -> Result<Option<Settings>> {
    read_host_toml(Path::new(SETTINGS))
}

fn oid(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn request(input: impl Read) -> Result<String> {
    let mut commit = String::new();
    input.take(41).read_to_string(&mut commit)?;
    ensure!(oid(&commit), "expected one full commit");
    Ok(commit)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Review {
    purpose: String,
    commit: String,
    tree: String,
    base: String,
    call: String,
    requester: String,
    provider: String,
    account: String,
    preset: String,
    verdict: String,
    open_high_or_critical: u32,
}

impl Review {
    fn check(&self, commit: &str, base: &str) -> Result<()> {
        ensure!(
            self.purpose == "view_release"
                && self.verdict == "approve"
                && self.open_high_or_critical == 0
                && self.commit == commit
                && self.base == base
                && oid(&self.tree)
                && [
                    &self.call,
                    &self.account,
                    &self.requester,
                    &self.provider,
                    &self.preset
                ]
                .iter()
                .all(|v| !v.trim().is_empty())
                && !crate::provider_family::same_family(&self.requester, &self.provider),
            "no independent review for this release"
        );
        Ok(())
    }
}

fn transport(commit: &str) -> Result<Review> {
    require_root_path(Path::new(SSH))?;
    let mut child = Command::new("ssh")
        .env_clear()
        .args([
            "-F",
            SSH,
            "-T",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oForwardAgent=no",
            "-oIdentitiesOnly=yes",
            "-oIdentityAgent=none",
            "-oClearAllForwardings=yes",
            "-oConnectTimeout=5",
            "review-reader",
        ])
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .context("no relay input")?
        .write_all(commit.as_bytes())?;
    let out = child.wait_with_output()?;
    ensure!(
        out.status.success() && out.stdout.len() <= 8192,
        "review reader unavailable"
    );
    Ok(serde_json::from_slice(&out.stdout)?)
}

fn build(script: &str, review: &Review) -> Result<std::process::Output> {
    let mut command = Command::new("bash");
    command
        .env_clear()
        .current_dir(Path::new(STATE).join("source"));
    for key in ["PATH", "TMPDIR", "NIX_LD", "SSL_CERT_FILE"] {
        command.env(
            key,
            std::env::var_os(key).context("missing pinned build environment")?,
        );
    }
    Ok(command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ALLOW_PROTOCOL", "https")
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "core.hooksPath")
        .env("GIT_CONFIG_VALUE_0", "/dev/null")
        .args([
            "-ec",
            script,
            "view-release",
            &review.commit,
            &review.tree,
            &review.base,
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?)
}

fn build_reason(code: Option<i32>) -> &'static str {
    match code {
        Some(41) => "main_changed",
        Some(42) => "review_binding_changed",
        Some(43) => "outside_view_rules",
        Some(44) => "gate_failed",
        Some(45) => "rebuild_failed",
        _ => "build_failed",
    }
}

fn credential() -> Result<SigningKey> {
    let directory = PathBuf::from(
        std::env::var_os("CREDENTIALS_DIRECTORY").context("missing service credential")?,
    );
    let seed = crate::local_operator::fixed_credential::<SEED_LEN>(&directory.join("view-seed"))?;
    Ok(SigningKey::from_seed(&seed))
}

fn durable(dir: &Path, name: &str, value: &Value) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut file, value)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(dir.join(name))?;
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

// The directory lock covers the whole job. Reserve both identities before
// signing. A crash may skip a number, never reuse it or reissue a commit.
// The Controller separately reserves the tree across commit aliases.
fn reserve(dir: &Path, review: &Review) -> Result<u64> {
    let mut highest = 0u64;
    for entry in fs::read_dir(dir)? {
        let name = entry?.file_name();
        if let Some(n) = name
            .to_str()
            .context("unexpected journal entry")?
            .strip_prefix("number-")
        {
            highest = highest.max(n.parse()?);
        }
    }
    ensure!(highest < MAX_NUMBER, "release numbers exhausted");
    let number = highest + 1;
    durable(
        dir,
        &review.commit,
        &json!({"number":number,"review":review}),
    )?;
    durable(
        dir,
        &format!("number-{number}"),
        &json!({"commit":review.commit}),
    )?;
    Ok(number)
}

impl Profile {
    fn issue(&self, dir: &Path, review: &Review, built: &str, key: &SigningKey) -> Result<Release> {
        ensure!(
            built.split('\n').nth(1) == Some(review.commit.as_str()),
            "wrong build"
        );
        let number = reserve(dir, review)?;
        let (release, commit) = self.sign_for_gate(key, number, built)?;
        ensure!(review.commit == commit, "unexpected revision");
        let receipt = json!({"number":number,"review":review,"component":self.component,
            "contract":hex_sha256(self.descriptor),"artifact":hex_sha256(release.artifact.as_bytes()),
            "gate":built.lines().next(),"release":release});
        durable(dir, &format!("signed-{number}"), &receipt)?;
        eprintln!(
            "{}",
            json!({"action":"signed","number":number,"commit":commit,"tree":review.tree,"call":review.call,"artifact":receipt["artifact"]})
        );
        Ok(release)
    }

    fn checked_build(
        commit: &str,
        base: &str,
        review: &Review,
        run: impl FnOnce(&Review) -> Result<String>,
    ) -> Result<String> {
        review.check(commit, base)?;
        run(review)
    }

    pub(crate) fn sign(&self, script: &str) -> Result<()> {
        self.sign_with(
            &Service {
                script,
                identity: uid(),
                dir: Path::new(STATE),
                policy: signing_policy,
                check_state: trusted_state,
                review: transport,
                build,
                key: credential,
            },
            std::io::stdin(),
            std::io::stdout().lock(),
        )
    }

    fn sign_with(&self, service: &Service<'_>, input: impl Read, output: impl Write) -> Result<()> {
        let mut audit = Attempt {
            commit: None,
            stage: "policy",
            reason: "policy_unavailable",
            trusted: false,
        };
        match self.run(service, input, output, &mut audit) {
            Ok(()) => Ok(()),
            Err(_) => anyhow::bail!("{}", audit.refusal(service.dir)),
        }
    }

    fn run(
        &self,
        service: &Service<'_>,
        input: impl Read,
        mut output: impl Write,
        audit: &mut Attempt,
    ) -> Result<()> {
        let policy = (service.policy)()?;
        audit.at("policy", "disabled");
        let config = policy.context("missing policy")?;
        ensure!(config.enabled, "disabled");
        audit.at("policy", "invalid_policy");
        ensure!(
            config.signer_uid != 0
                && config.signer_uid == service.identity
                && oid(&config.approved_base),
            "invalid policy"
        );
        audit.at("request", "invalid_commit");
        let commit = request(input)?;
        audit.commit = Some(commit.clone());
        let dir = service.dir;
        audit.at("state", "unsafe_state");
        (service.check_state)(dir)?;
        audit.trusted = true;
        audit.at("state", "state_unavailable");
        let lock = fs::File::open(dir)?;
        audit.at("state", "lock_unavailable");
        lock.try_lock()?;
        audit.at("state", "state_unavailable");
        if dir.join(&commit).try_exists()? {
            audit.at("state", "already_reserved");
            anyhow::bail!("duplicate");
        }
        audit.at("review", "reader_unavailable");
        let review = (service.review)(&commit)?;
        audit.at("review", "approval_refused");
        let built = Self::checked_build(&commit, &config.approved_base, &review, |review| {
            audit.at("build", "build_unavailable");
            let result = (service.build)(service.script, review)?;
            if !result.status.success() {
                audit.at("build", build_reason(result.status.code()));
                anyhow::bail!("build refused");
            }
            audit.at("build", "invalid_receipt");
            ensure!(result.stdout.len() <= MAX_ARTIFACT + 65536, "oversize");
            let built = String::from_utf8(result.stdout)?;
            let (revision, _) = self.checked_gate(&built)?;
            ensure!(revision == commit, "revision changed");
            Ok(built)
        })?;
        audit.at("policy", "policy_changed");
        ensure!((service.policy)()?.as_ref() == Some(&config), "disabled");
        audit.at("credential", "credential_unavailable");
        let key = (service.key)()?;
        audit.at("sign", "issuance_failed");
        let release = self.issue(dir, &review, &built, &key)?;
        audit.at("output", "delivery_failed");
        serde_json::to_writer(&mut output, &release)?;
        output.flush()?;
        Ok(())
    }
}

struct Service<'a> {
    identity: u32,
    script: &'a str,
    dir: &'a Path,
    policy: fn() -> Result<Option<Settings>>,
    check_state: fn(&Path) -> Result<()>,
    review: fn(&str) -> Result<Review>,
    build: fn(&str, &Review) -> Result<std::process::Output>,
    key: fn() -> Result<SigningKey>,
}

fn trusted_state(dir: &Path) -> Result<()> {
    require_root_path(Path::new("/var/lib"))?;
    let m = fs::symlink_metadata(dir)?;
    ensure!(
        m.is_dir() && m.uid() == uid() && m.mode() & 0o077 == 0,
        "unsafe signer state"
    );
    Ok(())
}

struct Attempt {
    commit: Option<String>,
    stage: &'static str,
    reason: &'static str,
    trusted: bool,
}

impl Attempt {
    fn at(&mut self, stage: &'static str, reason: &'static str) {
        self.stage = stage;
        self.reason = reason;
    }

    fn refusal(&self, dir: &Path) -> Value {
        let mut event = json!({"action":"refused","stage":self.stage,"reason":self.reason,"commit":self.commit});
        if self.commit.is_some()
            && (!self.trusted
                || durable(
                    dir,
                    &format!("refused-{:032x}", rand::random::<u128>()),
                    &event,
                )
                .is_err())
        {
            event["journal"] = json!("unavailable");
        }
        event
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{fixture, sample};
    use super::*;
    use rand::{RngCore, rngs::OsRng};

    fn fake(dir: &Path) -> Service<'_> {
        Service {
            dir,
            script: "",
            identity: 7,
            policy: || {
                Ok(Some(Settings {
                    enabled: true,
                    signer_uid: 7,
                    approved_base: "c".repeat(40),
                }))
            },
            check_state: |_| Ok(()),
            review: |_| Ok(serde_json::from_value(approval())?),
            build: |_, _| panic!("unexpected build"),
            key: || panic!("unexpected credential"),
        }
    }

    #[test]
    fn view_signer_disabled_never_consumes_a_request_or_starts_work() -> Result<()> {
        struct Unread;
        impl Read for Unread {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                panic!("read while disabled")
            }
        }
        let dir = tempfile::tempdir()?;
        let profile = sample(dir.path().into());
        let mut service = fake(dir.path());
        service.review = |_| panic!("unexpected SSH");
        service.check_state = |_| panic!("unexpected state access");
        for missing in [true, false] {
            service.policy = if missing {
                || Ok(None)
            } else {
                || {
                    Ok(Some(Settings {
                        enabled: false,
                        signer_uid: 7,
                        approved_base: "c".repeat(40),
                    }))
                }
            };
            let refusal = profile
                .sign_with(&service, Unread, std::io::sink())
                .unwrap_err();
            assert_eq!(
                serde_json::from_str::<Value>(&refusal.to_string())?,
                json!({"action":"refused","commit":null,"stage":"policy","reason":"disabled"})
            );
        }
        assert_eq!(fs::read_dir(dir.path())?.count(), 0);
        Ok(())
    }

    #[test]
    fn view_signer_refusals_are_durable_and_do_not_reserve() -> Result<()> {
        use std::os::unix::process::ExitStatusExt;
        let dir = tempfile::tempdir()?;
        let profile = sample(dir.path().into());
        let id = "a".repeat(40);
        let invalid = profile
            .sign_with(&fake(dir.path()), &b"private input"[..], std::io::sink())
            .unwrap_err();
        assert_eq!(
            serde_json::from_str::<Value>(&invalid.to_string())?,
            json!({"action":"refused","stage":"request","reason":"invalid_commit","commit":null})
        );
        assert_eq!(fs::read_dir(dir.path())?.count(), 0);
        let cases = [
            ("41", "build", "main_changed"),
            ("42", "build", "review_binding_changed"),
            ("43", "build", "outside_view_rules"),
            ("44", "build", "gate_failed"),
            ("45", "build", "rebuild_failed"),
            ("1", "build", "build_failed"),
            ("0", "build", "invalid_receipt"),
            ("spawn", "build", "build_unavailable"),
            ("ssh", "review", "reader_unavailable"),
            ("refuse", "review", "approval_refused"),
            ("key", "credential", "credential_unavailable"),
            ("policy", "policy", "policy_changed"),
        ];
        for (code, stage, reason) in cases {
            let mut service = fake(dir.path());
            service.script = code;
            match code {
                "spawn" => service.build = |_, _| anyhow::bail!("private"),
                "ssh" => service.review = |_| anyhow::bail!("private"),
                "refuse" => {
                    service.review = |_| {
                        let mut v = approval();
                        v["verdict"] = json!("needs-attention");
                        Ok(serde_json::from_value(v)?)
                    }
                }
                "key" | "policy" => {
                    service.build = |_, _| {
                        Ok(std::process::Output {
                            status: std::process::ExitStatus::from_raw(0),
                            stdout: fixture(&sample(PathBuf::new()), 1).into_bytes(),
                            stderr: vec![],
                        })
                    };
                    if code == "key" {
                        service.key = || anyhow::bail!("private")
                    } else {
                        thread_local! {static READ:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};}
                        READ.with(|v| v.set(false));
                        service.policy = || {
                            Ok(Some(Settings {
                                enabled: !READ.with(|v| v.replace(true)),
                                signer_uid: 7,
                                approved_base: "c".repeat(40),
                            }))
                        };
                    }
                }
                _ => {
                    service.build = |code, _| {
                        Ok(std::process::Output {
                            status: std::process::ExitStatus::from_raw(code.parse::<i32>()? << 8),
                            stdout: b"private candidate".to_vec(),
                            stderr: b"private error".to_vec(),
                        })
                    }
                }
            }
            let error = profile
                .sign_with(&service, id.as_bytes(), std::io::sink())
                .unwrap_err();
            let expected = json!({"action":"refused","commit":id,"stage":stage,"reason":reason});
            assert_eq!(serde_json::from_str::<Value>(&error.to_string())?, expected);
            let mut found = false;
            for entry in fs::read_dir(dir.path())? {
                let entry = entry?;
                assert!(entry.file_name().to_string_lossy().starts_with("refused-"));
                found |= serde_json::from_slice::<Value>(&fs::read(entry.path())?)? == expected;
            }
            assert!(found);
        }
        assert_eq!(fs::read_dir(dir.path())?.count(), cases.len());
        assert_eq!(
            reserve(dir.path(), &serde_json::from_value(approval())?)?,
            1
        );
        Ok(())
    }

    fn approval() -> Value {
        json!({"purpose":"view_release","commit":"a".repeat(40),"tree":"b".repeat(40),
            "base":"c".repeat(40),"requester":"claude-code","provider":"codex",
            "preset":"astra-6-3-medium","account":"default","call":"call",
            "verdict":"approve","open_high_or_critical":0})
    }

    #[test]
    fn view_signer_audits_busy_duplicate_and_lost_output() -> Result<()> {
        use std::os::unix::process::ExitStatusExt;
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let profile = sample(root.into());
        let mut service = fake(root);
        let id = "a".repeat(40);
        let refuse = |service: &Service<'_>, reason: &str| -> Result<()> {
            let err = profile
                .sign_with(service, id.as_bytes(), &mut [][..])
                .unwrap_err();
            let line: Value = serde_json::from_str(&err.to_string())?;
            assert_eq!(line["reason"], reason);
            assert_eq!(line["commit"], id);
            let mut found = false;
            for entry in fs::read_dir(root)? {
                let entry = entry?;
                if entry.file_name().to_string_lossy().starts_with("refused-") {
                    found |= serde_json::from_slice::<Value>(&fs::read(entry.path())?)? == line;
                }
            }
            assert!(found);
            Ok(())
        };
        let lock = fs::File::open(root)?;
        lock.try_lock()?;
        refuse(&service, "lock_unavailable")?;
        drop(lock);
        service.build = |_, _| {
            Ok(std::process::Output {
                status: std::process::ExitStatus::from_raw(0),
                stdout: fixture(&sample(PathBuf::new()), 1).into_bytes(),
                stderr: vec![],
            })
        };
        service.key = || {
            let mut seed = [0; SEED_LEN];
            OsRng.fill_bytes(&mut seed);
            Ok(SigningKey::from_seed(&seed))
        };
        refuse(&service, "delivery_failed")?;
        assert!(root.join("signed-1").exists());
        refuse(&service, "already_reserved")?;
        assert!(!root.join("number-2").exists());
        Ok(())
    }

    #[test]
    fn view_signer_only_builds_for_an_exact_independent_approval() -> Result<()> {
        let commit = "a".repeat(40);
        assert_eq!(request(commit.as_bytes())?, commit);
        for invalid in [
            "main".to_owned(),
            format!("{commit}\n"),
            "A".repeat(40),
            "0".repeat(39),
        ] {
            assert!(request(invalid.as_bytes()).is_err());
        }
        for (key, value) in [
            ("verdict", json!("needs-attention")),
            ("purpose", json!("review")),
            ("provider", json!("claude-other")),
            ("commit", json!("d".repeat(40))),
            ("base", json!("e".repeat(40))),
            ("tree", json!("main")),
            ("preset", json!("")),
            ("account", json!("")),
            ("open_high_or_critical", json!(1)),
        ] {
            let mut response = approval();
            response[key] = value;
            let review: Review = serde_json::from_value(response)?;
            assert!(
                Profile::checked_build(&commit, &"c".repeat(40), &review, |_| panic!(
                    "unreviewed build"
                ))
                .is_err()
            );
        }
        let review: Review = serde_json::from_value(approval())?;
        assert!(
            Profile::checked_build(&commit, &review.base, &review, |_| anyhow::bail!(
                "tests failed"
            ))
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn view_signer_logs_before_return_and_never_reissues() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let profile = sample(root.into());
        let mut seed = [0; SEED_LEN];
        OsRng.fill_bytes(&mut seed);
        let key = SigningKey::from_seed(&seed);
        let review: Review = serde_json::from_value(approval())?;
        let built = Profile::checked_build(&review.commit, &review.base, &review, |_| {
            Ok(fixture(&profile, 1))
        })?;
        let wrong = built.replace(&review.commit, &"d".repeat(40));
        assert!(profile.issue(root, &review, &wrong, &key).is_err());
        let signed = profile.issue(root, &review, &built, &key)?;
        let audit: Value = serde_json::from_slice(&fs::read(root.join("signed-1"))?)?;
        assert_eq!(audit["release"]["signature"], signed.signature);
        assert_eq!(audit["review"], approval());
        assert!(profile.issue(root, &review, &built, &key).is_err());
        let mut next = review;
        next.commit = "d".repeat(40);
        assert_eq!(reserve(root, &next)?, 2);
        next.commit = "e".repeat(40);
        assert_eq!(reserve(root, &next)?, 3);
        Ok(())
    }
}
