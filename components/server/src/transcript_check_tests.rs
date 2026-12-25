//! The check of what could move reads beside a serving Controller.

use matrix_cli::cli::model_audit::StoresArgs;
use matrix_cli::cli::transcript_check::{TranscriptCheckArgs, check};
use serde_json::json;

use crate::store::Store;
use crate::store::fixtures::session;

#[tokio::test]
async fn the_check_counts_by_provider_and_changes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let url = format!("sqlite://{}", root.path().join("main.sqlite3").display());
    let serving = Store::connect(&url, root.path().join("artifacts"))
        .await
        .unwrap();
    serving.migrate().await.unwrap();
    for (id, provider) in [("a", "codex"), ("b", "codex"), ("c", "claude-code")] {
        let mut meta = session(id);
        meta.provider = provider.to_owned();
        serving.insert_session(&meta).await.unwrap();
    }
    let mut args = TranscriptCheckArgs {
        stores: StoresArgs {
            database_url: url,
            home: home.clone(),
        },
        rows: true,
        provider: None,
    };
    let sum = |sessions, ready, reasons| {
        json!({"sessions": sessions, "rows": 0, "bytes": 0, "largest_bytes": 0,
               "ready": ready, "reasons": reasons})
    };
    let said = check(&args).await.unwrap();
    assert_eq!(
        said,
        json!({
            "schema": 1,
            "movable_providers": ["codex", "antigravity"],
            "providers": {
                "codex": sum(2, 2, json!({})),
                "claude-code": sum(1, 0, json!({"provider": 1})),
            },
            "rows": {"checked": 3, "refused": []},
        })
    );
    args.provider = Some("claude-code".to_owned());
    args.rows = false;
    let said = check(&args).await.unwrap();
    assert_eq!(said["providers"].as_object().unwrap().len(), 1);
    assert!(said.get("rows").is_none());
    assert_eq!(std::fs::read_dir(&home).unwrap().count(), 0);
}
