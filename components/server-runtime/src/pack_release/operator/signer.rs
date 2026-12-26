//! One request per service process. Only the protected service unit sets the
//! toolchain, origin, transport and credential directory. No caller arguments.
use super::*;
use crate::local_operator::{read_host_toml, uid};
use std::{io::Write, os::unix::fs::MetadataExt, process::Command};

const SETTINGS: &str = "/etc/matrix/view-signer.toml";
use super::handover::Lease;
#[cfg(test)]
use crate::view_review::Journal;
use crate::view_review::Review;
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

// The same-host Controller is trusted for call custody. The signer checks
// both verdicts, then compares the locked second response before issuance.
fn remote_review(dir: &Path, commit: &str) -> Result<Review> {
    Lease::connect(dir, commit)?.finish()
}

#[cfg(test)]
fn local_review(dir: &Path, commit: &str) -> Result<Review> {
    Journal::open(dir)?.for_signing(commit)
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

use super::history::durable;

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
    fn issue(
        &self,
        service: &Service<'_>,
        review: &Review,
        built: &str,
        key: &SigningKey,
    ) -> Result<Release> {
        ensure!(
            built.split('\n').nth(1) == Some(review.commit.as_str()),
            "wrong build"
        );
        let dir = service.dir;
        let lease = (service.lease)(dir, &review.commit)?;
        ensure!(
            lease.review == *review,
            "review history changed during build"
        );
        lease.review.check(&review.commit, &review.base)?;
        let number = reserve(dir, review)?;
        let (release, commit) = self.sign_reviewed(
            key,
            number,
            built,
            review.votes.each_ref().map(|v| v.call.clone()),
            |_, digest| lease.authorize(number, digest),
        )?;
        ensure!(review.commit == commit, "unexpected revision");
        let receipt = json!({"number":number,"review":review,"component":self.component,
            "contract":hex_sha256(self.descriptor),"artifact":hex_sha256(release.artifact.as_bytes()),
            "gate":built.lines().next(),"release":release});
        durable(dir, &format!("signed-{number}"), &receipt)?;

        eprintln!(
            "{}",
            json!({"action":"signed","number":number,"commit":commit,"tree":review.tree,"calls":[review.votes[0].call,review.votes[1].call],"artifact":receipt["artifact"]})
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
                review: remote_review,
                lease: Lease::connect,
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
        };
        let mut history = (service.check_state)(service.dir)
            .and_then(|()| {
                history::Attempt::begin(service.dir, "sign", None, "sign reviewed commit")
            })
            .context("signer audit unavailable")?;
        let result = self.run(service, input, output, &mut audit);
        history.stage = audit.stage;
        match result {
            Ok(()) => history
                .end("signed", &json!({"commit":audit.commit}))
                .map(drop),
            Err(cause) => {
                let mut event = json!({"action":"refused","stage":audit.stage,"reason":audit.reason,"commit":audit.commit});
                if let Err(error) = history.end("refused", &event) {
                    event["journal"] = json!("unavailable");
                    tracing::warn!(%error, causes=cause.chain().count(), "signer outcome could not be recorded");
                }
                tracing::warn!(
                    causes = cause.chain().count(),
                    stage = audit.stage,
                    "signing refused"
                );
                anyhow::bail!("{event}")
            }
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
        let review = (service.review)(dir, &commit)?;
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
        let release = self.issue(service, &review, &built, &key)?;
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
    lease: fn(&Path, &str) -> Result<Lease>,
    review: fn(&Path, &str) -> Result<Review>,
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
}

impl Attempt {
    fn at(&mut self, stage: &'static str, reason: &'static str) {
        self.stage = stage;
        self.reason = reason;
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::tests::{fixture, sample};
    use super::*;
    use rand::{RngCore, rngs::OsRng};

    fn test_lease(dir: &Path, commit: &str) -> Result<Lease> {
        let socket = crate::server::managed_calls::release::test_peer(&dir.join("controller"))?;
        Lease::request(socket, commit)
    }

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
            lease: test_lease,
            review: |_, _| Ok(serde_json::from_value(approval())?),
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
        service.review = |_, _| panic!("unexpected review read");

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
        service.policy = || anyhow::bail!("invalid settings");
        let failed = profile
            .sign_with(&service, Unread, std::io::sink())
            .unwrap_err();
        assert_eq!(
            serde_json::from_str::<Value>(&failed.to_string())?["reason"],
            "policy_unavailable"
        );
        assert_eq!(fs::read_dir(dir.path())?.count(), 6);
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
        assert_eq!(fs::read_dir(dir.path())?.count(), 2);
        let cases = [
            ("41", "build", "main_changed"),
            ("42", "build", "review_binding_changed"),
            ("43", "build", "outside_view_rules"),
            ("44", "build", "gate_failed"),
            ("45", "build", "rebuild_failed"),
            ("1", "build", "build_failed"),
            ("0", "build", "invalid_receipt"),
            ("spawn", "build", "build_unavailable"),
            ("read", "review", "reader_unavailable"),
            ("refuse", "review", "approval_refused"),
            ("key", "credential", "credential_unavailable"),
            ("policy", "policy", "policy_changed"),
        ];
        for (code, stage, reason) in cases {
            let mut service = fake(dir.path());
            service.script = code;
            match code {
                "spawn" => service.build = |_, _| anyhow::bail!("private"),
                "read" => service.review = |_, _| anyhow::bail!("private"),
                "refuse" => {
                    service.review = |_, _| {
                        let mut v = approval();
                        v["votes"][1]["text"] = json!("{}");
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
                if entry.path().extension().is_some_and(|x| x == "outcome") {
                    found |= serde_json::from_slice::<Value>(&fs::read(entry.path())?)?["detail"]
                        == expected;
                }
            }
            assert!(found);
        }
        assert_eq!(fs::read_dir(dir.path())?.count(), 2 * (cases.len() + 1));
        assert_eq!(
            reserve(dir.path(), &serde_json::from_value(approval())?)?,
            1
        );
        Ok(())
    }

    fn seed_reviews(dir: &Path, count: usize) -> Result<()> {
        let mut j = Journal::open(dir)?;
        for provider in ["codex", "claude-code"].into_iter().take(count) {
            j.start(crate::view_review::StartInput {
                commit: &"a".repeat(40),
                tree: &"b".repeat(40),
                base: &"c".repeat(40),
                call: provider,
                provider,
                preset: "signed",
                model: if provider == "codex" {
                    "gpt-6.3-astra"
                } else {
                    "opus"
                },
                revision: &"d".repeat(64),
            })?;
            let reply = json!({"review_complete":true,"summary":"checked","findings":[],"verdict":"approve"});
            j.finish(provider, "account", &reply.to_string(), true)?;
        }
        Ok(())
    }

    pub(in crate::pack_release::operator) fn approval() -> Value {
        let dir = tempfile::tempdir().unwrap();
        seed_reviews(dir.path(), 2).unwrap();
        serde_json::to_value(local_review(dir.path(), &"a".repeat(40)).unwrap()).unwrap()
    }

    #[test]
    fn view_signer_single_approval_cannot_start_build() -> Result<()> {
        let dir = tempfile::tempdir()?;
        seed_reviews(dir.path(), 1)?;
        let mut service = fake(dir.path());
        service.review = local_review;
        let error = sample(dir.path().into())
            .sign_with(&service, "a".repeat(40).as_bytes(), std::io::sink())
            .unwrap_err();
        assert_eq!(
            serde_json::from_str::<Value>(&error.to_string())?["stage"],
            "review"
        );
        Ok(())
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
                if entry.path().extension().is_some_and(|x| x == "outcome") {
                    found |= serde_json::from_slice::<Value>(&fs::read(entry.path())?)?["detail"]
                        == line;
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
        fs::create_dir(root.join("controller"))?;
        seed_reviews(&root.join("controller"), 2)?;
        service.review = |dir, id| test_lease(dir, id)?.finish();
        refuse(&service, "delivery_failed")?;
        assert!(root.join("signed-1").exists());
        assert!(local_review(&root.join("controller"), &id).is_err());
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
        for (pointer, value) in [
            ("/purpose", json!("review")),
            ("/votes/0/text", json!("{}")),
            ("/votes/1/provider", json!("codex-other")),
            ("/votes/0/account", json!("")),
            ("/votes/0/preset", json!("")),
            ("/votes/1/call", json!("codex")),
            ("/votes/1/revision", json!("changed")),
            ("/votes/0/prompt", json!("changed")),
            ("/tree", json!("main")),
            ("/base", json!("d".repeat(40))),
            ("/commit", json!("d".repeat(40))),
        ] {
            let mut response = approval();
            *response.pointer_mut(pointer).unwrap() = value;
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
    fn view_signer_controller_handover_binds_both_calls_to_visible_release() -> Result<()> {
        use std::os::unix::process::ExitStatusExt;
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let controller = root.join("controller");
        fs::create_dir(&controller)?;
        seed_reviews(&controller, 2)?;
        let mut service = fake(root);
        service.review = |dir, id| test_lease(dir, id)?.finish();
        service.build = |_, _| {
            Ok(std::process::Output {
                status: std::process::ExitStatus::from_raw(0),
                stdout: fixture(&sample(PathBuf::new()), 1).into_bytes(),
                stderr: vec![],
            })
        };
        let profile = sample(root.into());
        thread_local! { static TEST_SEED:std::cell::RefCell<[u8;SEED_LEN]>=const{std::cell::RefCell::new([0;SEED_LEN])}; }
        let mut output = vec![];
        let id = "a".repeat(40);
        let mut seed = [0; SEED_LEN];
        OsRng.fill_bytes(&mut seed);
        let key = SigningKey::from_seed(&seed);
        service.key = || TEST_SEED.with(|slot| Ok(SigningKey::from_seed(&slot.borrow())));
        TEST_SEED.with(|slot| *slot.borrow_mut() = seed);
        fs::write(root.join("release.pub"), key.public_key())?;
        profile.sign_with(&service, id.as_bytes(), &mut output)?;
        let release: Release = serde_json::from_slice(&output)?;
        let checked = profile.installed()?.verify(&release)?;
        profile.authorized(&checked.claims)?;
        assert_eq!(checked.claims.commit, id);
        assert_eq!(checked.claims.calls, ["codex", "claude-code"]);
        assert!(!root.join("reviews.json").exists());
        assert!(local_review(&controller, &id).is_err());
        assert!(root.join("signed-1").exists());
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
        assert!(profile.issue(&fake(root), &review, &wrong, &key).is_err());
        fs::create_dir(root.join("controller"))?;
        seed_reviews(&root.join("controller"), 2)?;
        let signed = profile.issue(&fake(root), &review, &built, &key)?;
        let audit: Value = serde_json::from_slice(&fs::read(root.join("signed-1"))?)?;
        assert_eq!(audit["release"]["signature"], signed.signature);
        assert_eq!(audit["review"], approval());
        assert!(profile.issue(&fake(root), &review, &built, &key).is_err());
        let mut next = review;
        next.commit = "d".repeat(40);
        assert_eq!(reserve(root, &next)?, 2);
        next.commit = "e".repeat(40);
        assert_eq!(reserve(root, &next)?, 3);
        Ok(())
    }
    #[test]
    fn signer_review_4_expired_handover_has_no_publishable_receipt() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let profile = sample(root.into());
        let mut seed = [0; SEED_LEN];
        OsRng.fill_bytes(&mut seed);
        let key = SigningKey::from_seed(&seed);
        fs::write(root.join("release.pub"), key.public_key())?;
        let review: Review = serde_json::from_value(approval())?;
        let mut service = fake(root);
        service.lease = |_, id| {
            use std::os::unix::net::UnixStream;
            let (client, mut controller) = UnixStream::pair()?;
            let data = serde_json::to_vec(&approval())?;
            controller.write_all(&(u32::try_from(data.len())?).to_be_bytes())?;
            controller.write_all(&data)?;
            let lease = Lease::request(client, id)?;
            drop(controller);
            Ok(lease)
        };
        assert!(
            profile
                .issue(&service, &review, &fixture(&profile, 1), &key)
                .is_err()
        );
        if root.join("signed-1").exists() {
            let receipt: Value = serde_json::from_slice(&fs::read(root.join("signed-1"))?)?;
            let release: Release = serde_json::from_value(receipt["release"].clone())?;
            assert!(
                profile.installed()?.verify(&release).is_err(),
                "valid signed receipt survived disconnect"
            );
        }
        Ok(())
    }
}
