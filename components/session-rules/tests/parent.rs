use std::collections::{HashMap, HashSet};

use matrix_session_rules::parent::*;
use proptest::prelude::*;
use serde_json::{Value, json};

#[derive(Debug, Clone, Default)]
struct Session {
    id: String,
    owner: Option<String>,
    created_by: Option<String>,
    replaced: Option<String>,
    moved_to: Option<String>,
    hidden: bool,
    detached: bool,
    resumed: bool,
    created_at_ms: Option<i64>,
}

#[derive(Default)]
struct Family {
    sessions: HashMap<String, Session>,
    purged: HashMap<String, Purged>,
    deliveries: HashMap<String, Value>,
}

impl<'a> Rows<'a> for &'a Family {
    fn row(&self, id: &str) -> Option<Row<'a>> {
        let session = self.sessions.get(id)?;
        Some(Row {
            id: &session.id,
            owner: session.owner.as_deref(),
            original_parent: session.created_by.as_deref(),
            moved_to: session.moved_to.as_deref(),
            hidden: session.hidden,
            shown: !session.hidden,
            detached: session.detached,
            resumed: session.resumed,
            created_at_ms: session.created_at_ms,
        })
    }
}

impl<'a> Handoffs<'a> for &'a Family {
    fn purged(&self, id: &str) -> Option<&'a Purged> {
        self.purged.get(id)
    }

    fn handoff(&self, id: &str) -> Handoff<'a> {
        let delivery = self.deliveries.get(id);
        delivery.map_or(Handoff::Accepted, |delivery| Handoff::read(id, delivery))
    }
}

impl Family {
    fn add(&mut self, id: &str, change: impl FnOnce(&mut Session)) {
        let mut session = Session {
            id: id.into(),
            ..Session::default()
        };
        change(&mut session);
        self.sessions.insert(id.into(), session);
    }

    fn change(&mut self, id: &str, change: impl FnOnce(&mut Session)) {
        change(self.sessions.get_mut(id).unwrap());
    }

    fn resolve(&self, child: &str) -> Option<String> {
        let view = &self;
        let child = view.row(child).unwrap();
        continuations(view).resolve(child).map(str::to_owned)
    }

    fn taken_over_by(&self, id: &str) -> Option<String> {
        let view = &self;
        let row = view.row(id).unwrap();
        continuations(view).taken_over_by(row).map(str::to_owned)
    }
}

impl Family {
    fn next_hop(&self, id: &str, gone: &[&str]) -> Option<String> {
        let view = &self;
        let row = view.row(id).unwrap();
        let gone: Vec<_> = gone.iter().map(|id| (*id).to_owned()).collect();
        let next = continuations(view).next_hop(row, &gone);
        next.map(str::to_owned)
    }
}

fn chain(raw: &[(usize, u8)]) -> Family {
    let mut family = Family::default();
    for (n, (source, kind)) in raw.iter().enumerate() {
        let id = format!("s{n}");
        family.add(&id, |s| {
            s.replaced = (n > 0 && *kind != 0).then(|| format!("s{}", source % n));
            s.hidden = *kind == 1;
            s.resumed = *kind == 2;
            s.created_at_ms = i64::try_from(n).ok();
        });
        if *kind == 3 {
            let open = delivery(&id, "preparing");
            family.deliveries.insert(id, open);
        }
    }
    family
}

proptest! {
    /// Notices go from hop to hop. They end where the Hub sees the work, and pass by
    /// a session that is to be purged as by one in the Trash.
    #[test]
    fn each_hop_leads_to_the_session_that_has_the_work(
        raw in proptest::collection::vec((0..8_usize, 0..8_u8), 1..8),
        gone in 0..8_usize,
    ) {
        let mut family = chain(&raw);
        let ids: Vec<_> = family.sessions.keys().cloned().collect();
        for id in ids.iter().filter(|id| !family.sessions[*id].hidden) {
            let mut at = id.clone();
            while let Some(next) = family.next_hop(&at, &[]) {
                at = next;
            }
            let last = family.taken_over_by(id).unwrap_or_else(|| id.clone());
            prop_assert_eq!(at, last);
        }
        let gone = format!("s{}", gone % raw.len());
        let next = |family: &Family, gone: &[&str]| -> Vec<_> {
            ids.iter().map(|id| family.next_hop(id, gone)).collect()
        };
        let without = next(&family, &[&gone]);
        family.change(&gone, |s| s.hidden = true);
        prop_assert_eq!(without, next(&family, &[]));
    }
}

fn continuations<'a>(view: &'a &'a Family) -> Continuations<'a, &'a Family> {
    let live = view
        .sessions
        .iter()
        .filter_map(|(id, session)| Some((id.as_str(), session.replaced.as_deref()?)));
    let purged = view
        .purged
        .iter()
        .map(|(id, edge)| (id.as_str(), edge.source.as_str()));
    Continuations::new(view, live, purged, std::iter::empty())
}

/// `parent` with a `child`, replaced by `next`.
fn replaced() -> Family {
    let mut family = Family::default();
    family.add("parent", |_| {});
    family.add("child", |s| s.created_by = Some("parent".into()));
    family.add("next", |s| {
        s.replaced = Some("parent".into());
        s.created_at_ms = Some(1);
    });
    family
}

fn delivery(id: &str, state: &str) -> Value {
    json!({
        "session_id": id, "state": state,
        "returned": { "source_session_id": "parent" },
    })
}

#[test]
fn a_delegation_outranks_the_creator_and_the_spawn_record() {
    let delegation = json!({ "planner": "planner", "task_id": "task" });
    let (creator, spawner, empty) = (json!("creator"), json!("spawner"), json!(""));
    let read = |delegation, creator, spawner| {
        let origin = Origin::read(delegation, creator, spawner);
        (origin.parent, origin.relation, origin.task)
    };
    assert_eq!(
        read(Some(&delegation), Some(&creator), Some(&spawner)),
        (
            Some("planner".into()),
            Some(Relation::Delegation),
            Some("task".into())
        )
    );
    let spawned = |id: &str| (Some(id.to_owned()), Some(Relation::Spawned), None);
    assert_eq!(
        read(None, Some(&creator), Some(&spawner)),
        spawned("creator")
    );
    assert_eq!(read(None, Some(&empty), Some(&spawner)), spawned("spawner"));
    assert_eq!(read(None, None, None), (None, None, None));
}

#[test]
fn children_follow_the_work_once_a_handoff_is_accepted() {
    let mut family = replaced();
    assert_eq!(family.resolve("child").as_deref(), Some("next"));
    for state in ["preparing", "failed", "unknown"] {
        family
            .deliveries
            .insert("next".into(), delivery("next", state));
        assert_eq!(family.resolve("child"), None, "{state}");
    }
    let copied = delivery("elsewhere", "failed");
    family.deliveries.insert("next".into(), copied);
    assert_eq!(family.resolve("child").as_deref(), Some("next"));
}

#[test]
fn a_parent_its_owner_resumed_keeps_its_children() {
    let mut family = replaced();
    family.change("parent", |s| s.resumed = true);
    assert_eq!(family.resolve("child"), None);
    family.change("parent", |s| s.hidden = true);
    assert_eq!(family.resolve("child").as_deref(), Some("next"));
}

#[test]
fn the_newest_continuation_wins_and_retired_or_purged_hops_are_followed() {
    let mut family = replaced();
    family.add("newer", |s| {
        s.replaced = Some("parent".into());
        s.created_at_ms = Some(2);
    });
    assert_eq!(family.resolve("child").as_deref(), Some("newer"));
    family.change("newer", |s| s.hidden = true);
    assert_eq!(family.resolve("child").as_deref(), Some("next"));

    family.sessions.remove("next");
    let edge = |owner: Option<&str>| Purged {
        source: "parent".into(),
        owner: owner.map(Into::into),
    };
    family.purged.insert("next".into(), edge(None));
    family.add("last", |s| s.replaced = Some("next".into()));
    assert_eq!(family.resolve("child").as_deref(), Some("last"));
    family.purged.insert("next".into(), edge(Some("other")));
    assert_eq!(family.resolve("child"), None);
}

#[test]
fn a_cancelled_handoff_gives_its_work_back() {
    let mut family = replaced();
    family.change("next", |s| s.replaced = None);
    family
        .deliveries
        .insert("next".into(), delivery("next", "cancelled"));
    assert_eq!(family.taken_over_by("next").as_deref(), Some("parent"));
    family.change("parent", |s| s.owner = Some("other".into()));
    assert_eq!(family.taken_over_by("next"), None);
}

#[test]
fn a_mark_of_a_live_session_wins_over_a_stored_one() {
    let mut family = replaced();
    family.change("next", |s| s.replaced = None);
    let view = &&family;
    let none = std::iter::empty::<(&str, &str)>;
    let stored = [("next", "parent")].into_iter();
    let continuations = Continuations::new(view, none(), none(), stored);
    assert_eq!(continuations.resolve(view.row("child").unwrap()), None);
}

fn root(family: &Family, id: &str) -> Option<String> {
    walk(&family, (&family).row(id).unwrap(), |_| {}).map(str::to_owned)
}

#[test]
fn a_detached_row_is_a_root_of_its_own() {
    let mut family = Family::default();
    family.add("top", |_| {});
    family.add("middle", |s| s.created_by = Some("top".into()));
    family.add("leaf", |s| s.created_by = Some("middle".into()));
    assert_eq!(root(&family, "leaf").as_deref(), Some("top"));
    family.change("middle", |s| s.detached = true);
    assert_eq!(root(&family, "leaf").as_deref(), Some("middle"));
    assert_eq!(root(&family, "middle"), None);
    family.change("middle", |s| s.hidden = true);
    assert_eq!(root(&family, "leaf"), None);
}

#[test]
fn a_moved_or_touched_row_refreshes_its_roots() {
    let roots = |pairs: &[(&str, &str)]| -> HashMap<String, String> {
        let owned = pairs
            .iter()
            .map(|(id, root)| ((*id).into(), (*root).into()));
        owned.collect()
    };
    let before = roots(&[("a", "one"), ("b", "two"), ("c", "three")]);
    let after = roots(&[("a", "four"), ("b", "two"), ("c", "three")]);
    let affected = affected_roots(&before, &after, &HashSet::from(["b"]));
    assert_eq!(affected, HashSet::from(["one", "four", "two"]));
}

fn id() -> impl Strategy<Value = String> {
    (0..6usize).prop_map(|index| format!("s{index}"))
}

fn session() -> impl Strategy<Value = Session> {
    (
        (id(), any::<bool>()),
        proptest::option::of(id()),
        proptest::option::of(id()),
        proptest::option::of(id()),
        any::<[bool; 3]>(),
        proptest::option::of(0..3i64),
    )
        .prop_map(
            |((id, other), created_by, replaced, moved_to, flags, created_at_ms)| Session {
                id,
                owner: other.then(|| "other".into()),
                created_by,
                replaced,
                moved_to,
                hidden: flags[0],
                detached: flags[1],
                resumed: flags[2],
                created_at_ms,
            },
        )
}

proptest! {
    /// Any links, cycles included: every walk ends, nothing becomes its own
    /// parent, and a child only ever moves to a shown session of its owner.
    #[test]
    fn a_child_never_follows_itself_a_hidden_row_or_another_owner(
        sessions in proptest::collection::vec(session(), 0..8),
    ) {
        let mut family = Family::default();
        for session in sessions {
            family.sessions.insert(session.id.clone(), session);
        }
        for (id, child) in &family.sessions {
            let followed = [family.resolve(id), root(&family, id)];
            for parent in followed.into_iter().flatten() {
                prop_assert_ne!(&parent, id);
                let parent = &family.sessions[&parent];
                prop_assert_eq!(&parent.owner, &child.owner);
                prop_assert!(!parent.hidden);
            }
            let source_of = |id: &str| family.sessions.get(id)?.replaced.as_deref();
            let direct = child.replaced.as_deref();
            if let Some(source) = direct {
                prop_assert!(continues(source_of, id, source));
            } else {
                prop_assert!(!continues(source_of, id, "s0"));
            }
        }
    }
}
