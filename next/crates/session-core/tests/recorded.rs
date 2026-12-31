#[test]
fn recorded_transitions() {
    let decide: fn(&[u8]) -> Option<Vec<u8>> = session_core::decide;
    let cases = include_str!("cases.txt").trim().split("\n\n");
    for case in cases {
        let mut lines = case.lines();
        let name = lines.next().unwrap();
        let input = lines.next().unwrap().as_bytes();
        let expected = lines.next().unwrap();
        assert!(lines.next().is_none());
        assert_eq!(
            decide(input).as_deref(),
            (expected != "-").then_some(expected.as_bytes()),
            "{name}"
        );
    }
}

#[test]
fn oversize_input_is_refused_before_parsing() {
    let mut bytes = include_str!("cases.txt")
        .lines()
        .nth(1)
        .unwrap()
        .as_bytes()
        .to_vec();
    bytes.resize(131_072, b' ');
    assert!(session_core::decide(&bytes).is_some());
    bytes.push(b' ');
    assert!(session_core::decide(&bytes).is_none());
}
