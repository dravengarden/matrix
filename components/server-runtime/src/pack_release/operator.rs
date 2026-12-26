//! The signer runs on a dedicated builder. The host only reads a public pin.
//! The two commands share the claim format and the exact admission checks.
#[cfg(test)]
mod audit_tests;
mod handover;
mod isolation;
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

    #[cfg(test)]
    fn sign_for_gate(
        &self,
        signer: &SigningKey,
        number: u64,
        built: &str,
    ) -> Result<(Release, String)> {
        self.sign_reviewed(
            signer,
            number,
            built,
            ["first".into(), "second".into()],
            |claims, hash| {
                let dir = self.root.join("controller");
                fs::create_dir_all(&dir)?;
                crate::view_review::Journal::open(&dir)?.fixture_issuance(
                    &claims.commit,
                    claims.number,
                    claims.calls.clone(),
                    hash,
                )
            },
        )
    }

    fn sign_reviewed(
        &self,
        signer: &SigningKey,
        number: u64,
        built: &str,
        calls: [String; 2],
        authorize: impl FnOnce(&Claims, [u8; 32]) -> Result<()>,
    ) -> Result<(Release, String)> {
        let (commit, artifact) = self.checked_gate(built)?;
        let claims = Claims {
            issuance: rand::random(),
            commit: commit.into(),
            calls,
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
        authorize(&claims, claims.authorization(signer.public_key().as_ref())?)?;
        let release = Release {
            artifact: artifact.into(),
            signature: sign_jws(signer, TYPE, &serde_json::to_vec(&claims)?, &rand::random()),
        };
        policy.admit(&policy.verify(&release)?)?;
        Ok((release, commit.into()))
    }

    fn authorized(&self, claims: &Claims) -> Result<()> {
        #[cfg(not(test))]
        let dir = {
            crate::local_operator::review::host_policy()?;
            PathBuf::from(crate::local_operator::review::ROOT)
        };
        #[cfg(test)]
        let dir = self.root.join("controller");
        crate::view_review::Journal::require_issuance(
            &dir,
            &claims.commit,
            claims.number,
            &claims.calls,
            claims.authorization(&fs::read(&self.public_key)?)?,
        )
    }

    pub(crate) fn operate(
        &self,
        action: &str,
        expected: Option<u64>,
        reason: &str,
        tip: fn() -> Result<String>,
    ) -> Result<Value> {
        ensure!(crate::local_operator::uid() == 0, "root operator required");
        require_root_path(&self.root)?;
        self.logged(action, expected, reason, std::io::stdin(), tip, |_| {})
    }

    #[cfg(not(test))]
    fn dependencies(&self, action: &str) -> Result<()> {
        for path in [
            isolation::SANDBOX,
            isolation::LIBRARIES,
            isolation::PUBLIC_ROOTS,
        ] {
            require_root_path(Path::new(path))?;
        }
        ensure!(
            Path::new(isolation::PUBLIC_ROOTS).is_file(),
            "missing public trust bundle"
        );
        self.check_paths(action != "init")
    }

    #[cfg(test)]
    fn command(&self, action: &str, expected: Option<u64>, stream: impl Read) -> Result<Value> {
        self.logged(
            action,
            expected,
            "test",
            stream,
            || Ok("a".repeat(40)),
            |_| {},
        )
    }

    fn logged(
        &self,
        action: &str,
        expected: Option<u64>,
        reason: &str,
        stream: impl Read,
        tip: impl FnOnce() -> Result<String>,
        step: impl Fn(journal::Step),
    ) -> Result<Value> {
        let mut audit = history::Attempt::begin(&self.root, action, expected, reason)?;
        let result = (|| {
            ensure!(
                !reason.trim().is_empty() && reason.len() <= 1024,
                "release reason required"
            );
            #[cfg(not(test))]
            self.dependencies(action)?;
            self.execute(action, expected, stream, tip, step, &mut audit)
        })();
        match result {
            Ok(mut receipt) => {
                receipt["audit"] = audit.end("completed", &receipt)?;
                Ok(receipt)
            }
            Err(cause) => {
                let outcome = if audit.stage == "publication" {
                    "uncertain"
                } else {
                    "refused"
                };
                audit.end(outcome, &json!({"reason":cause.to_string()}))?;
                Err(cause)
            }
        }
    }

    fn execute(
        &self,
        action: &str,
        expected: Option<u64>,
        stream: impl Read,
        tip: impl FnOnce() -> Result<String>,
        step: impl Fn(journal::Step),
        audit: &mut history::Attempt,
    ) -> Result<Value> {
        let policy = self.installed()?;
        let path = self.root.join("home");
        let prepare = Worker {
            profile: self,
            inspect: action == "status",
            runtime: tokio::runtime::Runtime::new()?,
        };
        let read = |policy: &Policy| -> Result<Release> {
            let mut input = Vec::new();
            stream
                .take(2 * MAX_ARTIFACT as u64 + 1)
                .read_to_end(&mut input)?;
            ensure!(input.len() <= 2 * MAX_ARTIFACT, "release too large");
            let release: Release = serde_json::from_slice(&input)?;
            self.authorized(&policy.verify(&release)?.claims)?;
            Ok(release)
        };
        let publish = |audit: &mut history::Attempt, claims: &Claims| -> Result<()> {
            if matches!(action, "init" | "switch") {
                audit.stage = "main";
                ensure!(
                    tip()? == claims.commit,
                    "signed commit differs from fresh main"
                );
            }
            audit.stage = "publication";
            Ok(())
        };
        let home = if action == "init" {
            ensure!(expected == Some(0), "initial generation must be zero");
            let input = read(&policy)?;
            audit.stage = "verification";
            audit.candidate(&input, &policy.verify(&input)?.claims, 1)?;
            audit.stage = "preflight";
            Home::create_checked(&path, policy, prepare, input, |claims| {
                publish(audit, claims)
            })?
        } else {
            let mut home = Home::open(&path, policy, prepare)?;
            audit.previous(&home.record, &home.baseline, &home.policy)?;
            if action != "status" {
                audit.stage = "generation";
                ensure!(
                    Some(home.record.generation) == expected,
                    "selection changed, inspect status"
                );
                audit.stage = "verification";
                let change = match action {
                    "switch" => Change::Forward(read(&home.policy)?),
                    "rollback" => Change::Previous,
                    "baseline" => Change::Baseline,
                    _ => anyhow::bail!("unknown view command"),
                };
                let input = match &change {
                    Change::Forward(r) => r,
                    Change::Previous => {
                        home.record.previous.as_ref().context("no previous view")?
                    }
                    Change::Baseline => &home.baseline,
                };
                audit.candidate(
                    input,
                    &home.policy.verify(input)?.claims,
                    home.record.generation + 1,
                )?;
                audit.stage = "preflight";
                home.switch_checked(change, step, |claims| publish(audit, claims))?;
            }
            home
        };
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
                let claims = home.policy.verify(release)?.claims;
                receipt["commit"] = json!(claims.commit);
                receipt["calls"] = json!(claims.calls);
                receipt["selection"] = json!(home.record.selected);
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
        let (descriptor, current) = tokio::task::spawn_blocking(move || -> Result<_> {
            let policy = self.installed()?;
            let (record, baseline) = journal::Journal::snapshot(&self.root.join("home"))?;
            let current = record
                .restore(&policy, &baseline)?
                .ok_or_else(|| anyhow::anyhow!("view no longer admitted"))?;
            Ok((self.descriptor, current))
        })
        .await??;
        let pack = current.pack;
        let view = View::prepare(&binary, pack.module_source, descriptor, pack.memory_mb).await?;
        let fact = Fact::new(principal.user_id.clone(), fact);
        let mut answer =
            View::answer(Some(&view), &principal, async move |_| Ok(vec![fact])).await?;
        answer["rules"] =
            json!({"source":"release","number":current.number,"commit":current.claims.commit});
        Ok(answer)
    }
}

struct Worker<'a> {
    inspect: bool,
    profile: &'a Profile,
    runtime: tokio::runtime::Runtime,
}
impl Prepare for Worker<'_> {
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
                .sign_for_gate(&signer, 1, &(first.clone() + " "))
                .is_err()
        );
        let start = std::time::Instant::now();
        let (release, _) = profile.sign_for_gate(&signer, 1, &first)?;
        println!("VIEW signing and verification {:?}", start.elapsed());
        let signed = serde_json::to_vec(&release)?;
        let initial = profile.command("init", Some(0), &signed[..])?;
        assert_eq!(initial["generation"], 1);
        let second =
            serde_json::to_vec(&profile.sign_for_gate(&signer, 2, &fixture(&profile, 2))?.0)?;
        assert!(profile.command("switch", Some(0), &second[..]).is_err());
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
        assert_eq!(read()?["generated_at_ms"], 2);
        assert_eq!(
            read()?["rules"],
            json!({"source":"release","number":2,"commit":"a".repeat(40)})
        );
        let path = dir.path().join("workerd");
        fs::rename(&path, dir.path().join("offline"))?;
        let unavailable = profile.command("status", None, std::io::empty())?;
        assert_eq!(unavailable["preflight"], "unavailable");
        assert_eq!(unavailable["generation"], 2);
        fs::rename(dir.path().join("offline"), &path)?;
        let back = profile.command("rollback", Some(2), std::io::empty())?;
        assert_eq!(back["artifact"], initial["artifact"]);
        assert_eq!(read()?["generated_at_ms"], 1);
        assert_eq!(read()?["rules"]["number"], 1);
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
        let third =
            serde_json::to_vec(&rotated.sign_for_gate(&signer, 3, &fixture(&rotated, 3))?.0)?;
        let recovered = rotated.command("switch", Some(3), &third[..])?;
        assert_eq!(recovered["number"], 3);
        assert_eq!(recovered["highest"], 3);
        assert_eq!(recovered["preflight"], "passed");
        Ok(())
    }
}
