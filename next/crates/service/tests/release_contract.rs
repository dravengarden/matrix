//! Feed a real serialized request to the browser decoder in the release runner.
#[test]
#[ignore = "paired with the release runner's generated TypeScript decoder"]
fn attachment_round_trip() {
    use service::generated::Request;
    let mut input = serde_json::json!({
        "tag": "prompt", "session": "n-example", "operation": "send", "text": "example",
        "content": (0..8).map(|n| serde_json::json!({
            "type":"image", "digest":format!("{n:064x}"), "name":format!("photo-{n}.png")
        })).collect::<Vec<_>>()
    });
    let request: Request = serde_json::from_value(input.clone()).unwrap();
    request.validate().unwrap();
    let wire = serde_json::to_string(&request).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&wire).unwrap(),
        input
    );
    let extra = input["content"][0].clone();
    input["content"].as_array_mut().unwrap().push(extra);
    if let Ok(nine) = serde_json::from_value::<Request>(input) {
        assert!(nine.validate().is_err(), "accepted nine images");
    }
    println!("REQUEST {wire}");
}
