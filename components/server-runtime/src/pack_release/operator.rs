//! The signer runs on a dedicated builder. The host only reads a public pin.
//! The two commands share the claim format and the exact admission checks.
pub(crate) mod history;
mod isolation;
mod mainline;
mod signer;

use super::*;
use crate::local_operator::require_root_path;
use crate::pack_views::{Fact, View};
use crate::product_auth::{ProductPrincipal, local_product_principal};
use cardea_core::kernel_v4::hybrid::{KeyAlg, SEED_LEN, SigningKey, sign_jws};
use serde_json::{Value, json};
use std::{fs, io::Read, path::PathBuf, process::Stdio};

#[derive(Clone)]
pub(crate) struct Profile {
    pub component: &'static str,
    pub descriptor: &'static [u8],
    pub sample: &'static str,
    pub root: PathBuf,
    pub public_key: PathBuf,
    pub workerd: PathBuf,
    pub floor: u64,
    pub remote: Option<String>,
}

impl Profile {
    fn policy(&self, key: PublicKey) -> Policy {
        Policy {
            key: Arc::new(key),
            component: self.component.into(),
            host: "local".into(),
            contract: hex_sha256(self.descriptor),
            floor: self.floor,
            memory_mb: 64,
            allow_read: true,
        }
    }

    fn installed(&self) -> Result<Policy> {
        ensure!(self.root.is_absolute(), "missing operator directory");
        let bytes = fs::read(&self.public_key)?;
        let key = PublicKey::from_bytes(KeyAlg::Ed25519MlDsa65, &bytes)
            .map_err(|error| anyhow::anyhow!("invalid view public key: {error:?}"))?;
        Ok(self.policy(key))
    }

    fn checked_gate<'a>(&self, built: &'a str) -> Result<(&'a str, &'a str)> {
        let (gate, rest) = built
            .split_once('\n')
            .ok_or_else(|| anyhow::anyhow!("missing gate receipt"))?;
        let (commit, artifact) = rest
            .split_once('\n')
            .ok_or_else(|| anyhow::anyhow!("missing build"))?;
        ensure!(
            commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid main revision"
        );
        let gate: Value = serde_json::from_str(gate)?;
        ensure!(
            artifact.len() <= MAX_ARTIFACT
                && gate["component"] == self.component
                && gate["contract"] == hex_sha256(self.descriptor)
                && gate["artifact"] == hex_sha256(artifact.as_bytes())
                && gate["unsigned"] == true
                && gate["turns"].as_u64().is_some_and(|n| n >= 2)
                && gate["brokenParked"] == json!([]),
            "rebuild does not match view gate"
        );
        Ok((commit, artifact))
    }

    fn sign_for_gate(
        &self,
        signer: &SigningKey,
        number: u64,
        review_calls: [&str; 2],
        built: &str,
    ) -> Result<(Release, String)> {
        let (commit, artifact) = self.checked_gate(built)?;
        let claims = Claims {
            commit: commit.into(),
            review_calls: review_calls.map(str::to_owned),
            component: self.component.into(),
            contract: hex_sha256(self.descriptor),
            number,
            artifact: hex_sha256(artifact.as_bytes()),
        };

        let policy = self.policy(
            PublicKey::from_bytes(signer.alg(), signer.public_key())
                .map_err(|error| anyhow::anyhow!("invalid signer: {error:?}"))?,
        );
        ensure!((1..=MAX_NUMBER).contains(&number), "invalid release number");
        let release = Release {
            artifact: artifact.into(),
            signature: sign_jws(signer, TYPE, &serde_json::to_vec(&claims)?, &rand::random()),
        };
        policy.admit(&policy.verify(&release)?)?;
        Ok((release, commit.into()))
    }

    pub(crate) fn operate(&self, action: &str, args: &[String]) -> Result<Value> {
        history::run(&self.root, action, |attempt| {
            attempt.reason.set("invalid_arguments");
            let expected = match args {
                [] if action == "status" => None,
                [value] if action != "status" => Some(value.parse()?),
                _ => anyhow::bail!("pass the expected selection generation for a write only"),
            };
            attempt.reason.set("unsafe_paths");
            #[cfg(not(test))]
            for path in [isolation::SANDBOX, isolation::LIBRARIES] {
                require_root_path(Path::new(path))?;
            }
            self.check_paths(action != "init")?;
            self.apply(action, expected, std::io::stdin(), attempt)
        })
    }

    #[cfg(test)]
    fn command(&self, action: &str, expected: Option<u64>, stream: impl Read) -> Result<Value> {
        history::run(&self.root, action, |attempt| {
            self.apply(action, expected, stream, attempt)
        })
    }

    fn apply(
        &self,
        action: &str,
        expected: Option<u64>,
        stream: impl Read,
        attempt: &mut history::Attempt,
    ) -> Result<Value> {
        attempt.reason.set("invalid_policy");
        let policy = self.installed()?;
        let path = self.root.join("home");
        let prepare = Worker {
            reason: attempt.reason.clone(),
            profile: self,
            inspect: action == "status",
            runtime: tokio::runtime::Runtime::new()?,
        };
        let read = || -> Result<Release> {
            let mut input = Vec::new();
            stream
                .take(2 * MAX_ARTIFACT as u64 + 1)
                .read_to_end(&mut input)?;
            ensure!(input.len() <= 2 * MAX_ARTIFACT, "release too large");
            Ok(serde_json::from_slice(&input)?)
        };
        attempt.reason.set("invalid_selection");
        let home = if action == "init" {
            ensure!(expected == Some(0), "initial generation must be zero");
            let release = read()?;
            attempt.intent(&policy, &release, 1)?;
            Home::create(&path, policy, prepare, release)?
        } else {
            let mut home = Home::open(&path, policy, prepare)?;
            if action != "status" {
                attempt.reason.set("invalid_request");
                let change = match action {
                    "switch" => Change::Forward(read()?),
                    "rollback" => Change::Previous,
                    "baseline" => Change::Baseline,
                    _ => anyhow::bail!("unknown view command"),
                };
                let target = match &change {
                    Change::Forward(release) => release,
                    Change::Previous => {
                        home.record.previous.as_ref().context("no prior release")?
                    }
                    Change::Baseline => &home.baseline,
                };
                attempt.intent(&home.policy, target, home.record.generation + 1)?;
                attempt.reason.set("selection_changed");
                ensure!(
                    Some(home.record.generation) == expected,
                    "selection changed, inspect status"
                );
                attempt.reason.set("admission_refused");
                home.switch(change, |_| {})?;
            }
            home
        };
        attempt.reason.set("publication_uncertain");
        let release = home.record.selected(&home.baseline)?;
        let mut receipt = json!({
            "action":action,"component":self.component,"highest":home.record.highest,
            "generation":home.record.generation,"contract":home.policy.contract,
            "artifact":hex_sha256(release.artifact.as_bytes())
        });
        match home.active.read() {
            Ok(active) => {
                ensure!(
                    active.generation == home.record.generation,
                    "inconsistent generation"
                );
                receipt["number"] = json!(active.number);
                receipt["preflight"] = if active.view.is_some() {
                    json!("passed")
                } else {
                    ensure!(action == "status", "unprepared selection");
                    json!("unavailable")
                };
            }
            Err(error) if action == "status" => {
                tracing::warn!(%error,"only a newer admitted release can restore this view");
                receipt["preflight"] = json!("unavailable");
            }
            Err(error) => return Err(error),
        }
        Ok(receipt)
    }

    fn check_paths(&self, installed: bool) -> Result<()> {
        for path in [&self.root, &self.public_key, &self.workerd] {
            require_root_path(path)?;
        }
        ensure!(
            self.root.is_dir() && self.public_key.is_file() && self.workerd.is_file(),
            "invalid view paths"
        );
        if installed {
            for path in ["home/baseline", "home/selection"] {
                require_root_path(&self.root.join(path))?;
            }
        }
        Ok(())
    }

    // Readers take one immutable selection, independent of an in-flight
    // preflight. The next request observes the new generation after rename.
    pub(crate) async fn answer(self, principal: ProductPrincipal, fact: Value) -> Result<Value> {
        let (profile, binary) = tokio::task::spawn_blocking(move || -> Result<_> {
            ensure!(
                crate::local_operator::uid() != 0,
                "unprivileged Controller required"
            );
            self.check_paths(true)?;
            let binary = self.workerd.clone();
            Ok((self, binary))
        })
        .await??;
        profile.read_answer(binary, principal, fact).await
    }

    async fn read_answer(
        self,
        binary: PathBuf,
        principal: ProductPrincipal,
        fact: Value,
    ) -> Result<Value> {
        let (descriptor, pack, number, commit, generation, switched_at_ms) =
            tokio::task::spawn_blocking(move || -> Result<_> {
                let policy = self.installed()?;
                let (record, baseline) = journal::Journal::snapshot(&self.root.join("home"))?;
                let current = record
                    .restore(&policy, &baseline)?
                    .context("view no longer admitted")?;
                Ok((
                    self.descriptor,
                    current.pack,
                    current.number,
                    current.commit,
                    record.generation,
                    record.switched_at_ms,
                ))
            })
            .await??;
        let view = View::prepare(&binary, pack.module_source, descriptor, pack.memory_mb).await?;
        let fact = Fact::new(principal.user_id.clone(), fact);
        let mut answer =
            View::answer(Some(&view), &principal, async move |_| Ok(vec![fact])).await?;
        let age_ms = chrono::Utc::now()
            .timestamp_millis()
            .saturating_sub(switched_at_ms)
            .max(0);
        answer["rules"] = json!({
            "number":number,"commit":commit,"generation":generation,
            "switched_at_ms":switched_at_ms,"age_ms":age_ms
        });
        Ok(answer)
    }
}

struct Worker<'a> {
    reason: std::rc::Rc<std::cell::Cell<&'static str>>,
    inspect: bool,
    profile: &'a Profile,
    runtime: tokio::runtime::Runtime,
}
impl Prepare for Worker<'_> {
    fn confirm_main(&self, commit: &str) -> Result<()> {
        self.reason.set("main_not_confirmed");
        let remote = self
            .profile
            .remote
            .as_deref()
            .context("missing main remote")?;
        #[cfg(test)]
        if remote == "test-main" {
            return Ok(());
        }
        mainline::check(remote, commit)
    }
    fn publishing(&self) {
        self.reason.set("publication_uncertain");
    }
    type View = Option<()>;

    // A writer only publishes the candidate. Do not require a broken old
    // worker to start before a rollback. Status still probes the selection.
    fn restore(&self, pack: &ActorPackArtifact) -> Result<Self::View> {
        if !self.inspect {
            return Ok(None);
        }
        match self.prepare(pack) {
            Ok(view) => Ok(view),
            Err(error) => {
                tracing::warn!(causes = error.chain().count(), "selected view unavailable");
                Ok(None)
            }
        }
    }

    fn prepare(&self, pack: &ActorPackArtifact) -> Result<Self::View> {
        self.reason.set("preflight_failed");
        let input = serde_json::to_vec(&(&pack.module_source, pack.memory_mb))?;
        self.runtime.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(30), self.run_check(input)).await?
        })?;
        Ok(Some(()))
    }
}

impl Worker<'_> {
    async fn run_check(&self, input: Vec<u8>) -> Result<()> {
        use tokio::io::AsyncWriteExt;
        let mut cmd = isolation::launch(
            &self.profile.workerd,
            &std::env::current_exe()?,
            crate::local_operator::uid() == 0,
        );
        #[cfg(not(test))]
        cmd.args(["view-release", "check-worker"]);
        #[cfg(test)]
        cmd.args([
            "--exact",
            "pack_release::operator::tests::view_release_host_isolated_preflight",
            "--nocapture",
        ]);
        let mut child = tokio::process::Command::from(cmd)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        child
            .stdin
            .take()
            .context("no preflight pipe")?
            .write_all(&input)
            .await?;
        let result = child.wait_with_output().await?;
        ensure!(
            result.status.success() && result.stdout.windows(PROOF.len()).any(|s| s == PROOF),
            "isolated view preflight failed"
        );
        Ok(())
    }
}

const PROOF: &[u8] = b"view sample passed";

impl Profile {
    // Only the isolated process compiles and starts the candidate. The parent
    // retains the journal lock and sends just the verified module and limit.
    pub(crate) fn check_worker(&self) -> Result<()> {
        ensure!(
            crate::local_operator::uid() != 0 && std::env::current_exe()? == Path::new("/checker"),
            "isolated checker required"
        );
        let (module, memory): (String, u32) =
            serde_json::from_reader(std::io::stdin().take(2 * MAX_ARTIFACT as u64))?;
        let sample: Value = serde_json::from_str(self.sample)?;
        let turn = &sample["turns"][0];
        let principal = local_product_principal();
        let fact = Fact::new(principal.user_id.clone(), turn["input"]["facts"][0].clone());
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                let view =
                    View::prepare(Path::new("/workerd"), module, self.descriptor, memory).await?;
                let answer =
                    View::answer(Some(&view), &principal, async move |_| Ok(vec![fact])).await?;
                ensure!(
                    answer == turn["expect"]["events"][0],
                    "view sample mismatch"
                );
                Ok::<_, anyhow::Error>(())
            })?;
        println!("view sample passed");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{RngCore, rngs::OsRng};

    pub(super) fn sample(root: PathBuf) -> Profile {
        Profile {
            component: "upgrade-overview",
            descriptor: include_bytes!(
                "../../../../actors/upgrade-overview/b2605104855db445654270e06524234acae2e9a109361e3fbc8c20a009dfe44d.json"
            ),
            sample: include_str!("../../../../actors/upgrade-overview/tests/replay.json"),
            public_key: root.join("release.pub"),
            workerd: root.join("workerd"),
            root,
            floor: 1,
            remote: Some("test-main".into()),
        }
    }

    pub(super) fn fixture(profile: &Profile, number: u64) -> String {
        let sample: Value = serde_json::from_str(profile.sample).unwrap();
        let answer = &sample["turns"][0]["expect"]["events"][0];
        let source = format!(
            "export default {{async fetch(req){{if (new URL(req.url).pathname==='/healthz')return new Response('ok');const input=await req.json();const v={answer};if(input.facts[0].generated_at_ms===99)v.generated_at_ms={number};return Response.json(v)}}}}"
        );
        let artifact=json!({"schema":"dravengarden.matrix.actor-pack/v1","component_id":profile.component,"host_id":"local",
      "generation_id":hex_sha256(source.as_bytes()),"module_source":source,"origin":"FirstParty","capabilities":["read"],
      "reader_version":1,"writer_version":1,"memory_mb":64,"skills_manifest":"[]","mcp_bindings":"{}"}).to_string();
        let gate = json!({"component":profile.component,"contract":hex_sha256(profile.descriptor),"artifact":hex_sha256(artifact.as_bytes()),"turns":2,"brokenParked":[],"unsigned":true});
        format!("{gate}\n{}\n{artifact}", "a".repeat(40))
    }

    #[test]
    fn view_release_host_isolated_preflight() -> Result<()> {
        if std::env::current_exe()? == Path::new("/checker") {
            return sample(PathBuf::new()).check_worker();
        }
        let mut profile = sample(PathBuf::new());
        profile.workerd = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|d| d.join("workerd"))
            .find(|p| p.is_file())
            .unwrap();
        let worker = Worker {
            reason: std::rc::Rc::new(std::cell::Cell::new("test")),
            profile: &profile,
            inspect: true,
            runtime: tokio::runtime::Runtime::new()?,
        };
        let input = fixture(&profile, 1);
        let mut pack: ActorPackArtifact = serde_json::from_str(input.lines().nth(2).unwrap())?;
        assert!(worker.prepare(&pack)?.is_some());
        pack.module_source = "export default {}".to_owned();
        assert!(worker.prepare(&pack).is_err());
        Ok(())
    }

    #[test]
    fn view_release_records_are_readable_after_each_rename() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir()?;
        let home = dir.path().join("home");
        let baseline = Release {
            artifact: "sample".into(),
            signature: "test".into(),
        };
        let mut record = Record {
            switched_at_ms: 1,
            generation: 1,
            highest: 1,
            latest: baseline.clone(),
            previous: None,
            selected: Selection::Latest,
        };
        let mut journal = journal::Journal::create(&home, &baseline, &record)?;
        for generation in 1..=2 {
            record.generation = generation;
            journal.commit(&record, |_| {})?;
            for path in [&home, &home.join("baseline"), &home.join("selection")] {
                let expected = if path == &home { 0o755 } else { 0o644 };
                assert_eq!(fs::metadata(path)?.permissions().mode() & 0o777, expected);
            }
        }
        Ok(())
    }

    #[test]
    fn view_release_does_not_trust_refused_provenance() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let profile = sample(dir.path().into());
        let signer = SigningKey::from_seed(&[7; SEED_LEN]);
        fs::write(&profile.public_key, signer.public_key())?;
        let invalid = br#"{"artifact":"private-input","signature":"fake"}"#;
        assert!(profile.command("init", Some(0), &invalid[..]).is_err());
        assert!(!dir.path().join("home").exists());
        let path = fs::read_dir(dir.path().join("history"))?
            .next()
            .unwrap()?
            .path();
        let text = fs::read_to_string(path)?;
        assert!(!text.contains("private-input"));
        let row: Value = serde_json::from_str(&text)?;
        assert_eq!(row["reason"], "invalid_release");
        assert_eq!(row["phase"], "refused");
        assert!(row["commit"].is_null() && row["artifact"].is_null());
        Ok(())
    }

    #[test]
    fn view_release_commands_verify_the_gate_switch_and_restore() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let profile = sample(dir.path().into());
        let mut seed = [0; SEED_LEN];
        OsRng.fill_bytes(&mut seed);
        let signer = SigningKey::from_seed(&seed);
        fs::write(dir.path().join("release.pub"), signer.public_key())?;
        let binary = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|d| d.join("workerd"))
            .find(|p| p.is_file())
            .unwrap();
        std::os::unix::fs::symlink(binary, dir.path().join("workerd"))?;
        let first = fixture(&profile, 1);
        assert!(
            profile
                .sign_for_gate(&signer, 1, ["call1", "call2"], &(first.clone() + " "))
                .is_err()
        );
        let start = std::time::Instant::now();
        let (release, _) = profile.sign_for_gate(&signer, 1, ["call1", "call2"], &first)?;
        println!("VIEW signing and verification {:?}", start.elapsed());
        let signed = serde_json::to_vec(&release)?;
        assert!(
            profile
                .sign_for_gate(&signer, 1, ["same", "same"], &first)
                .is_err()
        );
        let verified = profile.installed()?.verify(&release)?;
        assert_eq!(verified.commit, "a".repeat(40));
        assert_eq!(verified.review_calls, ["call1", "call2"]);
        let initial = profile.command("init", Some(0), &signed[..])?;
        assert_eq!(initial["generation"], 1);
        let second = serde_json::to_vec(
            &profile
                .sign_for_gate(&signer, 2, ["call1", "call2"], &fixture(&profile, 2))?
                .0,
        )?;
        assert!(profile.command("switch", Some(0), &second[..]).is_err());
        let mut offline = profile.clone();
        offline.remote = None;
        assert!(offline.command("switch", Some(1), &second[..]).is_err());
        let next = profile.command("switch", Some(1), &second[..])?;
        assert_eq!(next["number"], 2);
        assert_eq!(next["generation"], 2);
        let runtime = tokio::runtime::Runtime::new()?;
        let mut fact =
            serde_json::from_str::<Value>(profile.sample)?["turns"][0]["input"]["facts"][0].clone();
        fact["generated_at_ms"] = json!(99);
        assert!(
            runtime
                .block_on(
                    profile
                        .clone()
                        .answer(local_product_principal(), fact.clone())
                )
                .is_err(),
            "Controller accepted its own writable release tree"
        );
        for path in ["", "home", "home/baseline", "home/selection", "release.pub"] {
            assert!(crate::local_operator::require_read_only(&dir.path().join(path)).is_err());
        }
        let read = || {
            runtime.block_on(profile.clone().read_answer(
                dir.path().join("workerd"),
                local_product_principal(),
                fact.clone(),
            ))
        };
        let current = read()?;
        assert_eq!(current["generated_at_ms"], 2);
        assert_eq!(current["rules"]["commit"], "a".repeat(40));
        assert_eq!(current["rules"]["generation"], 2);
        assert_eq!(current["rules"]["number"], 2);
        assert!(current["rules"]["age_ms"].as_u64().is_some());
        let path = dir.path().join("workerd");
        fs::rename(&path, dir.path().join("offline"))?;
        let unavailable = profile.command("status", None, std::io::empty())?;
        assert_eq!(unavailable["preflight"], "unavailable");
        assert_eq!(unavailable["generation"], 2);
        fs::rename(dir.path().join("offline"), &path)?;
        let back = offline.command("rollback", Some(2), std::io::empty())?;
        assert_eq!(back["artifact"], initial["artifact"]);
        assert_eq!(read()?["generated_at_ms"], 1);
        assert!(profile.command("switch", Some(3), &second[..]).is_err());
        assert_eq!(
            profile.command("status", None, std::io::empty())?["generation"],
            3
        );
        let mut rotated = profile.clone();
        rotated.floor = 3;
        let stale = rotated.command("status", None, std::io::empty())?;
        assert_eq!(stale["preflight"], "unavailable");
        assert_eq!(stale["highest"], 2);
        assert_eq!(stale["generation"], 3);
        let third = serde_json::to_vec(
            &rotated
                .sign_for_gate(&signer, 3, ["call1", "call2"], &fixture(&rotated, 3))?
                .0,
        )?;
        let recovered = rotated.command("switch", Some(3), &third[..])?;
        assert_eq!(recovered["number"], 3);
        assert_eq!(recovered["highest"], 3);
        assert_eq!(recovered["preflight"], "passed");
        let back = offline.command("baseline", Some(4), std::io::empty())?;
        assert_eq!(back["number"], 1);
        let rows = fs::read_dir(dir.path().join("history"))?
            .map(|file| -> Result<Value> { Ok(serde_json::from_slice(&fs::read(file?.path())?)?) })
            .collect::<Result<Vec<_>>>()?;
        assert_eq!(
            rows.iter()
                .filter(|r| r["phase"] == "applied" && r["action"] == "switch")
                .count(),
            2
        );
        for action in ["init", "rollback", "baseline"] {
            assert!(
                rows.iter()
                    .any(|r| r["action"] == action && r["phase"] == "applied")
            );
        }
        for reason in [
            "main_not_confirmed",
            "selection_changed",
            "admission_refused",
        ] {
            assert!(
                rows.iter()
                    .any(|r| r["reason"] == reason && r["phase"] == "refused"),
                "{reason}"
            );
        }
        for row in &rows {
            assert_eq!(row["commit"], "a".repeat(40));
            assert_eq!(row["review_calls"], json!(["call1", "call2"]));
            assert!(row["time_ms"].as_u64().is_some());
            assert_eq!(row["artifact"].as_str().unwrap().len(), 64);
            assert_eq!(
                rows.iter()
                    .filter(|other| other["attempt"] == row["attempt"]
                        && other["phase"] != row["phase"])
                    .count(),
                1
            );
        }
        Ok(())
    }
}
