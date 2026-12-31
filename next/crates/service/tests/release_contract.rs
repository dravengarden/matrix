//! Feed a real serialized request to the browser decoder in the release runner.
#[test]
#[ignore = "paired with the release runner's generated TypeScript decoder"]
fn attachment_round_trip() {
    use service::generated::Request;
    let input = serde_json::json!({
        "tag": "prompt", "session": "n-example", "operation": "send", "text": "example",
        "content": [{"type": "image", "digest": "a".repeat(64), "name": "sample"}]
    });
    let request: Request = serde_json::from_value(input.clone()).unwrap();
    request.validate().unwrap();
    let wire = serde_json::to_string(&request).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&wire).unwrap(),
        input
    );
    println!("REQUEST {wire}");
}
