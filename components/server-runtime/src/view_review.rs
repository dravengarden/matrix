//! Private, per-view review history. The caller supplies neither the history
//! nor the slot. The journal and the released numbers must survive restores.
use crate::provider_family::vendor;
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, path::Path};
mod verdict;
pub use verdict::{PROMPT, approved};
#[cfg(test)]
mod tests;

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Vote {
    pub call: String,
    pub provider: String,
    pub preset: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub vendor: String,
    pub account: String,
    pub revision: String,
    pub prompt: String,
    pub text: String,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Review {
    purpose: String,
    pub commit: String,
    pub base: String,
    pub tree: String,
    pub votes: [Vote; 2],
    required: Vec<String>,
    epoch: u64,
    previous: usize,
}

fn oid(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl Review {
    pub fn check(&self, commit: &str, base: &str) -> Result<()> {
        let [a, b] = &self.votes;
        let digest = a.revision.strip_prefix("sha256:").unwrap_or(&a.revision);
        ensure!(
            self.purpose == "view_release"
                && oid(commit)
                && oid(base)
                && oid(&self.tree)
                && self.commit == commit
                && self.base == base
                && a.call != b.call
                && a.vendor != b.vendor
                && a.revision == b.revision
                && digest.len() == 64
                && digest.bytes().all(|c| c.is_ascii_hexdigit()),
            "two different reviewers on the same revision required"
        );
        for vote in &self.votes {
            ensure!(
                vendor(&vote.provider, &vote.model) == Some(vote.vendor.as_str())
                    && vote.prompt == crate::digest::hex_sha256(PROMPT.as_bytes())
                    && [
                        &vote.call,
                        &vote.provider,
                        &vote.preset,
                        &vote.account,
                        &vote.revision
                    ]
                    .iter()
                    .all(|s| !s.trim().is_empty()),
                "incomplete review binding"
            );
            approved(&vote.text, &self.required)?;
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct Start {
    purpose: String,
    commit: String,
    tree: String,
    base: String,
    call: String,
    provider: String,
    preset: String,
    #[serde(default)]
    model: String,
    revision: String,
    prompt: String,
    epoch: u64,
    previous: usize,
    decision: Option<Decision>,
}

#[derive(Serialize, Deserialize)]
enum Decision {
    Lost,
    Approved(Vote),
    Refused(String),
}

#[derive(Default, Serialize, Deserialize)]
struct History {
    starts: Vec<Start>,
    // Completion order, independent of start order. Never cleared.
    refusals: Vec<usize>,
    boundaries: Vec<Boundary>,
    since: usize,
}

#[derive(Serialize, Deserialize)]
enum Boundary {
    Signed {
        commit: String,
        number: u64,
        #[serde(default)]
        issuance: Option<[u8; 32]>,
        #[serde(default)]
        calls: Option<[String; 2]>,
    },
    Manual {
        reason: String,
        // Earlier journals recorded only the reason.
        at_ms: Option<u64>,
        uid: Option<u32>,
        login_uid: Option<u32>,
    },
}

pub struct Journal<'a> {
    dir: &'a Path,
    _lock: fs::File,
    history: History,
}

fn opaque(text: &str) -> Value {
    json!({"verdict":"unreadable","findings":[{"title":"Unstructured reviewer output","body":text}]})
}

#[cfg(target_os = "linux")]
pub fn reset_command(args: &[String]) -> Result<()> {
    use crate::local_operator::{
        review::{ROOT, host_policy},
        uid,
    };
    ensure!(uid() == 0, "root operator required");
    let [reason] = args else {
        anyhow::bail!("view-review-reset REASON")
    };
    let policy = host_policy()?;
    reset_at(Path::new(ROOT), policy.controller_uid, reason)
}

fn reset_at(dir: &Path, owner: u32, reason: &str) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    ensure!(
        !reason.trim().is_empty() && reason.len() <= 1024,
        "supply a short reset reason"
    );
    // Require the existing lock and journal. A reset cannot initialize an empty store.
    for name in ["reviews.lock", "reviews.json"] {
        let m = fs::symlink_metadata(dir.join(name))?;
        ensure!(
            m.is_file() && m.uid() == owner && m.mode() & 0o400 != 0,
            "invalid review file"
        );
    }
    let lock = fs::File::open(dir.join("reviews.lock"))?;
    lock.lock()?;
    let history = serde_json::from_slice(&fs::read(dir.join("reviews.json"))?)?;
    Journal {
        dir,
        _lock: lock,
        history,
    }
    .reset(reason)
}

impl<'a> Journal<'a> {
    pub fn open(dir: &'a Path) -> Result<Self> {
        let lock = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("reviews.lock"))?;
        lock.lock()?;
        let history = match fs::read(dir.join("reviews.json")) {
            Ok(data) => serde_json::from_slice(&data)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => History::default(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            dir,
            _lock: lock,
            history,
        })
    }

    fn save(&self) -> Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(self.dir)?;
        serde_json::to_writer(&mut file, &self.history)?;
        if crate::local_operator::uid() == 0 {
            use std::os::unix::fs::MetadataExt;
            let owner = fs::metadata(self.dir)?;
            std::os::unix::fs::chown(file.path(), Some(owner.uid()), Some(owner.gid()))?;
        }
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
        file.as_file().sync_all()?;
        file.persist(self.dir.join("reviews.json"))?;
        fs::File::open(self.dir)?.sync_all()?;
        Ok(())
    }

    fn epoch(&self) -> u64 {
        self.history.boundaries.len() as u64
    }

    fn available(&self) -> Result<()> {
        let lost = self
            .history
            .starts
            .iter()
            .filter(|s| {
                s.epoch == self.epoch() && matches!(s.decision, None | Some(Decision::Lost))
            })
            .count();
        // A delayed refusal counts when received, even if its call started before a release.
        let refused = self
            .history
            .refusals
            .len()
            .checked_sub(self.history.since)
            .context("invalid release history")?;
        ensure!(refused < 3, "review refusal limit reached");
        ensure!(lost < 5, "unresolved review start limit reached");
        Ok(())
    }

    fn prior(&self, count: usize) -> Result<(Vec<Value>, Vec<String>)> {
        let mut entries = vec![];
        let mut required = vec![];
        for &index in &self.history.refusals[count.saturating_sub(20)..count] {
            let start = &self.history.starts[index];
            let Some(Decision::Refused(text)) = &start.decision else {
                anyhow::bail!("missing refusal")
            };
            let response = serde_json::from_str::<Value>(text)
                .ok()
                .filter(|v| v["verdict"].is_string() && v["findings"].is_array())
                .unwrap_or_else(|| opaque(text));
            let mut findings = response["findings"].clone();
            if let Some(items) = findings.as_array_mut() {
                for (n, item) in items.iter_mut().enumerate() {
                    if let Some(map) = item.as_object_mut() {
                        map.remove("finding_id");
                    }
                    if !matches!(item["severity"].as_str(), Some("medium" | "low")) {
                        if !item.is_object() {
                            *item = json!({"original":item});
                        }
                        let id = format!("{index}/{n}");
                        item["finding_id"] = json!(id);
                        required.push(id);
                    }
                }
            }
            entries.push(
                json!({"commit":start.commit,"verdict":response["verdict"],"findings":findings}),
            );
        }
        Ok((entries, required))
    }

    pub fn document(&self, source: &str) -> Result<String> {
        let (previous, _) = self.prior(self.history.refusals.len())?;
        let data =
            json!({"source":serde_json::from_str::<Value>(source)?,"previous_refusals":previous})
                .to_string();
        ensure!(
            data.len() <= crate::managed_calls::history::MAX_DOCUMENT_BYTES,
            "review history cannot be truncated"
        );
        Ok(data)
    }

    pub fn required(&self) -> Result<Vec<String>> {
        Ok(self.prior(self.history.refusals.len())?.1)
    }

    pub fn pending(&self) -> Vec<(String, String)> {
        self.history
            .starts
            .iter()
            .filter(|s| s.decision.is_none())
            .map(|s| (s.commit.clone(), s.call.clone()))
            .collect()
    }

    // Reconcile only stored terminal results. No call can be created here.
    pub fn recover_terminal(
        &mut self,
        call: &str,
        account: &str,
        result: Option<&Value>,
        usable: bool,
    ) -> Result<()> {
        let Some(start) = self.history.starts.iter().find(|s| s.call == call) else {
            anyhow::bail!("unknown review")
        };
        if start.decision.is_some() {
            return Ok(());
        }
        let Some(result) = result else {
            return self.lost(call);
        };
        let text = result["text"].as_str().unwrap_or_default();
        if text.trim().is_empty() {
            return self.lost(call);
        }
        if result["truncated"] != false {
            return self.finish(call, account, &opaque(text).to_string(), false);
        }
        self.finish(
            call,
            account,
            text,
            usable && result.get("release_error").is_none(),
        )
    }

    pub fn lost(&mut self, call: &str) -> Result<()> {
        let start = self
            .history
            .starts
            .iter_mut()
            .find(|s| s.call == call)
            .context("unknown review")?;
        if matches!(start.decision, Some(Decision::Lost)) {
            return Ok(());
        }
        ensure!(start.decision.is_none(), "decision already recorded");
        start.decision = Some(Decision::Lost);
        self.save()
    }

    pub fn first_vendor(&self, commit: &str) -> Option<&str> {
        self.history
            .starts
            .iter()
            .find(|s| s.commit == commit)
            .and_then(|s| vendor(&s.provider, &s.model))
    }

    pub fn start(&mut self, input: StartInput<'_>) -> Result<usize> {
        self.available()?;
        let StartInput {
            commit,
            tree,
            base,
            call,
            provider,
            preset,
            model,
            revision,
        } = input;
        ensure!(
            oid(commit) && oid(tree) && oid(base),
            "invalid review identity"
        );
        let current = vendor(provider, model).context("unknown review model vendor")?;
        if self.history.starts.iter().any(|s| s.call == call) {
            return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists).into());
        }
        let epoch = self.epoch();
        let previous = self.history.refusals.len();
        let mut slots = self
            .history
            .starts
            .iter()
            .filter(|s| s.tree == tree || s.commit == commit);
        let slot = if let Some(first) = slots.next() {
            if slots.next().is_some()
                || first.commit != commit
                || first.tree != tree
                || !matches!(first.decision, Some(Decision::Approved(_)))
            {
                return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists).into());
            }
            ensure!(
                first.epoch == epoch
                    && first.previous == previous
                    && first.base == base
                    && first.revision == revision
                    && vendor(&first.provider, &first.model).is_some_and(|old| old != current),
                "second reviewer or document mismatch"
            );
            2
        } else {
            1
        };
        self.history.starts.push(Start {
            purpose: "view_release".into(),
            commit: commit.into(),
            tree: tree.into(),
            base: base.into(),
            call: call.into(),
            provider: provider.into(),
            preset: preset.into(),
            model: model.into(),
            revision: revision.into(),
            prompt: crate::digest::hex_sha256(PROMPT.as_bytes()),
            previous,
            epoch,
            decision: None,
        });
        // Until a verdict is durable, every start consumes a lost-review slot.
        self.save()?;
        Ok(slot)
    }

    // A refusal must survive a crash before the terminal call CAS. Only
    // approvals wait for a successful CAS. No verdict remains a lost start.
    pub fn before_terminal(
        &mut self,
        call: &str,
        account: &str,
        text: &str,
        usable: bool,
    ) -> Result<bool> {
        let start = self
            .history
            .starts
            .iter()
            .find(|s| s.call == call)
            .context("unknown review")?;
        if text.trim().is_empty() {
            self.lost(call)?;
            return Ok(false);
        }
        if let Some(Decision::Refused(saved)) = &start.decision {
            ensure!(saved == text, "conflicting review replay");
            // The previous rename may have succeeded but directory sync failed.
            fs::File::open(self.dir)?.sync_all()?;
            return Ok(false);
        }
        ensure!(start.decision.is_none(), "decision already recorded");
        if usable && !account.is_empty() && approved(text, &self.prior(start.previous)?.1).is_ok() {
            return Ok(true);
        }
        self.finish(call, account, text, false)?;
        Ok(false)
    }

    pub fn finish(&mut self, call: &str, account: &str, text: &str, completed: bool) -> Result<()> {
        let index = self
            .history
            .starts
            .iter()
            .position(|s| s.call == call)
            .context("unknown review")?;
        let start = &self.history.starts[index];
        ensure!(start.decision.is_none(), "decision already recorded");
        let (_, required) = self.prior(start.previous)?;
        let decision = if completed && !account.is_empty() && approved(text, &required).is_ok() {
            Decision::Approved(Vote {
                call: start.call.clone(),
                provider: start.provider.clone(),
                preset: start.preset.clone(),
                model: start.model.clone(),
                vendor: vendor(&start.provider, &start.model)
                    .context("unknown review model vendor")?
                    .into(),
                revision: start.revision.clone(),
                account: account.into(),
                prompt: start.prompt.clone(),
                text: text.into(),
            })
        } else {
            if text.trim().is_empty() {
                return self.lost(call);
            }
            self.history.refusals.push(index);
            Decision::Refused(text.into())
        };
        self.history.starts[index].decision = Some(decision);
        self.save()
    }

    // The isolated signer has no access to Controller call records. Require
    // its local journal to have settled all starts before either signing check.
    pub fn for_signing(&self, commit: &str) -> Result<Review> {
        ensure!(self.pending().is_empty(), "review recovery required");
        self.review(commit)
    }

    pub fn review(&self, commit: &str) -> Result<Review> {
        self.available()?;
        let mut slots = self.history.starts.iter().filter(|s| s.commit == commit);
        let first = slots.next().context("no review")?;
        let second = slots.next().context("second approval required")?;
        let epoch = self.epoch();
        let previous = self.history.refusals.len();
        let vote = |s: &Start| -> Result<Vote> {
            ensure!(
                s.purpose == first.purpose
                    && s.tree == first.tree
                    && s.base == first.base
                    && s.epoch == epoch
                    && s.previous == previous,
                "stale review"
            );
            let Some(Decision::Approved(v)) = &s.decision else {
                anyhow::bail!("not approved")
            };
            Ok(v.clone())
        };
        let review = Review {
            purpose: first.purpose.clone(),
            commit: commit.into(),
            base: first.base.clone(),
            tree: first.tree.clone(),
            votes: [vote(first)?, vote(second)?],
            epoch,
            previous,
            required: self.prior(previous)?.1,
        };
        review.check(commit, &first.base)?;
        Ok(review)
    }

    pub(crate) fn signed(
        &mut self,
        review: &Review,
        number: u64,
        issuance: [u8; 32],
    ) -> Result<()> {
        ensure!(
            self.for_signing(&review.commit)? == *review && number > 0,
            "stale release"
        );
        self.record_issuance(
            &review.commit,
            number,
            review.votes.each_ref().map(|v| v.call.clone()),
            issuance,
        )
    }

    fn record_issuance(
        &mut self,
        commit: &str,
        number: u64,
        calls: [String; 2],
        issuance: [u8; 32],
    ) -> Result<()> {
        self.history.since = self.history.refusals.len();
        self.history.boundaries.push(Boundary::Signed {
            commit: commit.into(),
            number,
            calls: Some(calls),
            issuance: Some(issuance),
        });
        self.save()
    }

    #[cfg(test)]
    pub(crate) fn fixture_issuance(
        &mut self,
        commit: &str,
        number: u64,
        calls: [String; 2],
        issuance: [u8; 32],
    ) -> Result<()> {
        self.record_issuance(commit, number, calls, issuance)
    }

    /// Root only reads the Controller's existing files. Old number-only
    /// boundaries remain readable, but cannot authorize new publication.
    pub(crate) fn require_issuance(
        dir: &Path,
        commit: &str,
        number: u64,
        calls: &[String; 2],
        issuance: [u8; 32],
    ) -> Result<()> {
        let lock = fs::File::open(dir.join("reviews.lock"))?;
        lock.lock_shared()?;
        let history: History = serde_json::from_slice(&fs::read(dir.join("reviews.json"))?)?;
        ensure!(history.boundaries.iter().any(|b|matches!(b,Boundary::Signed{commit:c,number:n,calls:Some(ids),issuance:Some(d)} if c==commit && *n==number && ids==calls && *d==issuance)),"no Controller authorization for this issuance");
        Ok(())
    }

    fn reset(&mut self, reason: &str) -> Result<()> {
        for start in &mut self.history.starts {
            if start.decision.is_none() {
                start.decision = Some(Decision::Lost);
            }
        }
        self.history.since = self.history.refusals.len();
        self.history.boundaries.push(Boundary::Manual {
            reason: reason.into(),
            at_ms: Some(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_millis()
                    .try_into()?,
            ),
            uid: Some(crate::local_operator::uid()),
            login_uid: crate::local_operator::login_uid(),
        });
        self.save()
    }
}

pub struct StartInput<'a> {
    pub commit: &'a str,
    pub tree: &'a str,
    pub base: &'a str,
    pub call: &'a str,
    pub provider: &'a str,
    pub preset: &'a str,
    pub model: &'a str,
    pub revision: &'a str,
}
