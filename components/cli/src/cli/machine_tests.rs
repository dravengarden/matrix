use super::*;
use crate::store::Store;

fn enroll(url: &str, dir: &Path) -> MachineEnrollArgs {
    MachineEnrollArgs {
        database_url: Some(url.to_owned()),
        data_dir: dir.to_owned(),
        machine_id: "near".to_owned(),
        display_name: "Near".to_owned(),
        ttl_seconds: 60,
        owner: machine_owner::Target::default(),
    }
}

/// The server runs meanwhile, and may be creating a session at that moment.
#[tokio::test]
async fn the_machine_commands_leave_an_open_creation_to_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("matrix.sqlite3").display());
    let server = Store::connect(&url, dir.path().join("artifacts"));
    let server = server.await.unwrap();
    server.migrate().await.unwrap();
    let open = serde_json::json!({"pending": true, "session_id": "new", "owner": "owner"});
    assert!(server.claim_creation("scope", &open).await.unwrap());
    let seen = async || server.creation_receipt("scope").await.unwrap().unwrap();

    enroll_machine(enroll(&url, dir.path())).await.unwrap();
    assert_eq!(seen().await, open);
    let token = server
        .create_machine_enrollment("near", "Near", 60)
        .await
        .unwrap();
    let seal = "CQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
    let enrolled = server.consume_machine_enrollment(&token, "ssh-ed25519 dGVzdA==", seal);
    enrolled.await.unwrap();
    let revoke = MachineRevokeArgs {
        database_url: Some(url.clone()),
        data_dir: dir.path().to_owned(),
        machine_id: "near".to_owned(),
        owner: machine_owner::Target::default(),
    };
    revoke_machine(revoke).await.unwrap();
    assert_eq!(seen().await, open);

    server.migrate().await.unwrap();
    assert_eq!(seen().await, Store::creation_not_started());
}

/// A file that another user made there could keep the server from starting.
#[tokio::test]
async fn the_machine_commands_open_the_main_database_only() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("matrix.sqlite3").display());
    let server = Store::connect(&url, dir.path().join("artifacts"));
    server.await.unwrap().migrate().await.unwrap();
    let evals = dir.path().join("evals.sqlite");
    std::fs::remove_file(&evals).unwrap();
    enroll_machine(enroll(&url, dir.path())).await.unwrap();
    assert!(!evals.exists());
}

#[tokio::test]
async fn the_machine_commands_create_no_database() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("matrix.sqlite3");
    let url = format!("sqlite://{}", file.display());
    assert!(enroll_machine(enroll(&url, dir.path())).await.is_err());
    assert!(!file.exists());
}
