use super::*;
use crate::store::managed_calls::make_notify_call;

fn binding() -> Binding {
    Binding {
        session: "s".into(),
        agent_no: 2,
        owner: "o".into(),
        provider: "p".into(),
        account: "a".into(),
        native: Some("n".into()),
        context: None,
    }
}

#[test]
fn startup_observers_missing() {
    assert!(matches!(high_water(Ok(None), "w"), Answer::Missing));
    assert!(matches!(child_tail(Ok(None), "c"), Answer::Missing));
    assert!(matches!(calls(Ok(None)), Answer::Missing));
    assert!(matches!(turns(Ok(None)), Answer::Missing));
    assert!(matches!(
        first_request(Ok(None), &binding(), "t"),
        Answer::Missing
    ));
}

#[test]
fn startup_observers_unreadable() {
    let failed = || anyhow::anyhow!("source unavailable");
    assert!(matches!(
        high_water(Err(failed()), "w"),
        Answer::Unreadable(_)
    ));
    assert!(matches!(
        child_tail(Err(failed()), "c"),
        Answer::Unreadable(_)
    ));
    assert!(matches!(calls(Err(failed())), Answer::Unreadable(_)));
    assert!(matches!(turns(Err(failed())), Answer::Unreadable(_)));
    assert!(matches!(
        first_request(Err(failed()), &binding(), "t"),
        Answer::Unreadable(_)
    ));
}

#[test]
fn startup_observers_empty() {
    let rows = Rows::default();
    assert!(matches!(high_water(Ok(Some(&rows)), "w"), Answer::Empty));
    assert!(matches!(child_tail(Ok(Some(&rows)), "c"), Answer::Empty));
    assert!(matches!(calls(Ok(Some(&[]))), Answer::Empty));
    assert!(matches!(turns(Ok(Some(&[]))), Answer::Empty));
    assert!(matches!(
        first_request(Ok(Some(&[])), &binding(), "t"),
        Answer::Empty
    ));
}

#[test]
fn startup_observers_separate_epoch_and_child() {
    let rows = Rows {
        tasks: vec![],
        events: vec![
            ("c".into(), 1, 10, "old".into(), 7, "{}".into(), 1),
            (
                "c".into(),
                2,
                11,
                "new".into(),
                0,
                r#"{"extra":1}"#.into(),
                1,
            ),
            ("other".into(), 3, 12, "old".into(), 8, "{".into(), 1),
        ],
    };
    assert!(matches!(
        high_water(Ok(Some(&rows)), "new"),
        Answer::Present(0)
    ));
    assert!(matches!(
        high_water(Ok(Some(&rows)), "old"),
        Answer::Present(8)
    ));
    assert!(matches!(
        child_tail(Ok(Some(&rows)), "other"),
        Answer::Unreadable(_)
    ));
    let Answer::Present(tail) = child_tail(Ok(Some(&rows)), "c") else {
        panic!("missing tail")
    };
    assert_eq!((tail.seq, tail.rows), (2, 2));
    assert_eq!(tail.payload["extra"], 1);
}

#[test]
fn startup_observers_only_active_parent_notifications() {
    let (wanted, _) = make_notify_call("parent", "one", "a", true);
    let (silent, _) = make_notify_call("parent", "two", "b", false);
    let mut done = wanted.clone();
    done.state = State::Completed;
    let page = [silent, done, wanted];
    let Answer::Present(sample) = calls(Ok(Some(&page))) else {
        panic!("missing sample")
    };
    assert_eq!(sample.len(), 1);
    assert_eq!(sample[0].parent, "parent");
    assert_eq!(sample[0].child, page[2].child_session_id);
    assert_eq!(sample[0].state, State::Queued);
}

#[test]
fn startup_observers_ambiguous_or_damaged_attempt_is_not_absence() {
    fn event() -> CacheEvent {
        CacheEvent {
            session_id: "s".into(),
            agent_no: 2,
            event_id: "attempt:e:1".into(),
            owner_user_id: "o".into(),
            provider: "p".into(),
            account_id: "a".into(),
            native_session_id: Some("n".into()),
            turn_id: Some("t".into()),
            at_ms: 10,
            kind: "request_observed".into(),
            payload: serde_json::json!({
                "id":"1","native":"n","account":"a","start_ms":10,"end_ms":11,
                "start_source":"start","usage_source":"end","index":1,"success":true,
                "role":"parent","model":"m","epoch":"e","generation":"g","route":"r","prefix":"p"
            })
            .to_string(),
        }
    }
    let read = |events: &[CacheEvent]| first_request(Ok(Some(events)), &binding(), "t");
    assert!(matches!(read(&[event()]), Answer::Present(_)));
    assert!(matches!(read(&[event(), event()]), Answer::Unreadable(_)));
    let mut bad = event();
    bad.payload.clear();
    assert!(matches!(read(&[event(), bad]), Answer::Unreadable(_)));
    let mut foreign = event();
    foreign.owner_user_id = "other".into();
    assert!(matches!(read(&[foreign]), Answer::Unreadable(_)));
}
