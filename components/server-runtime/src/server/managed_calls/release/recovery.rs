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
        let claim = Claim::read(dir, commit, call)?;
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
