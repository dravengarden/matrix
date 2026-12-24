//! A session whose worker was once stopped with its account.
use super::*;

#[tokio::test]
async fn the_proof_of_an_account_stop_stays_where_it_is() {
    let mut desk = Desk::new(full()).await;
    desk.sql("INSERT INTO provider_account_operations VALUES('u','revoke','h','{}')")
        .await;
    for (table, columns, values) in [
        ("provider_account_stops", "", ""),
        ("provider_account_agent_stops", "agent_no,", "1,"),
    ] {
        desk.sql(&format!(
            "INSERT INTO {table}(owner_user_id,operation_id,session_id,{columns}value)
             VALUES('u','revoke','{S}',{values}'proof')"
        ))
        .await;
    }
    let before = desk.main().await;
    desk.moves().to_actor(S).await.unwrap();
    desk.moves().to_hub(S).await.unwrap();
    assert_eq!(desk.main().await, before);
    for table in ["provider_account_stops", "provider_account_agent_stops"] {
        let query = format!("SELECT session_id || value FROM {table}");
        let kept = desk.store.texts(&query);
        assert_eq!(kept.await, [format!("{S}proof")]);
    }
    desk.nothing_left();
    desk.end().await;
}
