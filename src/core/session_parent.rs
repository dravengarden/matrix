//! Presentation-only parent and detach state for the ordinary Sessions sidebar.
//! The persisted delegation contracts, creator grants and fork ancestry remain
//! the authorities for their own (non-presentation) operations.

mod restore;
pub(super) use restore::RestoredMarks;

use super::{Hub, Session, SessionMeta, SessionOrigin, settings_keys};
use crate::matrix_session_rules::parent::{
    self, Continuations, Handoff, Handoffs, Origin, Purged, Relation, Row, Rows,
};
use crate::model::SessionParentRelation;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Re-derive the first visible row on every exit, including cancellation
/// after a durable insert. A failed registration has no row to publish.
#[must_use]
pub struct SessionPublication {
    hub: Hub,
    id: String,
}

impl Hub {
    fn sidebar_sessions(&self) -> parking_lot::MutexGuard<'_, HashMap<String, Session>> {
        self.inner.sessions.lock()
    }

    pub fn defer_session_publication(&self, id: &str) -> Option<SessionPublication> {
        let sessions = self.sidebar_sessions();
        if sessions.contains_key(id) || !self.inner.tx.creating.lock().insert(id.to_owned()) {
            return None;
        }
        Some(SessionPublication {
            hub: self.clone(),
            id: id.to_owned(),
        })
    }
}

impl Drop for SessionPublication {
    fn drop(&mut self) {
        let sessions = self.hub.sidebar_sessions();
        self.hub.inner.tx.creating.lock().remove(&self.id);
        self.hub.broadcast_session_locked(&sessions, &self.id);
    }
}

/// What a row shows of its stored creator and detach records.
struct ParentProjection {
    origin: Origin,
    detached: bool,
}

impl ParentProjection {
    fn from_settings(id: &str, settings: &HashMap<String, Value>) -> Self {
        let setting = |prefix| settings.get(&format!("{prefix}{id}"));
        Self {
            origin: Origin::read(
                setting(settings_keys::DELEGATION_TASK_PREFIX),
                setting(settings_keys::SESSION_CREATED_BY_PREFIX),
                setting(settings_keys::SESSION_SPAWNED_FROM_PREFIX),
            ),
            detached: setting(settings_keys::SESSION_SIDEBAR_DETACHED_PREFIX)
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }

    fn relation(&self) -> Option<SessionParentRelation> {
        self.origin.relation.map(|relation| match relation {
            Relation::Delegation => SessionParentRelation::Delegation,
            Relation::Spawned => SessionParentRelation::Spawned,
        })
    }

    fn differs_from(&self, meta: &SessionMeta) -> bool {
        self.origin.parent != meta.parent_session_id
            || self.relation() != meta.parent_relation
            || self.origin.task != meta.delegation_task_id
            || self.detached != meta.sidebar_detached
    }

    fn apply(self, meta: &mut SessionMeta) {
        meta.parent_relation = self.relation();
        meta.parent_session_id = self.origin.parent;
        meta.delegation_task_id = self.origin.task;
        meta.sidebar_detached = self.detached;
    }
}

fn hidden(meta: &SessionMeta) -> bool {
    meta.closing || meta.trashed_at_ms.is_some()
}

fn eligible(meta: &SessionMeta) -> bool {
    !hidden(meta)
        && !meta.is_orchestrated_child()
        && meta
            .execution_binding
            .as_ref()
            .is_none_or(|binding| binding.managed().is_none() && binding.automation_run().is_none())
        // Trigger runs belong to the separate Triggers tree, including legacy
        // external-intake rows without a structured trigger projection.
        && (meta.system
            || (meta.trigger.is_none()
                && !(meta.origin == SessionOrigin::Api && meta.title.starts_with("[External Intake:"))))
}

fn sidebar_key(id: &str) -> String {
    format!("{}{id}", settings_keys::SESSION_SIDEBAR_DETACHED_PREFIX)
}

fn can_attach(sessions: &HashMap<String, Session>, id: &str, parent: &str) -> bool {
    let Some(child) = sessions.get(id).map(|s| &s.meta) else {
        return false;
    };
    if !eligible(child)
        || child.owner_user_id.is_none()
        || child.parent_session_id.is_some()
        || child.forked_from.is_some()
        || child.sidebar_parent_id.as_deref().is_some_and(|old| {
            old != parent && sessions.get(old).is_some_and(|s| eligible(&s.meta))
        })
    {
        return false;
    }
    let Some(target) = sessions.get(parent).map(|s| &s.meta) else {
        return false;
    };
    if !eligible(target) || target.owner_user_id != child.owner_user_id {
        return false;
    }
    // Follow even temporarily hidden/detached ancestors so restoring one
    // cannot close a cycle through the new display edge.
    let mut seen = HashSet::from([id]);
    let mut current = Some(parent);
    while let Some(next) = current {
        if !seen.insert(next) {
            return false;
        }
        let Some(row) = sessions.get(next).map(|s| &s.meta) else {
            break;
        };
        current = row
            .sidebar_parent_id
            .as_deref()
            .or(row.parent_session_id.as_deref())
            .or(row.forked_from.as_deref());
    }
    true
}

/// A session as the parent rules see it. `visible` hides rows from one reader.
fn sidebar_row<'a>(meta: &'a SessionMeta, visible: &impl Fn(&SessionMeta) -> bool) -> Row<'a> {
    Row {
        id: &meta.id,
        owner: meta.owner_user_id.as_deref(),
        original_parent: meta
            .parent_session_id
            .as_deref()
            .or(meta.forked_from.as_deref()),
        // A manually filed root has no original edge. Keep it outside
        // operational walks (Trash membership and peer inputs).
        moved_to: meta
            .sidebar_parent_id
            .as_deref()
            .filter(|_| meta.parent_session_id.is_some() || meta.forked_from.is_some()),
        hidden: hidden(meta),
        shown: eligible(meta) && visible(meta),
        detached: meta.sidebar_detached,
        resumed: meta.handoff_resumed,
        created_at_ms: meta.created_at_ms,
    }
}

struct SidebarRows<'a, 'v, F> {
    sessions: &'a HashMap<String, Session>,
    visible: &'v F,
}

impl<'a, F: Fn(&SessionMeta) -> bool> Rows<'a> for SidebarRows<'a, '_, F> {
    fn row(&self, id: &str) -> Option<Row<'a>> {
        let session = self.sessions.get(id)?;
        Some(sidebar_row(&session.meta, self.visible))
    }
}

/// The sessions with what their handoffs left in settings and in memory.
struct SidebarHandoffs<'a> {
    sessions: &'a HashMap<String, Session>,
    settings: &'a HashMap<String, Value>,
    purged: &'a HashMap<String, Purged>,
}

impl<'a> Rows<'a> for SidebarHandoffs<'a> {
    fn row(&self, id: &str) -> Option<Row<'a>> {
        let session = self.sessions.get(id)?;
        Some(sidebar_row(&session.meta, &|_| true))
    }
}

impl<'a> Handoffs<'a> for SidebarHandoffs<'a> {
    fn purged(&self, id: &str) -> Option<&'a Purged> {
        self.purged.get(id)
    }

    fn handoff(&self, id: &str) -> Handoff<'a> {
        self.settings
            .get(&crate::session_context::key(id))
            .map_or(Handoff::Accepted, |context| {
                Handoff::read(id, &context["delivery"])
            })
    }
}

impl<'a> SidebarHandoffs<'a> {
    fn continuations(&'a self) -> Continuations<'a, Self> {
        let live = self.sessions.iter().filter_map(|(id, session)| {
            Some((id.as_str(), session.meta.continued_from.as_deref()?))
        });
        let purged = self
            .purged
            .iter()
            .map(|(id, edge)| (id.as_str(), edge.source.as_str()));
        let stored = self.settings.iter().filter_map(|(key, value)| {
            let id = key.strip_prefix(settings_keys::SESSION_CONTINUED_FROM_PREFIX)?;
            Some((id, value.as_str()?))
        });
        Continuations::new(self, live, purged, stored)
    }
}

impl Hub {
    /// For each of these sessions that is still there: the one that its notices go
    /// to next, as if none of `gone` were there any more. See
    /// [`Continuations::next_hop`].
    #[must_use]
    pub fn next_hops(&self, sessions: &[String], gone: &[String]) -> Vec<(String, Option<String>)> {
        let all = self.inner.sessions.lock();
        let settings = self.inner.settings.lock();
        let purged = self.inner.purged_sidebar_continuations.lock();
        let view = SidebarHandoffs {
            sessions: &all,
            settings: &settings,
            purged: &purged,
        };
        let continuations = view.continuations();
        let hop = |id: &String| {
            let next = continuations.next_hop(view.row(id)?, gone);
            Some((id.clone(), next.map(str::to_owned)))
        };
        sessions.iter().filter_map(hop).collect()
    }
}

/// Walk the ancestors a reader sees, nearest first, returning the root.
fn walk_parents<'a>(
    sessions: &'a HashMap<String, Session>,
    child: &'a SessionMeta,
    visible: &impl Fn(&SessionMeta) -> bool,
    visit: impl FnMut(Row<'a>),
) -> Option<&'a SessionMeta> {
    let rows = SidebarRows { sessions, visible };
    let root = parent::walk(&rows, sidebar_row(child, visible), visit)?;
    sessions.get(root).map(|session| &session.meta)
}

fn root_parent<'a>(
    sessions: &'a HashMap<String, Session>,
    child: &'a SessionMeta,
    visible: &impl Fn(&SessionMeta) -> bool,
) -> Option<&'a SessionMeta> {
    walk_parents(sessions, child, visible, |_| {})
}

/// Unplaced children follow their parent's folder; explicitly filed children
/// only fold when they share the group's root folder (the Web uses the same
/// rule, including explicit Global).
fn shares_sidebar_folder(
    folders: &crate::session_folders::SessionFolders,
    child: &SessionMeta,
    root: &SessionMeta,
) -> bool {
    if folders.placement_of(&child.id).is_none() {
        return true;
    }
    let actor = crate::session_folders::FolderActor {
        user_id: child.owner_user_id.clone(),
        sees_all: false,
    };
    let folder = |meta: &SessionMeta| {
        folders.display_folder(
            &actor,
            &meta.id,
            super::session_continuation::sidebar_project(meta),
        )
    };
    folder(child) == folder(root)
}

/// The explicit session selection's folded descendants, including nested
/// sub-sessions. Overlapping selections form one batch under the outermost
/// explicitly selected ancestor; independently moved/detached rows are kept.
pub(super) fn sidebar_trash_members(
    sessions: &HashMap<String, Session>,
    folders: &crate::session_folders::SessionFolders,
    selected: &[String],
) -> Vec<(String, String)> {
    if selected.is_empty() {
        return Vec::new();
    }
    let selected: HashSet<_> = selected.iter().map(String::as_str).collect();
    sessions
        .values()
        .filter_map(|session| {
            let child = &session.meta;
            let mut selected_root = None;
            let root = walk_parents(sessions, child, &|_| true, |ancestor| {
                if selected.contains(ancestor.id) {
                    selected_root = Some(ancestor.id);
                }
            })?;
            if !shares_sidebar_folder(folders, child, root) {
                return None;
            }
            Some((child.id.clone(), selected_root?.to_owned()))
        })
        .collect()
}

/// Capture old roots before a structural mutation. Only rows actually
/// attached to an ancestor contribute peer-watch inputs.
pub(super) fn sidebar_roots(sessions: &HashMap<String, Session>) -> HashMap<String, String> {
    sessions
        .values()
        .filter_map(|session| {
            let meta = &session.meta;
            root_parent(sessions, meta, &|_| true).map(|root| (meta.id.clone(), root.id.clone()))
        })
        .collect()
}

impl Hub {
    /// Hydrate the original row data from settings. Resolved parents need
    /// the full session set and Replace graph, so startup projects them again
    /// after restoring continuations, forks and child identities.
    pub fn hydrate_session_sidebar_meta(&self, meta: &mut SessionMeta) {
        let settings = self.inner.settings.lock();
        ParentProjection::from_settings(&meta.id, &settings).apply(meta);
        // Older Controllers did not know the membership key. Reject a
        // stale marker if one restored/re-trashed the child during rollback.
        // Matching timestamps alone never establish membership.
        meta.trashed_with = meta.trashed_at_ms.and_then(|at| {
            let member = settings.get(&format!(
                "{}{}",
                settings_keys::SESSION_TRASHED_WITH_PREFIX,
                meta.id
            ))?;
            if member["trashed_at_ms"].as_i64() != Some(at) {
                return None;
            }
            member["root"].as_str().map(str::to_owned)
        });
        let kept = format!("{}{}", settings_keys::SESSION_TRASH_KEPT_PREFIX, meta.id);
        meta.trash_kept = meta.trashed_at_ms.is_some()
            && settings
                .get(&kept)
                .is_some_and(|kept| kept["trashed_at_ms"].as_i64() == meta.trashed_at_ms);
    }

    /// Once an Agent API creation records its creator/delegation, project that
    /// relationship onto the live row and wake the relevant input readers.
    pub fn refresh_session_sidebar_meta(&self, id: &str) {
        let mut sessions = self.sidebar_sessions();
        let Some(session) = sessions.get(id) else {
            return;
        };
        let projection = ParentProjection::from_settings(id, &self.inner.settings.lock());
        if !projection.differs_from(&session.meta) {
            return;
        }
        let before = sidebar_roots(&sessions);
        let session = sessions.get_mut(id).expect("locked session");
        projection.apply(&mut session.meta);
        self.checkpoint_startup_history(session);
        self.reproject_sidebar_parents(&mut sessions, before, Some(id));
    }

    pub fn can_attach_sidebar(&self, id: &str, parent: &str) -> bool {
        can_attach(&self.sidebar_sessions(), id, parent)
    }

    /// The ordered HTTP writer already persisted this preference. A string
    /// files an independent root, a boolean keeps the original detach format.
    pub fn project_sidebar_detached(&self, id: &str, preference: impl Into<Value>) -> bool {
        let preference = preference.into();
        let mut sessions = self.sidebar_sessions();
        let Some(session) = sessions.get(id) else {
            return false;
        };
        if let Some(parent) = preference.as_str()
            && !can_attach(&sessions, id, parent)
        {
            return false;
        }
        let parent = preference.as_str().map(str::to_owned);
        let detached = preference.as_bool().unwrap_or(false);
        self.inner
            .settings
            .lock()
            .insert(sidebar_key(id), preference);
        if session.meta.parent_session_id.is_none() && session.meta.forked_from.is_none() {
            let meta = &mut sessions.get_mut(id).expect("locked session").meta;
            meta.sidebar_detached = detached;
            meta.sidebar_parent_id = parent;
            self.broadcast_session_locked(&sessions, id);
        } else if session.meta.sidebar_detached != detached {
            let before = sidebar_roots(&sessions);
            sessions
                .get_mut(id)
                .expect("locked session")
                .meta
                .sidebar_detached = detached;
            self.reproject_sidebar_parents(&mut sessions, before, Some(id));
        }
        true
    }

    /// Keep missing hops available in memory; the persisted incoming Replace
    /// mark is retained on deletion. Durable lineage also recovers older
    /// purged intermediates whose settings were removed by earlier Controllers.
    pub(super) fn remember_purged_continuation(&self, meta: &SessionMeta) {
        if let Some(source) = &meta.continued_from {
            self.inner.purged_sidebar_continuations.lock().insert(
                meta.id.clone(),
                Purged {
                    source: source.clone(),
                    owner: meta.owner_user_id.clone(),
                },
            );
        }
    }

    pub fn restore_sidebar_parents(&self, lineage: &[crate::store::LineageEdge]) {
        let mut sessions = self.sidebar_sessions();
        {
            let mut purged = self.inner.purged_sidebar_continuations.lock();
            for edge in lineage {
                if edge.hop_order == 1
                    && edge.kind == "replace"
                    && !sessions.contains_key(&edge.child_session_id)
                {
                    purged.insert(
                        edge.child_session_id.clone(),
                        Purged {
                            source: edge.parent_session_id.clone(),
                            owner: (!edge.owner_user_id.is_empty())
                                .then(|| edge.owner_user_id.clone()),
                        },
                    );
                }
            }
        }
        let before = sidebar_roots(&sessions);
        self.reproject_sidebar_parents(&mut sessions, before, None);
    }

    /// Called under the session lock at every visibility or Replace edge
    /// change. Publish only changed rows, and invalidate the old and new
    /// input roots, even when the edge itself did not change (e.g. a restore).
    pub(super) fn reproject_sidebar_parents(
        &self,
        sessions: &mut HashMap<String, Session>,
        before: HashMap<String, String>,
        primary: Option<&str>,
    ) {
        self.reproject_sidebar_rows(sessions, before, primary.as_slice());
    }

    /// The same for several rows whose own marks changed.
    fn reproject_sidebar_rows(
        &self,
        sessions: &mut HashMap<String, Session>,
        before: HashMap<String, String>,
        primary: &[&str],
    ) {
        let (mut changed, taken_over) = {
            let settings = self.inner.settings.lock();
            let purged = self.inner.purged_sidebar_continuations.lock();
            let view = SidebarHandoffs {
                sessions,
                settings: &settings,
                purged: &purged,
            };
            let continuations = view.continuations();
            let changed = sessions
                .values()
                .filter_map(|session| {
                    let meta = &session.meta;
                    let resolved = if meta.parent_session_id.is_none() && meta.forked_from.is_none()
                    {
                        settings.get(&sidebar_key(&meta.id)).and_then(Value::as_str)
                    } else {
                        continuations.resolve(sidebar_row(meta, &|_| true))
                    };
                    (resolved != meta.sidebar_parent_id.as_deref())
                        .then(|| (meta.id.clone(), resolved.map(str::to_owned)))
                })
                .collect::<Vec<_>>();
            let taken_over = sessions
                .values()
                .filter_map(|session| {
                    let next = continuations.taken_over_by(sidebar_row(&session.meta, &|_| true));
                    (next != session.handoff_fences.superseded_by.as_deref())
                        .then(|| (session.meta.id.clone(), next.map(str::to_owned)))
                })
                .collect::<Vec<_>>();
            (changed, taken_over)
        };
        for (id, next) in taken_over {
            if let Some(session) = sessions.get_mut(&id) {
                session.handoff_fences.superseded_by = next;
            }
        }
        for (id, parent) in &mut changed {
            sessions
                .get_mut(id)
                .expect("locked session")
                .meta
                .sidebar_parent_id = parent.take();
        }
        for id in primary {
            self.broadcast_session_locked(sessions, id);
        }
        for (id, _) in &changed {
            if !primary.contains(&id.as_str()) {
                self.broadcast_session_locked(sessions, id);
            }
        }
        let after = sidebar_roots(sessions);
        let touched: HashSet<_> = changed
            .iter()
            .map(|(id, _)| id.as_str())
            .chain(primary.iter().copied())
            .collect();
        for root in parent::affected_roots(&before, &after, &touched) {
            self.broadcast_peer_watches_updated(root);
        }
    }

    /// Mark or restore a continuation. Only this presentation edge is
    /// re-projected; the durable lineage and creator grants are separate.
    pub fn set_continued_from(&self, session_id: &str, source: Option<String>) {
        let mut sessions = self.sidebar_sessions();
        if sessions
            .get(session_id)
            .is_none_or(|s| s.meta.continued_from == source)
        {
            return;
        }
        let before = sidebar_roots(&sessions);
        sessions
            .get_mut(session_id)
            .expect("locked session")
            .meta
            .continued_from = source;
        self.reproject_sidebar_parents(&mut sessions, before, Some(session_id));
    }

    /// Whether `later` took over from `earlier` through one or more accepted
    /// Replace hops, including purged ones. Owners are the caller's check.
    #[must_use]
    pub fn continues_session(&self, later: &str, earlier: &str) -> bool {
        self.continues_locked(&self.sidebar_sessions(), later, earlier)
    }

    pub(super) fn continues_locked(
        &self,
        sessions: &HashMap<String, Session>,
        later: &str,
        earlier: &str,
    ) -> bool {
        let purged = self.inner.purged_sidebar_continuations.lock();
        let source_of = |id: &str| match sessions.get(id) {
            Some(session) => session.meta.continued_from.as_deref(),
            None => purged.get(id).map(|edge| edge.source.as_str()),
        };
        parent::continues(source_of, later, earlier)
    }

    /// The original native/linked fork lineage remains intact even when its
    /// sidebar parent follows a Replace.
    pub fn set_forked_from(&self, session_id: &str, source: Option<String>) {
        let mut sessions = self.sidebar_sessions();
        if sessions
            .get(session_id)
            .is_none_or(|s| s.meta.forked_from == source)
        {
            return;
        }
        let before = sidebar_roots(&sessions);
        sessions
            .get_mut(session_id)
            .expect("locked session")
            .meta
            .forked_from = source;
        self.reproject_sidebar_parents(&mut sessions, before, Some(session_id));
    }

    /// Publish whether deletion is waiting for its execution environment. A
    /// closing parent is hidden just like a trashed one.
    pub fn set_closing(&self, session_id: &str, closing: bool) {
        let mut sessions = self.sidebar_sessions();
        if sessions
            .get(session_id)
            .is_none_or(|s| s.meta.closing == closing)
        {
            return;
        }
        let before = sidebar_roots(&sessions);
        sessions
            .get_mut(session_id)
            .expect("locked session")
            .meta
            .closing = closing;
        self.reproject_sidebar_parents(&mut sessions, before, Some(session_id));
    }

    /// Metadata of every ordinary child folded under this root, in list order.
    /// The visibility predicate also applies to every link of the parent walk.
    #[must_use]
    pub fn sidebar_children(
        &self,
        root: &str,
        visible: impl Fn(&SessionMeta) -> bool,
    ) -> Vec<SessionMeta> {
        let sessions = self.sidebar_sessions();
        let Some(parent) = sessions.get(root).map(|session| &session.meta) else {
            return Vec::new();
        };
        if !eligible(parent) || !visible(parent) {
            return Vec::new();
        }
        let folders = self.inner.folders.lock();
        self.inner
            .order
            .lock()
            .iter()
            .filter_map(|id| sessions.get(id).map(|session| &session.meta))
            .filter(|child| {
                child.owner_user_id == parent.owner_user_id
                    && root_parent(&sessions, child, &visible)
                        .is_some_and(|ancestor| ancestor.id == root)
                    && shares_sidebar_folder(&folders, child, parent)
            })
            .map(|meta| {
                let mut meta = meta.clone();
                meta.startup_failed = sessions[&meta.id].startup_failed();
                meta
            })
            .collect()
    }

    /// An input projection changed. This only invalidates the root's UI read;
    /// it never submits a prompt, grants approval or wakes an agent process.
    pub(super) fn broadcast_sidebar_parent_inputs(&self, child: &str) {
        let sessions = self.sidebar_sessions();
        if let Some(parent) = sessions
            .get(child)
            .and_then(|session| root_parent(&sessions, &session.meta, &|_| true))
        {
            self.broadcast_peer_watches_updated(&parent.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Event, FanoutFrame, Outbound};
    use serde_json::json;
    use std::sync::Arc;
    use tokio::sync::broadcast;

    fn meta(id: &str, owner: &str) -> SessionMeta {
        serde_json::from_value(json!({
            "id": id, "owner_user_id": owner, "title": id, "cwd": "/tmp",
            "provider": "codex", "status": "busy", "origin": "web"
        }))
        .unwrap()
    }

    pub(super) fn add(hub: &Hub, id: &str, owner: &str, parent: Option<&str>) {
        let mut child = meta(id, owner);
        child.parent_session_id = parent.map(str::to_owned);
        child.parent_relation = parent.map(|_| SessionParentRelation::Spawned);
        assert!(hub.project_persisted_session(child));
    }

    pub(super) fn children(hub: &Hub, root: &str) -> Vec<String> {
        hub.sidebar_children(root, |meta| meta.owner_user_id.as_deref() == Some("owner"))
            .into_iter()
            .map(|meta| meta.id)
            .collect()
    }

    fn updates(rx: &mut broadcast::Receiver<Arc<FanoutFrame>>) -> Vec<String> {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|frame| match frame.outbound() {
                Outbound::PeerWatchesUpdated { session_id } => Some(session_id.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn session_parent_publication_survives_failed_creation_settings() {
        let hub = Hub::new();
        let mut frames = hub.subscribe();
        let mut create = || -> Result<(), &'static str> {
            let _publication = hub.defer_session_publication("created").unwrap();
            add(&hub, "created", "owner", None);
            hub.rename_session("created", "latest".into());
            assert!(frames.try_recv().is_err());
            Err("settings unavailable")
        };
        assert_eq!(create(), Err("settings unavailable"));
        assert!(matches!(frames.try_recv().unwrap().outbound(),
            Outbound::SessionUpdated {session} if session.id == "created" && session.title == "latest"));
        assert!(frames.try_recv().is_err());
    }

    #[test]
    fn session_parent_settings_priority_and_live_projection() {
        let hub = Hub::new();
        for id in ["planner", "creator", "spawner", "child"] {
            add(&hub, id, "owner", None);
        }
        hub.set_forked_from("child", Some("fork-source".into()));
        let entries = [
            (settings_keys::SESSION_SPAWNED_FROM_PREFIX, json!("spawner")),
            (settings_keys::SESSION_CREATED_BY_PREFIX, json!("creator")),
            (
                settings_keys::DELEGATION_TASK_PREFIX,
                json!({"planner":"planner", "task_id":"t1"}),
            ),
        ];
        for (prefix, value) in &entries {
            hub.set_setting(format!("{prefix}child"), value.clone());
            hub.refresh_session_sidebar_meta("child");
            let current = hub.session_info("child").unwrap().meta;
            if *prefix == settings_keys::DELEGATION_TASK_PREFIX {
                assert_eq!(current.parent_session_id.as_deref(), Some("planner"));
                assert_eq!(
                    current.parent_relation,
                    Some(SessionParentRelation::Delegation)
                );
                assert_eq!(current.delegation_task_id.as_deref(), Some("t1"));
            } else {
                assert_eq!(current.parent_session_id.as_deref(), value.as_str());
                assert_eq!(
                    current.parent_relation,
                    Some(SessionParentRelation::Spawned)
                );
                assert!(current.delegation_task_id.is_none());
            }
            assert_eq!(current.forked_from.as_deref(), Some("fork-source"));
        }
        let mut rx = hub.subscribe();
        assert!(hub.project_sidebar_detached("child", true));
        let frame = rx.try_recv().unwrap();
        assert!(matches!(frame.outbound(),
            Outbound::SessionUpdated { session }
            if session.id == "child" && session.sidebar_detached));
        assert_eq!(updates(&mut rx), ["planner"]);
        let mut restored = meta("child", "owner");
        hub.hydrate_session_sidebar_meta(&mut restored);
        assert_eq!(restored.parent_session_id.as_deref(), Some("planner"));
        assert_eq!(restored.delegation_task_id.as_deref(), Some("t1"));
        assert!(restored.sidebar_detached);
        assert!(children(&hub, "planner").is_empty());

        // Reattach is only a layout operation. Even with a separate fork
        // lineage, all source settings and the delegation task remain.
        assert!(hub.project_sidebar_detached("child", false));
        assert_eq!(updates(&mut rx), ["planner"]);
        assert_eq!(children(&hub, "planner"), ["child"]);
        for (prefix, expected) in entries {
            assert_eq!(hub.setting(&format!("{prefix}child")), Some(expected));
        }
        assert_eq!(
            hub.session_info("child")
                .unwrap()
                .meta
                .forked_from
                .as_deref(),
            Some("fork-source")
        );
        assert!(!hub.project_sidebar_detached("missing", true));
        assert!(hub.setting("session_sidebar_detached:missing").is_none());
    }

    #[test]
    fn session_parent_resolves_surviving_root_without_crossing_owner_visibility_or_cycles() {
        let hub = Hub::new();
        add(&hub, "root", "owner", None);
        add(&hub, "child", "owner", Some("root"));
        add(&hub, "fork", "owner", None);
        hub.set_forked_from("fork", Some("child".into()));
        add(&hub, "grandchild", "owner", Some("fork"));
        add(&hub, "foreign", "other", Some("root"));
        add(&hub, "wrong-owner-chain", "owner", Some("foreign"));
        add(&hub, "cycle-a", "owner", Some("cycle-b"));
        add(&hub, "cycle-b", "owner", Some("cycle-a"));
        add(&hub, "cycle-leaf", "owner", Some("cycle-a"));
        add(&hub, "missing", "owner", Some("gone"));
        add(&hub, "orphan-child", "owner", Some("missing"));
        assert_eq!(children(&hub, "root"), ["child", "fork", "grandchild"]);
        assert_eq!(children(&hub, "missing"), ["orphan-child"]);
        assert!(children(&hub, "cycle-a").is_empty());
        assert!(children(&hub, "cycle-b").is_empty());
        assert!(hub.sidebar_children("root", |m| m.id != "child").is_empty());
        // Closing root hoists its direct child; Trash or deletion likewise
        // ends the walk at the closest surviving ancestor.
        hub.set_closing("root", true);
        assert!(children(&hub, "root").is_empty());
        assert_eq!(children(&hub, "child"), ["fork", "grandchild"]);
        hub.set_closing("root", false);
        let mut rx = hub.subscribe();
        assert!(hub.project_sidebar_detached("child", true));
        let roots: HashSet<_> = updates(&mut rx).into_iter().collect();
        assert_eq!(roots, HashSet::from(["root".into(), "child".into()]));
        assert!(children(&hub, "root").is_empty());
        assert_eq!(children(&hub, "child"), ["fork", "grandchild"]);
        assert!(hub.project_sidebar_detached("child", false));
        assert_eq!(children(&hub, "root"), ["child", "fork", "grandchild"]);
    }

    #[test]
    fn session_parent_child_inputs_follow_the_effective_sidebar_folder() {
        let hub = Hub::new();
        add(&hub, "root", "owner", None);
        add(&hub, "child", "owner", Some("root"));
        let actor = crate::session_folders::FolderActor {
            user_id: Some("owner".into()),
            sees_all: false,
        };
        hub.sync_apply_as(
            &actor,
            "folders",
            "create".into(),
            "create",
            &json!({"id":"elsewhere","name":"Elsewhere"}),
        )
        .unwrap();
        hub.sync_apply_as(
            &actor,
            "folders",
            "move".into(),
            "place",
            &json!({"session_ids":["child"],"folder":"elsewhere"}),
        )
        .unwrap();
        assert!(children(&hub, "root").is_empty());
        assert!(!hub.session_info("child").unwrap().meta.sidebar_detached);
        hub.sync_apply_as(
            &actor,
            "folders",
            "move-back".into(),
            "place",
            &json!({"session_ids":["child"],"folder":null}),
        )
        .unwrap();
        assert_eq!(children(&hub, "root"), ["child"]);
    }

    #[test]
    fn session_parent_pending_requests_and_call_approvals_wake_the_root_without_watches() {
        let hub = Hub::new();
        add(&hub, "root", "owner", None);
        add(&hub, "middle", "owner", Some("root"));
        add(&hub, "child", "owner", Some("middle"));
        let mut rx = hub.subscribe();
        let ask = |id: &str, title: &str| Event::PermissionRequest {
            request_id: id.into(),
            tool_call: json!({"title":title}),
            options: json!([]),
        };
        hub.push("child", ask("p", "Permission"));
        assert_eq!(updates(&mut rx), ["root"]);
        // Same number of requests, but a changed description still wakes
        // the parent; native snapshot id replacement must do so too.
        hub.push("child", ask("p", "Changed"));
        assert_eq!(updates(&mut rx), ["root"]);
        hub.reconcile_session_attention("child", &["outside-tail".into()]);
        assert_eq!(updates(&mut rx), ["root"]);
        hub.reconcile_session_attention("child", &["replacement".into()]);
        assert_eq!(updates(&mut rx), ["root"]);
        hub.reconcile_session_attention("child", &["replacement".into()]);
        assert!(updates(&mut rx).is_empty());
        hub.push(
            "child",
            Event::PermissionResolved {
                request_id: "replacement".into(),
                option_id: None,
            },
        );
        assert_eq!(updates(&mut rx), ["root"]);
        hub.broadcast_call_approval("child", Some(json!({"prompt_revision":1})));
        assert_eq!(updates(&mut rx), ["root"]);
        hub.broadcast_call_approval("child", None);
        assert_eq!(updates(&mut rx), ["root"]);
        assert!(hub.project_sidebar_detached("child", true));
        assert_eq!(updates(&mut rx), ["root"]);
        hub.push("child", ask("q", "Detached child"));
        hub.broadcast_call_approval("child", Some(json!({})));
        assert!(updates(&mut rx).is_empty());
    }
}

#[cfg(test)]
mod continuation_tests {
    use super::{tests::*, *};
    use crate::core::{Outbound, Status};
    use crate::session_folders::FolderActor;
    use serde_json::json;

    fn link(hub: &Hub, id: &str, source: &str) {
        hub.set_setting(
            format!("{}{id}", settings_keys::SESSION_CONTINUED_FROM_PREFIX),
            json!(source),
        );
        hub.set_continued_from(id, Some(source.into()));
    }

    fn created_by(hub: &Hub, id: &str, parent: &str) {
        hub.set_setting(
            format!("{}{id}", settings_keys::SESSION_CREATED_BY_PREFIX),
            json!(parent),
        );
        hub.refresh_session_sidebar_meta(id);
    }

    fn retire(hub: &Hub, id: &str) {
        hub.set_status(id, Status::Running, None);
        let reserved = hub
            .reserve_retirement_trash(&FolderActor::local(), id, 1)
            .unwrap();
        assert_eq!(hub.commit_reserved_trash(reserved, false).sessions, [id]);
    }

    fn resolved(hub: &Hub, id: &str) -> Option<String> {
        hub.session_info(id).unwrap().meta.sidebar_parent_id
    }

    #[test]
    fn replace_chain_rehomes_children_across_trash_and_purge_and_back_on_restore() {
        let hub = Hub::new();
        for id in ["a", "child-a", "fork-a", "b", "child-b", "c"] {
            add(&hub, id, "owner", None);
        }
        created_by(&hub, "child-a", "a");
        created_by(&hub, "child-b", "b");
        hub.set_forked_from("fork-a", Some("a".into()));
        // A Fork does not move A's children; a Replace does, though A is live.
        assert_eq!(children(&hub, "a"), ["child-a", "fork-a"]);
        assert_eq!(resolved(&hub, "child-a"), None);
        let mut rx = hub.subscribe();
        link(&hub, "b", "a");
        let mut updated = HashSet::new();
        let mut roots = HashSet::new();
        while let Ok(frame) = rx.try_recv() {
            match frame.outbound() {
                Outbound::SessionUpdated { session }
                    if session.sidebar_parent_id.as_deref() == Some("b") =>
                {
                    updated.insert(session.id.clone());
                }
                Outbound::PeerWatchesUpdated { session_id } => {
                    roots.insert(session_id.clone());
                }
                _ => {}
            }
        }
        assert_eq!(updated, HashSet::from(["child-a".into(), "fork-a".into()]));
        assert_eq!(roots, HashSet::from(["a".into(), "b".into()]));
        assert_eq!(children(&hub, "b"), ["child-a", "fork-a", "child-b"]);
        retire(&hub, "a");
        assert_eq!(children(&hub, "b"), ["child-a", "fork-a", "child-b"]);
        link(&hub, "c", "b");
        assert_eq!(resolved(&hub, "child-a").as_deref(), Some("c"));
        assert_eq!(resolved(&hub, "child-b").as_deref(), Some("c"));
        hub.delete_session("b");
        assert_eq!(children(&hub, "c"), ["child-a", "fork-a", "child-b"]);
        assert_eq!(resolved(&hub, "child-b").as_deref(), Some("c"));
        assert_eq!(hub.setting("session_created_by:child-a"), Some(json!("a")));
        assert_eq!(hub.setting("session_created_by:child-b"), Some(json!("b")));
        assert_eq!(hub.setting("session_continued_from:b"), Some(json!("a")));
        assert_eq!(
            hub.session_info("fork-a")
                .unwrap()
                .meta
                .forked_from
                .as_deref(),
            Some("a")
        );

        // Restart from the persistent marks, including B's missing row.
        let restarted = Hub::new();
        restarted.load_settings(hub.settings_snapshot().into_iter().collect());
        for mut meta in hub.session_list() {
            meta.continued_from = None;
            meta.sidebar_parent_id = None;
            restarted.hydrate_session_sidebar_meta(&mut meta);
            assert!(restarted.project_persisted_session(meta));
        }
        restarted.restore_continuations();
        assert_eq!(children(&restarted, "c"), ["child-a", "fork-a", "child-b"]);

        hub.restore_items(&FolderActor::local(), &[], &["a".into()])
            .unwrap();
        // Only "Continue here" gives a restored original its work back.
        assert_eq!(children(&hub, "c"), ["child-a", "fork-a", "child-b"]);
        hub.set_handoff_resumed("a", true);
        assert_eq!(children(&hub, "a"), ["child-a", "fork-a"]);
        assert_eq!(children(&hub, "c"), ["child-b"]);
        hub.set_closing("a", true);
        assert_eq!(children(&hub, "c"), ["child-a", "fork-a", "child-b"]);
        hub.set_closing("a", false);
        assert_eq!(children(&hub, "a"), ["child-a", "fork-a"]);
    }

    #[test]
    fn explicit_trash_of_continuation_carries_the_rehomed_subtree() {
        let hub = Hub::new();
        for id in ["source", "current", "child", "nested"] {
            add(&hub, id, "owner", None);
            hub.set_status(id, Status::Running, None);
        }
        created_by(&hub, "child", "source");
        created_by(&hub, "nested", "child");
        link(&hub, "current", "source");
        retire(&hub, "source");
        let actor = FolderActor::local();
        let moved = hub
            .trash_items(&actor, &[], &["current".into()], 2)
            .unwrap();
        assert_eq!(
            moved.sessions.into_iter().collect::<HashSet<_>>(),
            HashSet::from(["current".into(), "child".into(), "nested".into()])
        );
        assert_eq!(
            hub.setting("session_trashed_with:child"),
            Some(json!({"root":"current", "trashed_at_ms":2}))
        );
        assert_eq!(
            hub.setting("session_trashed_with:nested"),
            Some(json!({"root":"current", "trashed_at_ms":2}))
        );
        hub.restore_items(&actor, &[], &["current".into()]).unwrap();
        assert_eq!(children(&hub, "current"), ["child", "nested"]);
        assert!(hub.session_is_trashed("source"));
    }

    #[test]
    fn a_detached_root_still_carries_its_own_subsessions() {
        let hub = Hub::new();
        for id in ["original", "detached", "child"] {
            add(&hub, id, "owner", None);
            hub.set_status(id, Status::Running, None);
        }
        created_by(&hub, "detached", "original");
        created_by(&hub, "child", "detached");
        hub.project_sidebar_detached("detached", true);
        assert!(children(&hub, "original").is_empty());
        assert_eq!(children(&hub, "detached"), ["child"]);
        let actor = FolderActor::local();
        hub.trash_items(&actor, &[], &["original".into()], 1)
            .unwrap();
        assert!(!hub.session_is_trashed("detached"));
        assert!(!hub.session_is_trashed("child"));
        let moved = hub
            .trash_items(&actor, &[], &["detached".into()], 2)
            .unwrap();
        assert_eq!(moved.sessions, ["detached", "child"]);
        hub.restore_items(&actor, &[], &["detached".into()])
            .unwrap();
        assert_eq!(children(&hub, "detached"), ["child"]);
    }

    #[test]
    fn hydration_rejects_stale_membership_after_an_older_controller_retrashed_a_row() {
        let hub = Hub::new();
        add(&hub, "child", "owner", None);
        hub.load_settings(vec![(
            "session_trashed_with:child".into(),
            json!({"root":"root", "trashed_at_ms":10}),
        )]);
        let mut child = hub.session_info("child").unwrap().meta;
        child.trashed_at_ms = Some(11);
        hub.hydrate_session_sidebar_meta(&mut child);
        assert!(child.trashed_with.is_none());
        child.trashed_at_ms = Some(10);
        hub.hydrate_session_sidebar_meta(&mut child);
        assert_eq!(child.trashed_with.as_deref(), Some("root"));
    }

    #[test]
    fn newest_live_continuation_is_chosen_by_creation_time() {
        let hub = Hub::new();
        for id in ["source", "child", "z-old", "a-new"] {
            add(&hub, id, "owner", None);
        }
        created_by(&hub, "child", "source");
        {
            let mut sessions = hub.inner.sessions.lock();
            sessions.get_mut("z-old").unwrap().meta.created_at_ms = Some(1);
            sessions.get_mut("a-new").unwrap().meta.created_at_ms = Some(2);
        }
        link(&hub, "z-old", "source");
        link(&hub, "a-new", "source");
        retire(&hub, "source");
        assert_eq!(resolved(&hub, "child").as_deref(), Some("a-new"));
        hub.set_closing("a-new", true);
        assert_eq!(resolved(&hub, "child").as_deref(), Some("z-old"));
    }

    #[test]
    fn startup_heals_legacy_purged_intermediate_from_replace_lineage_only() {
        let hub = Hub::new();
        for (id, owner) in [
            ("child-a", "owner"),
            ("child-b", "owner"),
            ("c", "owner"),
            ("foreign", "other"),
        ] {
            add(&hub, id, owner, None);
        }
        created_by(&hub, "child-a", "a");
        created_by(&hub, "child-b", "b");
        link(&hub, "c", "b");
        link(&hub, "foreign", "a");
        // Earlier Controllers removed B's incoming setting on deletion.
        // The durable Replace edge (not an authorization-parent lookup) can
        // bridge it, without recreating any persisted setting.
        let edge = crate::store::LineageEdge {
            child_session_id: "b".into(),
            hop_order: 1,
            parent_session_id: "a".into(),
            parent_is_root: true,
            owner_user_id: "owner".into(),
            kind: "replace".into(),
            before_seq: 0,
            source_title: String::new(),
            source_provider: "codex".into(),
            segment_id: None,
            display_detached: true,
            edge_version: 1,
            created_at_ms: 1,
        };
        hub.restore_sidebar_parents(std::slice::from_ref(&edge));
        assert_eq!(children(&hub, "c"), ["child-a", "child-b"]);
        assert!(hub.setting("session_continued_from:b").is_none());
        // A cross-owner or fork edge never attracts the old source's children.
        let other = Hub::new();
        for id in ["child-a", "c"] {
            add(&other, id, "owner", None);
        }
        created_by(&other, "child-a", "a");
        link(&other, "c", "b");
        other.restore_sidebar_parents(&[crate::store::LineageEdge {
            kind: "native_fork".into(),
            ..edge
        }]);
        assert!(children(&other, "c").is_empty());
    }
}
