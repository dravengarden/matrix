//! Read only the terminal outcomes of previously reserved calls. Never keep
//! the file lock across a store await or dispatch a replacement review.
use super::*;

pub(super) async fn current(state: &crate::server::AppState) -> Result<Journal<'static>> {
    let store = state.store.as_ref().context("store unavailable")?;
    reconcile(Path::new(ROOT), |parent, call| async move {
        Ok(store.managed_call(&parent, &call).await?)
    })
    .await
}

async fn reconcile<F: Future<Output = Result<Option<Record>>> + Send>(
    dir: &Path,
    read: impl Fn(String, String) -> F,
) -> Result<Journal<'_>> {
    let pending = Journal::open(dir)?.pending();
    let mut terminal = Vec::new();
    for (commit, call) in &pending {
        let claim = match Claim::read(dir, commit, call) {
            Ok(claim) => claim,
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|err| err.kind() == std::io::ErrorKind::NotFound) =>
            {
                // The journal precedes both filesystem links and admission.
                // Keep this slot charged until an operator settles it.
                continue;
            }
            Err(e) => return Err(e),
        };
        if let Some(record) = read(claim.parent.clone(), claim.call.clone()).await?
            && record.state.terminal()
        {
            ensure!(
                record.call_id == *call && record.placement.parent_session_id == claim.parent,
                "wrong stored review"
            );
            let usable = claim.evidence(&record).is_ok();
            terminal.push((record, usable));
        }
    }
    let mut journal = Journal::open(dir)?;
    ensure!(
        journal.pending() == pending,
        "review set changed during recovery"
    );
    for (record, usable) in terminal {
        let account = record
            .provider_account_id
            .as_ref()
            .map_or("", |id| id.as_str());
        journal.recover_terminal(&record.call_id, account, record.result.as_ref(), usable)?;
    }
    Ok(journal)
}

#[cfg(test)]
#[tokio::test]
async fn review_record_recovers_terminal_before_new_claim() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let claim = tests::fixture();
    claim.reserve(dir.path())?;
    let mut record = tests::record(&claim)?;
    record.result = Some(
        json!({"truncated":false,"text":json!({"verdict":"needs-attention","findings":[{"severity":"critical","body":"lost finding"}]}).to_string()}),
    );
    let journal = reconcile(dir.path(), |_, _| {
        std::future::ready(Ok(Some(record.clone())))
    })
    .await?;
    assert_eq!(journal.required()?, ["0/0"]);
    assert!(journal.document("{}")?.contains("lost finding"));
    drop(journal);
    let journal = reconcile(dir.path(), |_, _| async {
        anyhow::bail!("already decided")
    })
    .await?;
    assert_eq!(journal.required()?, ["0/0"]);
    Ok(())
}

#[cfg(test)]
#[test]
fn review_record_interrupted_claim_child() -> Result<()> {
    if !Path::new("claim-stop").exists() {
        return Ok(());
    }
    let stop = fs::read_to_string("claim-stop")?;
    let dir = Path::new(".");
    tests::fixture().reserve_with(dir, Journal::open(dir)?, |step| {
        if step == stop {
            fs::write("paused", step).unwrap();
            std::thread::sleep(std::time::Duration::from_secs(30));
        }
    })
}

#[cfg(test)]
#[tokio::test]
async fn review_record_kill_before_both_claim_links_keeps_admission_open() -> Result<()> {
    use std::time::{Duration, Instant};
    for point in ["journal", "tree"] {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        fs::write(dir.join("claim-stop"), point)?;
        let mut child = std::process::Command::new(std::env::current_exe()?)
            .arg("review_record_interrupted_claim_child")
            .current_dir(dir)
            .spawn()?;
        let deadline = Instant::now() + Duration::from_secs(12);
        while !dir.join("paused").exists() {
            if let Some(status) = child.try_wait()? {
                anyhow::bail!("missed {point}: {status}")
            }
            if Instant::now() > deadline {
                child.kill()?;
                child.wait()?;
                anyhow::bail!("timeout at {point}")
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        child.kill()?;
        assert!(!child.wait()?.success());
        let journal = reconcile(dir, |_, _| async { anyhow::bail!("no published claim") }).await?;
        assert_eq!(journal.pending().len(), 1);
        let mut fresh = tests::fixture();
        fresh.commit = "d".repeat(40);
        fresh.tree = "e".repeat(40);
        fresh.call = "new".into();
        fresh.reserve_in(dir, journal)?;
        let journal = reconcile(dir, |_, _| async { Ok(None) }).await?;
        assert_eq!(journal.pending().len(), 2);
    }
    Ok(())
}
