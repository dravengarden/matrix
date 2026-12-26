mod query;
use query::named;

#[test]
fn a_query_is_found_however_it_is_written() {
    assert_eq!(named("\"SELECT 1 FROM events WHERE seq=1\""), 1);
    assert_eq!(
        named("\"SELECT 1 FROM \\\n   events e\", \"JOIN events\""),
        2
    );
    assert_eq!(named("\"INSERT INTO transcript_anchors(seq)\""), 1);
    assert_eq!(named("\"events AS e INDEXED BY some_idx\""), 1);
    assert_eq!(named("\"FROM events AS e\", \"UPDATE events SET\""), 2);
    assert_eq!(named("// SELECT 1 FROM events\nlet events = 1;"), 0);
    assert_eq!(
        named("\"FROM subagent_events e JOIN core_events events\""),
        0
    );
}
