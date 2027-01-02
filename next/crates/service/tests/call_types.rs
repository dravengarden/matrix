#![allow(clippy::disallowed_methods)]
#[test]
fn call_views() {
    let row = serde_json::json!({"title":"t","created_ms":1,"changed_ms":1,"last":0,"activity":"idle","approvals":0,"questions":0,"queued":0,"session":"n-c","provider":"p","start":{"tag":"ready"},"parent":"n-p","call":{"id":"c","purpose":"task","state":"open","notice":"none"},"calls_open":0,"steer":{"prompt":"p"}});
    let summary: service::generated::Summary = serde_json::from_value(row.clone()).unwrap();
    assert_eq!(serde_json::to_value(summary).unwrap(), row);
}
#[test]
fn call_arguments_are_closed() {
    use service::generated::*;
    for bad in [
        r#"{"after":9007199254740992}"#,
        r#"{"after":null}"#,
        r#"{"session":"n-x"}"#,
    ] {
        assert!(serde_json::from_str::<CallList>(bad).is_err());
    }
    assert!(serde_json::from_str::<CallList>(r#"{"after":1}"#).is_ok());
}
