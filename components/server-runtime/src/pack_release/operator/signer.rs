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

fn signing_policy() -> Result<Settings> {
    let cfg: Settings = read_host_toml(Path::new(SETTINGS))?.context("signing disabled")?;
    ensure!(
        cfg.enabled && cfg.signer_uid != 0 && cfg.signer_uid == uid() && oid(&cfg.approved_base),
        "signing disabled"
    );
    Ok(cfg)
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

fn build(script: &str, review: &Review) -> Result<String> {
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
    let output = command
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
        .output()?;
    ensure!(
        output.status.success() && output.stdout.len() <= MAX_ARTIFACT + 65536,
        "view build refused"
    );
    let built = String::from_utf8(output.stdout)?;

    Ok(built)
}

fn credential() -> Result<SigningKey> {
    let directory = PathBuf::from(
        std::env::var_os("CREDENTIALS_DIRECTORY").context("missing service credential")?,
    );
    let mut file = fs::File::open(directory.join("view-seed"))?;
    ensure!(
        file.metadata()?.len() == SEED_LEN as u64,
        "invalid service credential"
    );
    let mut seed = [0; SEED_LEN];
    file.read_exact(&mut seed)?;
    let key = SigningKey::from_seed(&seed);
    seed.fill(0);
    Ok(key)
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
// signing. A crash may skip a number, never reuse it or reissue an old tree.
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
        let config = signing_policy()?;
        let commit = request(std::io::stdin())?;
        require_root_path(Path::new("/var/lib"))?;
        let dir = Path::new(STATE);
        let m = fs::symlink_metadata(dir)?;
        ensure!(
            m.is_dir() && m.uid() == uid() && m.mode() & 0o077 == 0,
            "unsafe signer state"
        );
        let lock = fs::File::open(dir)?;
        lock.try_lock()?;
        ensure!(!dir.join(&commit).try_exists()?, "commit already reserved");
        let review = transport(&commit)?;
        let built = Self::checked_build(&commit, &config.approved_base, &review, |r| {
            build(script, r)
        })?;
        ensure!(signing_policy()? == config, "signing policy changed");
        let release = self.issue(dir, &review, &built, &credential()?)?;
        serde_json::to_writer(std::io::stdout().lock(), &release)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{fixture, sample};
    use super::*;
    use rand::{RngCore, rngs::OsRng};

    fn approval() -> Value {
        json!({"purpose":"view_release","commit":"a".repeat(40),"tree":"b".repeat(40),
            "base":"c".repeat(40),"requester":"claude-code","provider":"codex",
            "preset":"astra-6-3-medium","account":"default","call":"call",
            "verdict":"approve","open_high_or_critical":0})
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
