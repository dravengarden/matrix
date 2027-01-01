use super::*;
use machine_link::{Session, View};
use present::{Capture, Prepared};
use tower::ServiceExt;

fn workspace() -> Result<(Shelf, Session)> {
    let mut shelf = Shelf::new()?;
    shelf.joined.offers.tree.insert("node".into());
    shelf.add("n-doc", &json!([]), &json!([]))?;
    shelf.lift("n-doc")?;
    let binding = Session {
        account: "scope".into(),
        epoch: 1,
        worker: Some("worker".into()),
        launch: machine_wire::StartSession {
            session_id: "n-doc".into(),
            provider: "fixture".into(),
            provider_version: "1".into(),
            provider_generation_digest: "digest".into(),
            generation: "build".into(),
            cwd: "/trees/n-doc".into(),
            ..Default::default()
        },
    };
    let view = View::new(binding.clone()).unwrap();
    shelf.db().write_with(|tx| {
        let mut reg = Joined::registration_in(tx, "n-doc")?.context("session")?;
        reg.scope = Some("project/scope/test".into());
        tx.execute(
            "UPDATE service_sessions SET registration=? WHERE session='n-doc'",
            [serde_json::to_vec(&reg)?],
        )?;
        tx.execute_batch(
            "INSERT INTO service_projects VALUES('n-doc','node','/source','/trees/n-doc',NULL);
        INSERT INTO service_worktrees VALUES('n-doc','n-doc',NULL,'ticket');",
        )?;
        tx.execute(
            "INSERT INTO link_views VALUES('n-doc',?)",
            [serde_json::to_vec(&view)?],
        )?;
        Ok(())
    })?;
    Ok((shelf, binding))
}

fn prepare(service: &Joined, binding: &Session, op: &str) -> Result<Prepared> {
    service.prepare_document(
        binding.clone(),
        op.into(),
        Some(json!({"source":{"kind":"workspace_file","path":"note.md"}})),
    )
}
fn capture(service: &Joined, binding: &Session, op: &str) -> Result<Capture> {
    let Prepared::Read(c) = prepare(service, binding, op)? else {
        anyhow::bail!("expected a file read")
    };
    Ok(*c)
}

#[test]
fn docs_present_low_room_keeps_receipts_and_stops_an_inflight_read() -> Result<()> {
    let (shelf, binding) = workspace()?;
    let service = shelf.service();
    let full = service.clone().with_storage(|| true);
    let first = capture(service, &binding, "one")?;
    let repeat = capture(service, &binding, "one")?;
    let pending = capture(service, &binding, "two")?;
    let done = service.save_document(first, "original".into())?;
    assert!(matches!(prepare(&full, &binding, "one")?, Prepared::Found(r) if r == done));
    assert_eq!(full.save_document(repeat, "changed".into())?, done);
    let read = prepare(&full, &binding, "three").err();
    let write = full.save_document(pending, "new".into()).err();
    assert!(
        read.is_some() && write.is_some(),
        "read error {read:?}, write error {write:?}"
    );
    for error in [read, write].into_iter().flatten() {
        assert!(error.is::<present::NoRoom>());
        assert_eq!(error.to_string(), shelved::FULL);
    }
    assert_eq!(
        shelf.texts("SELECT content FROM presented_files")?,
        ["original"]
    );
    assert_eq!(shelf.texts("SELECT session FROM message_pins")?, ["n-doc"]);
    Ok(())
}

#[tokio::test]
async fn docs_present_removed_pin_is_gone_from_pages_and_unpacked_backup() -> Result<()> {
    let (shelf, binding) = workspace()?;
    let service = shelf.service();
    let marker = "removed-document-overflow-bytes";
    let other = "n-other-retained-session";
    shelf.add(other, &json!([]), &json!([]))?;
    let done = service.save_document(capture(service, &binding, "one")?, marker.repeat(6000))?;
    let db = shelf.path.join("ledger.sqlite");
    let contains =
        |bytes: &[u8], text: &str| bytes.windows(text.len()).any(|w| w == text.as_bytes());
    // Both files of the open ledger. The log goes right after the answer.
    let log = shelf.path.join("ledger.sqlite-wal");
    let kept = || -> Result<bool> {
        Ok(contains(&std::fs::read(&db)?, marker) || contains(&std::fs::read(&log)?, marker))
    };
    assert!(kept()?);
    let request = axum::http::Request::post("/v1/pins/remove")
        .header("content-type", "application/json")
        .extension(Caller::Person {
            subject: "owner".into(),
        })
        .body(axum::body::Body::from(
            json!({"id":done["value"]["doc_id"]}).to_string(),
        ))?;
    assert_eq!(
        service.pin_routes(true).oneshot(request).await?.status(),
        200
    );
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while kept()? && std::time::Instant::now() < until {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let clean_after_remove = !kept()?;
    assert_eq!(
        shelf.texts("SELECT operation FROM presented_files WHERE content IS NULL")?,
        ["one"]
    );
    shelf.db().write_with(|tx| {
        tx.execute("DELETE FROM link_views WHERE session='n-doc'", [])?;
        tx.execute("INSERT INTO service_trash VALUES('n-doc',1)", [])?;
        moved(tx, "n-doc", 1, "trash")
    })?;
    assert_eq!(shelf.erase(&["n-doc"])?, ["n-doc"]);
    let temp = tempfile::tempdir()?;
    let copy = shelf
        .db()
        .backup_checked(temp.path(), || true, restored::backup_reader)?;
    assert!(copy.to_string_lossy().contains(".zst1P"));
    let dir = temp.path().join("expanded");
    std::fs::create_dir(&dir)?;
    let expanded = dir.join("ledger.sqlite");
    std::fs::copy(copy, &expanded)?;
    drop(Journal::restore(&dir, &temp.path().join("generation"))?);
    let mut leaked = Vec::new();
    for path in [db, expanded] {
        let bytes = std::fs::read(&path)?;
        assert!(contains(&bytes, other));
        if contains(&bytes, marker) {
            leaked.push(path);
        }
    }
    assert!(leaked.is_empty(), "removed text survived in {leaked:?}");
    assert!(clean_after_remove);
    Ok(())
}
