//! Which session a row folds under in the sidebar.
//!
//! A child keeps the parent that created it until another session takes over
//! that parent's work; then it follows the work. This is presentation: creator
//! grants, delegation contracts and fork ancestry keep their own records.
//!
//! These rules read several sessions at once, so they are functions over a
//! view of them and keep no state.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    Delegation,
    Spawned,
}

/// Who created a session, from its stored records.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    pub parent: Option<String>,
    pub relation: Option<Relation>,
    /// The delegated task, when the parent planned one.
    pub task: Option<String>,
}

impl Origin {
    /// A delegation outranks the creator, and that the older spawn record.
    #[must_use]
    pub fn read(
        delegation: Option<&Value>,
        created_by: Option<&Value>,
        spawned_from: Option<&Value>,
    ) -> Self {
        let text = |value: &Value| {
            let text = value.as_str().filter(|text| !text.is_empty());
            text.map(str::to_owned)
        };
        if let Some(parent) = delegation.and_then(|record| text(&record["planner"])) {
            return Self {
                parent: Some(parent),
                relation: Some(Relation::Delegation),
                task: delegation.and_then(|record| text(&record["task_id"])),
            };
        }
        let parent = created_by
            .and_then(text)
            .or_else(|| spawned_from.and_then(text));
        Self {
            relation: parent.as_ref().map(|_| Relation::Spawned),
            parent,
            task: None,
        }
    }
}

/// One existing session, as the sidebar sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row<'a> {
    pub id: &'a str,
    pub owner: Option<&'a str>,
    /// The session that created it or that it was forked from.
    pub original_parent: Option<&'a str>,
    /// The session it folds under since its original parent was replaced.
    pub moved_to: Option<&'a str>,
    /// In Trash, or being deleted.
    pub hidden: bool,
    /// Has an ordinary row; never true for a hidden session.
    pub shown: bool,
    /// The owner moved it out of its parent.
    pub detached: bool,
    /// Its owner kept working in it after it was replaced.
    pub resumed: bool,
    pub created_at_ms: Option<i64>,
}

impl<'a> Row<'a> {
    fn parent(&self) -> Option<&'a str> {
        self.moved_to.or(self.original_parent)
    }
}

pub trait Rows<'a> {
    fn row(&self, id: &str) -> Option<Row<'a>>;
}

/// What is left of a purged session that had replaced another one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Purged {
    pub source: String,
    pub owner: Option<String>,
}

/// How far the handoff into a session got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handoff<'a> {
    /// Not accepted, or failed: the source still owns the work.
    Open,
    /// Accepted, or there never was one.
    Accepted,
    /// Cancelled before use: the work went back to `source`.
    Returned { source: &'a str },
}

impl<'a> Handoff<'a> {
    /// Read the delivery record in the context of session `id`. A record copied
    /// from another session says nothing about this one.
    #[must_use]
    pub fn read(id: &str, delivery: &'a Value) -> Self {
        if delivery["session_id"].as_str() != Some(id) {
            return Self::Accepted;
        }
        match delivery["state"].as_str() {
            Some("preparing" | "failed" | "unknown") => Self::Open,
            Some("cancelled") => delivery["returned"]["source_session_id"]
                .as_str()
                .map_or(Self::Accepted, |source| Self::Returned { source }),
            _ => Self::Accepted,
        }
    }
}

pub trait Handoffs<'a>: Rows<'a> {
    fn purged(&self, id: &str) -> Option<&'a Purged>;
    fn handoff(&self, id: &str) -> Handoff<'a>;
}

/// The replacements between sessions, from each source to what replaced it,
/// including sessions that no longer exist. Forks and copies replace nothing.
pub struct Continuations<'a, V> {
    view: &'a V,
    next: HashMap<&'a str, Vec<&'a str>>,
}

impl<'a, V: Handoffs<'a>> Continuations<'a, V> {
    /// Each list holds `(session, source)`. A session's own mark wins over what
    /// was kept when it was purged, and that over a stored mark, so that a
    /// cancelled handoff never attracts its former source's children.
    pub fn new(
        view: &'a V,
        live: impl Iterator<Item = (&'a str, &'a str)>,
        purged: impl Iterator<Item = (&'a str, &'a str)>,
        stored: impl Iterator<Item = (&'a str, &'a str)>,
    ) -> Self {
        let mut next: HashMap<&str, Vec<&str>> = HashMap::new();
        let purged = purged.filter(|(id, _)| view.row(id).is_none());
        let stored = stored.filter(|(id, _)| view.row(id).is_none() && view.purged(id).is_none());
        for (id, source) in live.chain(purged).chain(stored) {
            next.entry(source).or_default().push(id);
        }
        Self { view, next }
    }

    /// What replaced `source`, the newest first.
    fn established(&self, source: &str) -> Vec<&'a str> {
        let mut next = self.next.get(source).cloned().unwrap_or_default();
        next.retain(|id| self.view.handoff(id) != Handoff::Open);
        next.sort_unstable_by_key(|id| {
            let created = self.view.row(id).and_then(|row| row.created_at_ms);
            Reverse((created, *id))
        });
        next
    }

    /// The live session that took over the work of `source`: its newest
    /// established continuation of the same owner, followed through retired,
    /// purged and again replaced hops. A hop its owner keeps working in ends
    /// the walk.
    fn successor(
        &self,
        source: &str,
        owner: Option<&str>,
        seen: &mut HashSet<String>,
    ) -> Option<&'a str> {
        if !seen.insert(source.to_owned()) {
            return None;
        }
        self.established(source).into_iter().find_map(|id| {
            if let Some(hop) = self.view.row(id) {
                if hop.owner != owner {
                    return None;
                }
                if hop.shown {
                    return (!hop.resumed)
                        .then(|| self.successor(id, owner, seen))
                        .flatten()
                        .or(Some(id));
                }
            } else if self
                .view
                .purged(id)
                .is_some_and(|edge| edge.owner.as_deref() != owner)
            {
                return None;
            }
            self.successor(id, owner, seen)
        })
    }

    /// Where a live session's outstanding work belongs now, or `None` while it
    /// still owns it. An unused destination whose handoff was cancelled gives
    /// its work back to the original.
    #[must_use]
    pub fn taken_over_by(&self, row: Row<'a>) -> Option<&'a str> {
        if row.hidden || row.resumed {
            return None;
        }
        let mut seen = HashSet::new();
        if let Some(next) = self.successor(row.id, row.owner, &mut seen) {
            return Some(next);
        }
        let Handoff::Returned { source } = self.view.handoff(row.id) else {
            return None;
        };
        let original = self.view.row(source)?;
        if original.owner != row.owner {
            return None;
        }
        if original.shown {
            return Some(source);
        }
        self.successor(source, row.owner, &mut seen)
    }

    /// The first live session on the way from `source` to the one that has its
    /// work, as if none of `gone` were there any more. Each session on the way
    /// passes on what it still has, so that it reaches the last one. Whether
    /// `source` itself is in the Trash makes no difference.
    #[must_use]
    pub fn next_hop(&self, source: Row<'a>, gone: &[String]) -> Option<&'a str> {
        if source.resumed {
            return None;
        }
        let mut seen = HashSet::new();
        if let Some(next) = self.hop(source.id, source.owner, gone, &mut seen) {
            return Some(next);
        }
        let Handoff::Returned { source: original } = self.view.handoff(source.id) else {
            return None;
        };
        let row = self.view.row(original)?;
        if row.owner != source.owner {
            return None;
        }
        if row.shown && !gone.contains(&original.to_owned()) {
            return Some(original);
        }
        self.hop(original, source.owner, gone, &mut seen)
    }

    /// Like [`Self::successor`], but it stops at the first live session.
    fn hop(
        &self,
        source: &str,
        owner: Option<&str>,
        gone: &[String],
        seen: &mut HashSet<String>,
    ) -> Option<&'a str> {
        if !seen.insert(source.to_owned()) {
            return None;
        }
        self.established(source).into_iter().find_map(|id| {
            let hop = self.view.row(id);
            let its = hop.map(|row| row.owner);
            let its = its.or_else(|| self.view.purged(id).map(|edge| edge.owner.as_deref()));
            if its.is_some_and(|its| its != owner) {
                return None;
            }
            if hop.is_some_and(|row| row.shown) && !gone.iter().any(|gone| gone == id) {
                return Some(id);
            }
            self.hop(id, owner, gone, seen)
        })
    }

    /// The session a child follows instead of its original parent. A live
    /// parent keeps its children until another session took over its work;
    /// then, or once it is hidden, they follow the work.
    #[must_use]
    pub fn resolve(&self, child: Row<'a>) -> Option<&'a str> {
        if !child.shown || child.detached {
            return None;
        }
        let original = child.original_parent?;
        // The child may itself be the continuation; never its own parent.
        let not_itself = |next: &&str| *next != child.id;
        if let Some(parent) = self.view.row(original) {
            if parent.owner != child.owner {
                return None;
            }
            if !parent.hidden {
                return self.taken_over_by(parent).filter(not_itself);
            }
        } else if self
            .view
            .purged(original)
            .is_some_and(|edge| edge.owner.as_deref() != child.owner)
        {
            return None;
        }
        self.successor(original, child.owner, &mut HashSet::new())
            .filter(not_itself)
    }
}

/// Walk the shown ancestors, nearest first, and return the root. A missing,
/// hidden or differently owned ancestor ends the walk. A detached row is a new
/// root, not a link to its former parent; its own descendants still fold under
/// it. A cycle never folds.
pub fn walk<'a>(
    rows: &impl Rows<'a>,
    child: Row<'a>,
    mut visit: impl FnMut(Row<'a>),
) -> Option<&'a str> {
    if !child.shown || child.detached {
        return None;
    }
    let mut next = child.parent();
    let mut seen = HashSet::from([child.id]);
    let mut root = None;
    while let Some(parent) = next.and_then(|id| rows.row(id)) {
        if parent.owner != child.owner || !parent.shown {
            break;
        }
        if !seen.insert(parent.id) {
            return None;
        }
        visit(parent);
        root = Some(parent.id);
        if parent.detached {
            break;
        }
        next = parent.parent();
    }
    root
}

/// Whether `later` took over from `earlier` through one or more replacements.
/// `source_of` names what a session replaced. Owners are the caller's check.
pub fn continues<'a>(
    source_of: impl Fn(&str) -> Option<&'a str>,
    later: &'a str,
    earlier: &str,
) -> bool {
    let mut seen = HashSet::new();
    let mut id = later;
    while seen.insert(id) {
        match source_of(id) {
            Some(source) if source == earlier => return true,
            Some(source) => id = source,
            None => return false,
        }
    }
    false
}

/// The roots whose folded rows may read differently: the old and new root of
/// every row that moved, and of each row in `touched` even when it stayed.
#[must_use]
pub fn affected_roots<'a>(
    before: &'a HashMap<String, String>,
    after: &'a HashMap<String, String>,
    touched: &HashSet<&str>,
) -> HashSet<&'a str> {
    let mut roots = HashSet::new();
    for id in before.keys().chain(after.keys()) {
        let (old, new) = (before.get(id), after.get(id));
        if old != new || touched.contains(id.as_str()) {
            roots.extend(old.into_iter().chain(new).map(String::as_str));
        }
    }
    roots
}
