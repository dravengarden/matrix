use super::*;
use crate::session_binding::{Binding, Release};
use crate::session_details::{Row as Fields, TABLES};
use crate::store::session_state::Origins;
use serde_json::{Value, json};

#[path = "census_tests.rs"]
mod census;

fn fields(value: Value) -> Fields {
    match value {
        Value::Object(map) => map,
        _ => panic!("expected row"),
    }
}

fn history_rows() -> Vec<Vec<Fields>> {
    let mut rows = vec![Vec::new(); TABLES.len()];
    for (table, slot) in TABLES.iter().zip(&mut rows) {
        if *table == AGENTS {
            *slot = vec![
                fields(json!({"agent_no":1, "state":"retired"})),
                fields(json!({"agent_no":2, "state":"retired"})),
                fields(json!({"agent_no":3, "state":"active"})),
            ];
        }
        if *table == SEGMENTS {
            *slot = vec![
                fields(json!({"start_seq":6,"agent_no":3})),
                fields(json!({"start_seq":0,"agent_no":1})),
                fields(json!({"start_seq":3,"agent_no":2})),
            ];
        }
    }
    rows
}

fn fixture(id: &str, side: Side, activity: i64) -> Snapshot {
    let subject = Subject {
        session: id.to_owned(),
        incarnation: 100,
        owner_generation: 7,
        origins: Origins {
            main: Some(11),
            home: Some(12),
        },
    };
    let key = Id::from(&subject);
    Snapshot {
        anchor: Anchor {
            id: key.clone(),
            archived: false,
            parent: None,
        },
        version: Version {
            subject,
            side,
            approvals: BTreeMap::from([("approve".into(), 5)]),
            revision: 9,
            position: 17,
            cursor: 7,
        },
        details: Details {
            frozen: BTreeMap::from([
                ("id", json!(id)),
                ("owner_user_id", json!("viewer")),
                ("created_at_ms", json!(100)),
            ]),
            columns: BTreeMap::new(),
            observed: BTreeMap::new(),
            settings: BTreeMap::new(),
            rows: history_rows(),
        },
        stored: Stored {
            revision: 9,
            binding: Binding {
                agent_no: 3,
                release: Release {
                    version: None,
                    digest: None,
                    behavior: None,
                },
                auth_generation: None,
                execution: None,
                cwd: "current".into(),
                native_id: None,
                colocated_failure: None,
                colocated_request: None,
                cleared_natives: None,
                reload_rollback: None,
                auth_recovery: None,
                update_when_idle: None,
                mcp: None,
            },
        },
        queue: Some(Queue {
            position: 17,
            title: format!("actor {id}"),
            status: "ready".into(),
            draft: Some("kept".into()),
            pending: vec!["one".into()],
            activity,
        }),
        permissions: Some(vec![Approval {
            id: "approve".into(),
            revision: 5,
        }]),
        notices: ["z", "a"]
            .map(|id| Notice {
                id: id.into(),
                position: 17,
                body: "fresh".into(),
            })
            .into(),
        review: Ok(None),
        events: (1..=7)
            .map(|seq| Event {
                id: key.clone(),
                seq,
                envelope: Some(format!("event {seq}")),
            })
            .collect(),
    }
}

fn input(data: &Snapshot) -> Candidate<'_> {
    Candidate {
        expected: &data.version,
        location: match data.version.side {
            Side::Main => Location::Main(data),
            Side::Home => Location::Home(data),
        },
    }
}

fn read(data: &Snapshot) -> Page {
    let batch = Batch::prepare("viewer", &[input(data)], 0, 1).unwrap();
    let current = batch.versions.clone();
    batch.publish(&current).unwrap()
}

#[test]
fn state_reader_poison_and_pagination() {
    let first = fixture("a", Side::Home, 20);
    let second = fixture("b", Side::Main, 20);
    let last = fixture("c", Side::Home, 1);
    let held = fixture("d", Side::Home, 99);
    let inputs = [
        input(&last),
        Candidate {
            expected: &held.version,
            location: Location::Held("moving".into()),
        },
        input(&second),
        input(&first),
    ];
    let prepare = |offset| Batch::prepare("viewer", &inputs, offset, 1).unwrap();
    let current = prepare(0).versions;
    let page = prepare(0).publish(&current).unwrap();
    assert_eq!(page.unavailable[&held.anchor.id], "moving");
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].queue, first.queue.clone().unwrap());
    assert_eq!(page.rows[0].permissions, first.permissions.clone().unwrap());
    assert_eq!(page.rows[0].cwd, "current");
    for (offset, data) in [(1, &second), (2, &last)] {
        assert_eq!(
            prepare(offset).publish(&current).unwrap().rows[0].anchor,
            data.anchor
        );
    }
    let mut stale = fixture("a", Side::Main, 999);
    let queue = stale.queue.as_mut().unwrap();
    queue.title = "recent edit".into();
    queue.status = "running".into();
    let poisoned = Candidate {
        expected: &first.version,
        location: Location::Main(&stale),
    };
    let page = Batch::prepare("viewer", &[poisoned, input(&second)], 0, 5)
        .unwrap()
        .page;
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].anchor, second.anchor);
    assert!(page.unavailable.contains_key(&first.anchor.id));
    let mut drift = current.clone();
    drift.get_mut(&last.anchor.id).unwrap().position += 1;
    assert!(prepare(0).publish(&drift).is_err());
    assert!(Batch::prepare("viewer", &[input(&first), input(&first)], 0, 2).is_err());
    assert!(input(&first).checked("other").is_err());
    for fault in 0..8 {
        let mut bad = first.clone();
        match fault {
            0 => bad.stored.revision -= 1,
            1 => bad.anchor.id.incarnation += 1,
            2 => bad.permissions.as_mut().unwrap()[0].revision -= 1,
            3 => bad.permissions = None,
            4 => bad.version.subject.origins.home = Some(99),
            5 => bad.permissions = Some(Vec::new()),
            6 => bad.queue.as_mut().unwrap().position -= 1,
            _ => bad.version.subject.owner_generation += 1,
        }
        let candidate = Candidate {
            expected: &first.version,
            location: Location::Home(&bad),
        };
        assert!(
            candidate.checked("viewer").and_then(Snapshot::row).is_err(),
            "{fault}"
        );
    }
}

#[test]
fn state_eval_segments_before_checkpoint() {
    let mut parent = fixture("parent", Side::Home, 1);
    parent.anchor.archived = true;
    let mut child = fixture("child", Side::Main, 2);
    child.anchor.parent = Some(parent.anchor.id.clone());
    for data in [&parent, &child] {
        let candidate = input(data);
        let checked = candidate.checked("viewer").unwrap();
        assert_eq!(checked.creation("absent").unwrap(), None);
        assert_eq!(
            checked.creation(&data.anchor.id.session).unwrap(),
            Some(100)
        );
        assert_eq!(
            checked.segments(&data.anchor.id.session, 5).unwrap(),
            [(0, 1), (3, 2)]
        );
        let window = checked.window(0, 7, &[1, 2, 3, 4, 5, 6, 7]).unwrap();
        assert_eq!(
            window.events.iter().map(|e| e.agent).collect::<Vec<_>>(),
            [1, 1, 2, 2, 2, 3, 3]
        );
        assert_eq!(window.events[2].body, "event 3");
        assert_eq!(window.proposed_checkpoint(&data.version).unwrap(), 7);
        let mut changed = data.version.clone();
        changed.subject.owner_generation += 1;
        assert!(window.proposed_checkpoint(&changed).is_err());
        assert_eq!(window.anchor, &data.anchor);
        for action in [Removal::Clear, Removal::Purge] {
            assert!(before_removal(action, &data.version, Evals::Unavailable).is_err());
        }
        before_removal(Removal::Clear, &data.version, Evals::Sealed(&data.version)).unwrap();
        before_removal(Removal::Purge, &data.version, Evals::Disabled).unwrap();
    }
    assert!(
        before_removal(
            Removal::Purge,
            &parent.version,
            Evals::Sealed(&child.version)
        )
        .is_err()
    );
    for fault in 0..6 {
        let mut bad = parent.clone();
        let index = |table| TABLES.iter().position(|t| *t == table).unwrap();
        match fault {
            0 => bad.events[2].envelope = None,
            1 => bad.details.rows[index(SEGMENTS)].clear(),
            2 => {
                bad.details.rows[index(AGENTS)].remove(1);
            }
            3 => bad.events[1].id = child.anchor.id.clone(),
            4 => {
                bad.events.remove(3);
            }
            _ => {
                bad.details.rows[index(SEGMENTS)].push(fields(json!({"start_seq":3,"agent_no":3})));
            }
        }
        let expected = [
            "missing envelope",
            "missing segment",
            "missing agent",
            "event mismatch",
            "event mismatch",
            "ambiguous segment",
        ][fault];
        let result = bad.window(0, 7, &[1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(result.expect_err(expected).to_string(), expected);
    }
    let resumed = parent.window(2, 6, &[3, 4, 5, 6]).unwrap();
    assert_eq!(resumed.events[0].agent, 2);
    assert_eq!(resumed.events[3].agent, 3);
    assert!(parent.window(0, 7, &[1, 2, 4, 5, 6, 7]).is_err());
    assert!(parent.window(0, 7, &[1, 2]).is_err());
    assert!(parent.window(7, 8, &[8]).is_err());
    assert_eq!(read(&child).rows[0].anchor.parent, Some(parent.anchor.id));
}

#[test]
fn state_review_failure_is_local() {
    let mut data = fixture("a", Side::Home, 10);
    data.review = Err("review unavailable".into());
    let first = read(&data);
    let row = &first.rows[0];
    assert!(row.review.is_err());
    assert_eq!(
        row.notices
            .iter()
            .map(|n| n.id.as_str())
            .collect::<Vec<_>>(),
        ["a", "z"]
    );
    assert_eq!(row.position, 17);
    data.notices.reverse();
    assert_eq!(read(&data), first);
    let before = data.version.clone();
    data.version.position += 1;
    let late = read(&data);
    assert_eq!(
        late.unavailable.get(&data.anchor.id).map(String::as_str),
        Some("queue lag")
    );
    data.queue = None;
    let lagged = read(&data);
    assert_eq!(lagged.unavailable[&data.anchor.id], "queue unavailable");
    assert!(lagged.rows.is_empty());
    let old = fixture("a", Side::Home, 99);
    assert_eq!(old.version, before);
    let stale = Candidate {
        expected: &data.version,
        location: Location::Home(&old),
    };
    assert!(stale.checked("viewer").is_err());
    data.queue = Some(Queue {
        pending: Vec::new(),
        position: data.version.position,
        ..old.queue.unwrap()
    });
    let repaired = read(&data);
    assert!(repaired.rows[0].queue.pending.is_empty());
    assert_eq!(repaired.rows[0].notices, row.notices);
}
