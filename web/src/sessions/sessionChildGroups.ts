import { waitingBackgroundTasks } from "../backgroundActivity";
import { joinedSession } from "../joinedSession";
import { isManagedChild } from "../managedCalls";
import { isTriggerSession } from "../triggerModel";
import type { SessionMeta, SessionChildRelation } from "../protocol";
import { effectiveSessionFolder, projectFolderIndex, type SessionFoldersValue } from "../sessionFolders";

/** The Controller resolves Replace chains once; the original creator and
 * fork lineage remain available for provenance and their own operations. */
export function sidebarParentId(session: SessionMeta | undefined): string | undefined {
  return session?.sidebar_parent_id ?? session?.parent_session_id ?? session?.forked_from;
}

function displayOnly(session: SessionMeta): boolean {
  return !!session.sidebar_parent_id && !session.parent_session_id && !session.forked_from;
}

export function childRelation(session: SessionMeta): SessionChildRelation {
  return session.forked_from && !session.parent_session_id ? "forked" : (session.parent_relation ?? "spawned");
}

export function eligibleSidebarSession(session: SessionMeta): boolean {
  const binding = session.execution_binding as { phase?: unknown } | undefined;
  return (
    !isManagedChild(session) &&
    !isTriggerSession(session) &&
    binding?.phase !== "automation_run" &&
    !session.swarm_member_id &&
    session.trashed_at_ms === undefined &&
    !session.closing
  );
}

/** Walk surviving ancestors, returning the root; cycles never fold. No
 * path allocation on the hot Sessions-list grouping path. */
function walkParents(
  child: SessionMeta,
  byId: ReadonlyMap<string, SessionMeta>,
  visit?: (parent: SessionMeta) => void,
): SessionMeta | undefined {
  if (child.sidebar_detached) return undefined;
  const seen = new Set([child.id]);
  let current = child;
  let root: SessionMeta | undefined;
  for (;;) {
    // Only the Trash preview supplies a visitor. Its traversal must stop
    // at a manually attached root, just like the Controller's cascade.
    if (visit && displayOnly(current)) return root;
    const parent = byId.get(sidebarParentId(current) ?? "");
    if (!parent || parent.owner_user_id !== child.owner_user_id) return root;
    if (seen.has(parent.id)) return undefined;
    seen.add(parent.id);
    visit?.(parent);
    current = root = parent;
    // Detachment cuts the parent's own link, not its subtree.
    if (parent.sidebar_detached) return root;
  }
}

function sharesSidebarFolder(
  child: SessionMeta,
  root: SessionMeta,
  folderOf: ReadonlyMap<string, string | null>,
  explicitPlacements?: Readonly<Record<string, string>>,
): boolean {
  // Split only explicitly filed children; an unplaced child follows its
  // parent's folder even if its own project would auto-file it elsewhere.
  return (
    (explicitPlacements !== undefined && !Object.hasOwn(explicitPlacements, child.id)) ||
    folderOf.get(root.id) === folderOf.get(child.id)
  );
}

export function childBucket(session: SessionMeta, calls: ReadonlySet<string>): number {
  // No turn was interrupted and there is no result or input to act on.
  // Keep the shell inspectable behind completed work, even if it is newer.
  if (session.startup_failed) return 3;
  const attention = session.attention;
  if (
    session.status === "busy" ||
    session.status === "starting" ||
    (session.awaiting?.delegations ?? 0) > 0 ||
    waitingBackgroundTasks(session.background_tasks, session.passive_background_tasks) > 0 ||
    (attention?.approvals ?? 0) + (attention?.questions ?? 0) > 0
  )
    return 0;
  if (
    session.status === "crashed" ||
    session.status === "interrupted" ||
    calls.has(session.id) ||
    (attention?.other ?? 0) > 0
  )
    return 1;
  return 2;
}

function orderedChildren(children: readonly SessionMeta[], calls: ReadonlySet<string>) {
  // SessionMeta exposes creation time, not an update timestamp.
  return [...children].sort(
    (a, b) =>
      childBucket(a, calls) - childBucket(b, calls) ||
      (b.created_at_ms ?? 0) - (a.created_at_ms ?? 0),
  );
}

export function groupSessionChildren(
  sessions: readonly SessionMeta[],
  folderOf: ReadonlyMap<string, string | null>,
  calls: ReadonlySet<string> = new Set(),
  explicitPlacements?: Readonly<Record<string, string>>,
) {
  const byId = new Map(sessions.filter(eligibleSidebarSession).map((session) => [session.id, session]));
  const parentOf = new Map<string, string>();
  const childrenByParent = new Map<string, SessionMeta[]>();
  for (const child of byId.values()) {
    const root = walkParents(child, byId);
    if (!root || (!displayOnly(child) && !sharesSidebarFolder(child, root, folderOf, explicitPlacements))) continue;
    parentOf.set(child.id, root.id);
    const children = childrenByParent.get(root.id) ?? [];
    children.push(child);
    childrenByParent.set(root.id, children);
  }
  for (const [parent, children] of childrenByParent) {
    childrenByParent.set(parent, orderedChildren(children, calls));
  }
  return { parentOf, childrenByParent };
}

/** Count the exact live subtree the session Trash confirmation describes.
 * A nested selection still includes its descendants even though the sidebar
 * presents the whole group flattened under its root. The new Matrix moves
 * only the session itself. */
export function sidebarDescendantCount(
  rootId: string,
  sessions: readonly SessionMeta[],
  folders: SessionFoldersValue,
): number {
  if (joinedSession(rootId)) return 0;
  const byId = new Map(sessions.filter(eligibleSidebarSession).map((session) => [session.id, session]));
  const projects = projectFolderIndex(folders);
  const folderOf = new Map([...byId.values()].map((session) => [
    session.id, effectiveSessionFolder(session, folders, projects),
  ]));
  let count = 0;
  for (const child of byId.values()) {
    let descendant = false;
    const root = walkParents(child, byId, (ancestor) => {
      if (ancestor.id === rootId) descendant = true;
    });
    if (root && descendant && sharesSidebarFolder(child, root, folderOf, folders.placement)) count++;
  }
  return count;
}

/** Delete-now and retention use the durable Trash membership, not a
 * relationship that may have changed since the original move. */
export function trashedDescendantCount(root: SessionMeta, sessions: readonly SessionMeta[]): number {
  return sessions.filter((session) =>
    session.trashed_at_ms !== undefined &&
    session.trashed_at_ms === root.trashed_at_ms &&
    session.trashed_with === root.id &&
    session.owner_user_id === root.owner_user_id
  ).length;
}

export function subSessionLabel(count: number): string {
  return `${count} sub-session${count === 1 ? "" : "s"}`;
}

export function sessionTrashSubject(title: string, count: number): string {
  return `“${title || "Untitled session"}”${count > 0 ? ` and its ${subSessionLabel(count)}` : ""}`;
}

export function summarizeSessionChildren(
  children: readonly SessionMeta[],
  calls: ReadonlySet<string>,
) {
  const forks = children.filter((child) => childRelation(child) === "forked").length;
  return {
    tasks: children.length - forks,
    forks,
    active: children.filter((child) => childBucket(child, calls) === 0).length,
    attention: children.filter((child) => childBucket(child, calls) === 1).length,
  };
}

export function visibleSessionChildren(
  children: readonly SessionMeta[],
  calls: ReadonlySet<string>,
  showAll: boolean,
  activeId?: string | null,
) {
  const cap = Math.max(5, children.filter((child) => childBucket(child, calls) < 2).length);
  const ordered = orderedChildren(children, calls);
  const visible = showAll ? ordered : ordered.slice(0, cap);
  const active = children.find((child) => child.id === activeId);
  if (active && !visible.includes(active)) visible.push(active);
  return {
    visible,
    hiddenCount: children.length - visible.length,
    canCollapse: children.length > cap,
  };
}
