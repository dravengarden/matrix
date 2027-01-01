#[test]
fn client_and_server_accept_the_same_form_answers() {
    for choice in ["accept", "decline", "accept:"] {
        for content in ["{}", " {}", "{}{}", "{", "", "[]", r#"{"x":"界"}"#] {
            let local = if choice != "accept" {
                Err(crate::problem(
                    "answer",
                    "only possible with accept",
                    choice,
                ))
            } else if matches!(content, "{}" | r#"{"x":"界"}"#) {
                Ok(())
            } else {
                Err(crate::problem("answer", "expected one JSON object", ""))
            };
            let server = crate::join::form::validate(choice, content);
            assert_eq!(
                serde_json::to_value(local).unwrap(),
                serde_json::to_value(server).unwrap()
            );
        }
    }
}
