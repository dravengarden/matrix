//! How the watches of the main Store look in the ledger.
use super::*;

fn left(terminal: Option<&str>, reminders: &str) -> PeerWatch {
    PeerWatch {
        sender: "a".into(),
        target: "b".into(),
        prompt: "p".into(),
        owner: Some("o".into()),
        kind: "submit".into(),
        started_at_ms: 7,
        generation: "last".into(),
        sender_created_at_ms: Some(1),
        target_created_at_ms: Some(2),
        terminal: terminal.map(Into::into),
        reminders: reminders.into(),
    }
}

#[test]
fn a_watch_moves_as_it_is() {
    let given = r#"[{"cmid":"session-notice:b:p:r2","kind":"idle","ids":[]}]"#;
    let (sender, open) = as_it_is(left(None, given)).unwrap();
    assert_eq!(sender, "a");
    let expected = Watch {
        target: "b".into(),
        prompt: "p".into(),
        owner: Some("o".into()),
        kind: "submit".into(),
        started_at_ms: 7,
        sender_born_ms: Some(1),
        target_born_ms: Some(2),
        work: work_id("a", "b", "p"),
        offered: false,
        result: None,
        reminders: Reminders {
            sent: 2,
            idle: true,
            standing: Vec::new(),
        },
    };
    assert_eq!(open, expected);
    // The result that a refused call was told, and why, was for the call only.
    for more in ["", r#","outcome":"refused","detail":"limit""#] {
        let ended = format!(r#"{{"kind":"notice","key":"b:p","text":"done"{more}}}"#);
        let (_, held) = as_it_is(left(Some(&ended), "[]")).unwrap();
        assert_eq!(held.result, Some(("done".into(), 7)));
        assert_eq!(held.reminders, Reminders::default());
    }
}

#[test]
fn a_watch_that_the_ledger_cannot_say_does_not_move() {
    let notice = |rest: &str| format!(r#"{{"kind":"notice","text":"done",{rest}}}"#);
    let member = r#"{"target":"b","prompt":"p","generation":"last"}"#;
    for (terminal, reminders, why) in [
        (
            Some(r#"{"kind":"discard"}"#.to_owned()),
            "[]",
            "it has ended",
        ),
        (
            Some(notice(r#""key":"b:p:restart""#)),
            "[]",
            "its notice has another ID",
        ),
        (
            Some(notice(
                r#""key":"b:p","batch_cmid":"session-notice:wave:1""#,
            )),
            "[]",
            "its notice has another ID",
        ),
        (
            Some(notice(&format!(
                r#""key":"b:p","batch_members":[{member}]"#
            ))),
            "[]",
            "its notice has another ID",
        ),
        (
            Some(notice(r#""key":"b:p","startup_failure_seq":3"#)),
            "[]",
            "a failed start waits",
        ),
        (
            Some(notice(r#""key":"b:p","later":1"#)),
            "[]",
            "unknown field",
        ),
        (
            None,
            r#"[{"cmid":"session-notice:b:p:r1","kind":"approval","ids":["x"]}]"#,
            "a reminder of another kind",
        ),
        (
            None,
            r#"[{"cmid":"session-notice:c:p:r1","kind":"idle","ids":[]}]"#,
            "a reminder with another ID",
        ),
    ] {
        let refused = as_it_is(left(terminal.as_deref(), reminders)).unwrap_err();
        assert!(format!("{refused:#}").contains(why), "{refused:#}");
    }
}
