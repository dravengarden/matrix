//! The signer runs on a dedicated builder. The host only reads a public pin.
//! The two commands share the claim format and the exact admission checks.
use super::*;
use crate::local_operator::require_read_only;
use crate::pack_views::{Fact, View};
use crate::product_auth::{ProductPrincipal, local_product_principal};
use cardea_core::kernel_v4::hybrid::{KeyAlg, SEED_LEN, SigningKey, sign_jws};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::PathBuf,
    process::{Command, Stdio},
    time::Instant,
};

fn protected_tree(path: &Path) -> Result<()> {
    ensure!(path.is_absolute(), "expected absolute release path");
    let mut prefix = PathBuf::new();
    for part in path.components() {
        ensure!(
            !matches!(part, std::path::Component::ParentDir),
            "relative release path"
        );
        prefix.push(part);
        require_read_only(&prefix)?;
    }
    Ok(())
}

#[derive(Clone)]
pub(crate) struct Profile {
    pub component: &'static str,
    pub descriptor: &'static [u8],
    pub sample: &'static str,
    pub root: PathBuf,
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
        let bytes = fs::read(self.root.join("release.pub"))?;
        let key = PublicKey::from_bytes(KeyAlg::Ed25519MlDsa65, &bytes)
            .map_err(|error| anyhow::anyhow!("invalid view public key: {error:?}"))?;
        Ok(self.policy(key))
    }

    fn sign_for_gate(
        &self,
        signer: &SigningKey,
        number: u64,
        built: &str,
    ) -> Result<(Release, String)> {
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
        let claims = Claims {
            component: self.component.into(),
            contract: hex_sha256(self.descriptor),
            number,
            artifact: hex_sha256(artifact.as_bytes()),
        };
        ensure!(
            gate["component"] == claims.component
                && gate["contract"] == claims.contract
                && gate["artifact"] == claims.artifact
                && gate["unsigned"] == true
                && gate["turns"].as_u64().is_some_and(|n| n >= 2)
                && gate["brokenParked"] == json!([]),
            "rebuild does not match view gate"
        );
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

    pub(crate) fn build(&self, script: &str, number: u64, approved: &str) -> Result<()> {
        ensure!(
            approved.len() == 40 && approved.bytes().all(|b| b.is_ascii_hexdigit()),
            "expected a full approved commit"
        );
        let start = Instant::now();
        // No secret on the command line, environment or build worker. Read the
        // dedicated signer's binary credential stream only after the workers exit.
        let output = Command::new("bash")
            .args(["-ec", script, "view-release", approved])
            .stdin(Stdio::null())
            .stderr(Stdio::inherit())
            .output()?;
        ensure!(output.status.success(), "view build refused");
        let mut seed = [0; SEED_LEN];
        std::io::stdin().read_exact(&mut seed)?;
        let key = SigningKey::from_seed(&seed);
        seed.fill(0);
        let (release, commit) =
            self.sign_for_gate(&key, number, std::str::from_utf8(&output.stdout)?)?;
        eprintln!(
            "{}",
            json!({"action":"built","commit":commit,"number":number,"component":self.component,"artifact":hex_sha256(release.artifact.as_bytes()),"contract":hex_sha256(self.descriptor),"elapsed_ms":start.elapsed().as_millis()})
        );
        println!("{}", serde_json::to_string(&release)?);
        Ok(())
    }

    pub(crate) fn operate(&self, action: &str, expected: Option<u64>) -> Result<Value> {
        self.command(action, expected, std::io::stdin())
    }
    fn command(&self, action: &str, expected: Option<u64>, stream: impl Read) -> Result<Value> {
        let policy = self.installed()?;
        let path = self.root.join("home");
        let prepare = Worker {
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
        let home = if action == "init" {
            ensure!(expected == Some(0), "initial generation must be zero");
            Home::create(&path, policy, prepare, read()?)?
        } else {
            let mut home = Home::open(&path, policy, prepare)?;
            if action != "status" {
                ensure!(
                    Some(home.record.generation) == expected,
                    "selection changed, inspect status"
                );
                let change = match action {
                    "switch" => Change::Forward(read()?),
                    "rollback" => Change::Previous,
                    "baseline" => Change::Baseline,
                    _ => anyhow::bail!("unknown view command"),
                };
                home.switch(change, |_| {})?;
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

    fn reader_binary(&self) -> Result<PathBuf> {
        protected_tree(&self.root)?;
        for path in ["release.pub", "home", "home/baseline", "home/selection"] {
            require_read_only(&self.root.join(path))?;
        }
        // Allow the operator to pin workerd via a link to an immutable
        // executable. Never execute the unresolved path.
        let path = self.root.join("workerd");
        let target = if fs::symlink_metadata(&path)?.is_symlink() {
            fs::read_link(&path)?
        } else {
            path
        };
        protected_tree(&target)?;
        let binary = fs::canonicalize(&target)?;
        ensure!(binary.is_file(), "expected a worker executable");
        Ok(binary)
    }

    // Readers take one immutable selection, independent of an in-flight
    // preflight. The next request observes the new generation after rename.
    pub(crate) async fn answer(self, principal: ProductPrincipal, fact: Value) -> Result<Value> {
        let (profile, binary) = tokio::task::spawn_blocking(move || -> Result<_> {
            let binary = self.reader_binary()?;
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
        let (descriptor, pack) = tokio::task::spawn_blocking(move || -> Result<_> {
            let policy = self.installed()?;
            let (record, baseline) = journal::Journal::snapshot(&self.root.join("home"))?;
            let current = record
                .restore(&policy, &baseline)?
                .ok_or_else(|| anyhow::anyhow!("view no longer admitted"))?;
            Ok((self.descriptor, current.pack))
        })
        .await??;
        let view = View::prepare(&binary, pack.module_source, descriptor, pack.memory_mb).await?;
        let fact = Fact::new(principal.user_id.clone(), fact);
        Ok(View::answer(Some(&view), &principal, async move |_| Ok(vec![fact])).await?)
    }
}

struct Worker<'a> {
    inspect: bool,
    profile: &'a Profile,
    runtime: tokio::runtime::Runtime,
}
impl Prepare for Worker<'_> {
    type View = Option<View>;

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
        let sample: Value = serde_json::from_str(self.profile.sample)?;
        let turn = &sample["turns"][0];
        let principal = local_product_principal();
        let fact = Fact::new(principal.user_id.clone(), turn["input"]["facts"][0].clone());
        let view = self.runtime.block_on(View::prepare(
            &self.profile.root.join("workerd"),
            pack.module_source.clone(),
            self.profile.descriptor,
            pack.memory_mb,
        ))?;
        let answer =
            self.runtime
                .block_on(View::answer(Some(&view), &principal, async move |_| {
                    Ok(vec![fact])
                }))?;
        ensure!(
            answer == turn["expect"]["events"][0],
            "view sample mismatch"
        );
        Ok(Some(view))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{RngCore, rngs::OsRng};

    fn sample(root: PathBuf) -> Profile {
        Profile {
            component: "upgrade-overview",
            descriptor: include_bytes!(
                "../../../../actors/upgrade-overview/b2605104855db445654270e06524234acae2e9a109361e3fbc8c20a009dfe44d.json"
            ),
            sample: include_str!("../../../../actors/upgrade-overview/tests/replay.json"),
            root,
            floor: 1,
        }
    }

    fn fixture(profile: &Profile, number: u64) -> String {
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
        let start = Instant::now();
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
            assert!(require_read_only(&dir.path().join(path)).is_err());
        }
        let read = || {
            runtime.block_on(profile.clone().read_answer(
                dir.path().join("workerd"),
                local_product_principal(),
                fact.clone(),
            ))
        };
        assert_eq!(read()?["generated_at_ms"], 2);
        let path = dir.path().join("workerd");
        fs::rename(&path, dir.path().join("offline"))?;
        let unavailable = profile.command("status", None, std::io::empty())?;
        assert_eq!(unavailable["preflight"], "unavailable");
        assert_eq!(unavailable["generation"], 2);
        fs::rename(dir.path().join("offline"), &path)?;
        let back = profile.command("rollback", Some(2), std::io::empty())?;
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
        let third =
            serde_json::to_vec(&rotated.sign_for_gate(&signer, 3, &fixture(&rotated, 3))?.0)?;
        let recovered = rotated.command("switch", Some(3), &third[..])?;
        assert_eq!(recovered["number"], 3);
        assert_eq!(recovered["highest"], 3);
        assert_eq!(recovered["preflight"], "passed");
        Ok(())
    }
}
