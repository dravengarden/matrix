import type { SessionActionOwner } from "../sessionActionWait";
import { joinedSession } from "../joinedSession";
import { heldReason } from "../service/serviceFunctions";
import { manageJoined, manageSession } from "../service/manageSession";
import { productSessionSignal } from "../productSessionEnd";
import { readUsage, startUsageRefresh } from "../usageApi";
import { type MobileReviewState, mobileReviewMutators } from "../mobileReviewState";
import { invalidateReferencingContexts } from "../sessionContext";
import { authoritativeLinkMetaMap, diffAuthoritativeLinkMeta } from "../sessionDelta";
import { deriveSessions } from "../sessionDerivation";
import { type SessionFoldersValue, TOP_LEVEL_PLACEMENT, folderIsWithin, normalizeSessionFolderName, planProjectFolders } from "../sessionFolders";
import { reuseUnchangedSessions } from "../sessionIdentity";
import { syncedKeyList } from "../sessionTree";
import { isTrashedFolder, liveFolderView, splitTrashedSessions } from "../trashModel";
import { mintShortId, SHORT_ID_TIER_S } from "../shortId";
import { type ArgsOf } from "@cowboy/state-sync";
import { useEffect } from "react";
import { EMPTY_MOBILE_REVIEW_STATE, type MobileReviewMutation, type State, type TrashSelection } from "./types";
import { mobileReviewClients, notify, rt, setState, useStoreSelector, waitForState } from "./state";
import { foldersSync, orderSync, registerSync, titleSync, workspaceOrderSync } from "./replica";

export function mobileReviewClient(sessionId: string) {
  let client = mobileReviewClients.get(sessionId);
  if (!client) {
    client = registerSync(
      `mobile-review:${sessionId}`,
      { kind: "session", session: sessionId, state: "mobile-review" },
      mobileReviewMutators,
      EMPTY_MOBILE_REVIEW_STATE,
      () => commitMobileReview(sessionId),
    );
    mobileReviewClients.set(sessionId, client);
  }
  return client;
}

function commitMobileReview(sessionId: string): void {
  const current = mobileReviewClient(sessionId).view();
  // Older IndexedDB snapshots predate per-file positions. Normalize at the
  // boundary so an offline Mobile client can upgrade without clearing state.
  const value: MobileReviewState = {
    ...current,
    positions: current.positions ?? {},
  };
  setState({
    ...rt.state,
    mobileReviewStates: { ...rt.state.mobileReviewStates, [sessionId]: value },
    mobileReviewReady: mobileReviewClient(sessionId).ready() ? new Set([...rt.state.mobileReviewReady, sessionId]) : rt.state.mobileReviewReady,
  });
}

/** A session of the new Matrix keeps its tabs and marks on this page only. */
function localReview(sessionId: string): boolean {
  return sessionId.startsWith("workspace::") || joinedSession(sessionId);
}
export function useMobileReviewState(sessionId: string | undefined): MobileReviewState {
  useEffect(() => {
    if (sessionId && !localReview(sessionId) && !rt.productSessionAbandoned) mobileReviewClient(sessionId);
  }, [sessionId]);
  return useStoreSelector((snapshot) =>
    sessionId
      ? snapshot.mobileReviewStates[sessionId] ?? EMPTY_MOBILE_REVIEW_STATE
      : EMPTY_MOBILE_REVIEW_STATE
  );
}

export function mutateMobileReview<K extends MobileReviewMutation>(
  sessionId: string,
  name: K,
  args: ArgsOf<MobileReviewState, typeof mobileReviewMutators, K>,
): void {
  // Registered project checkouts are read-only code contexts, not agent
  // sessions. Their tabs and navigation remain local to the mounted Review
  // surface; sending them through the session sync channel produces an
  // `unknown mobile review session` warning and can never persist server-side.
  if (localReview(sessionId)) {
    const current = rt.state.mobileReviewStates[sessionId] ?? EMPTY_MOBILE_REVIEW_STATE;
    // `name` and `args` are linked by K at this public boundary. TypeScript
    // widens an indexed generic function to the intersection of every argument
    // shape, so narrow only the internal call after that relationship is proven.
    const mutate = mobileReviewMutators[name] as unknown as (
      value: MobileReviewState,
      args: unknown,
    ) => MobileReviewState;
    const value = mutate(current, args);
    setState({
      ...rt.state,
      mobileReviewStates: { ...rt.state.mobileReviewStates, [sessionId]: value },
    });
    return;
  }
  mobileReviewClient(sessionId).mutate(name, args);
  commitMobileReview(sessionId);
}

/** The live projection of the `"folders"` value, stable per raw value. */
function liveFolders(raw: SessionFoldersValue): SessionFoldersValue {
  if (rt.liveFoldersCache?.raw !== raw) rt.liveFoldersCache = { raw, live: liveFolderView(raw) };
  return rt.liveFoldersCache.live;
}

export function commitSessions(): void {
  const titles = titleSync.view();
  const folders = foldersSync.view();
  const { live, trashed } = splitTrashedSessions(deriveSessions(rt.rawSessions, titles, syncedKeyList(orderSync.view())));
  const sessions = reuseUnchangedSessions(rt.state.sessions, live);
  // There is no server patch to wait for on a page-local Review. Publish
  // readiness with the session, before either layout can request its files.
  let localReady: Set<string> | undefined;
  const sessionsById = new Map<string, (typeof sessions)[number]>();
  for (const session of sessions) {
    sessionsById.set(session.id, session);
    if (joinedSession(session.id) && !rt.state.mobileReviewReady.has(session.id)) {
      localReady ??= new Set(rt.state.mobileReviewReady);
      localReady.add(session.id);
    }
  }
  setState({
    ...rt.state,
    sessions,
    sessionsById,
    mobileReviewReady: localReady ?? rt.state.mobileReviewReady,
    trashedSessions: trashed.length === 0 && rt.state.trashedSessions.length === 0
      ? rt.state.trashedSessions
      : reuseUnchangedSessions(rt.state.trashedSessions, trashed),
    titleOverrides: titles,
    sessionFolders: liveFolders(folders),
    trashFolders: folders,
    sessionFoldersReady: foldersSync.ready(),
    workspaceOrder: syncedKeyList(workspaceOrderSync.view()),
  });
  if (rt.state.sessionsSource === "live") {
    const nextMeta = authoritativeLinkMetaMap(rt.rawSessions, titleSync.base());
    if (rt.lastAuthoritativeLinkMeta !== null) {
      const changed = diffAuthoritativeLinkMeta(rt.lastAuthoritativeLinkMeta, nextMeta);
      if (changed.length > 0) invalidateReferencingContexts(changed);
    }
    rt.lastAuthoritativeLinkMeta = nextMeta;
  }
}

function trashCommand(
  type: "trash_items" | "restore_items" | "purge_items",
  items: TrashSelection,
  settled: (snapshot: State) => boolean,
  label: string,
  owner?: SessionActionOwner,
): Promise<void> {
  let errorBefore = rt.state.lastError?.seq ?? 0;
  const refused = (snapshot: State): boolean =>
    (snapshot.lastError?.seq ?? 0) > errorBefore && snapshot.lastError?.sessionId === undefined;
  return rt.ops.sendWithAck(
    {
      type,
      session_ids: [...(items.sessions ?? [])],
      folder_ids: [...(items.folders ?? [])],
    },
    (snapshot) => settled(snapshot) || refused(snapshot),
    label,
    () => { errorBefore = rt.state.lastError?.seq ?? 0; },
    owner,
  ).then(() => {
    if (!settled(rt.state) && refused(rt.state)) throw new Error(rt.state.lastError?.message ?? `${label} failed`);
  });
}

function folderTrashed(snapshot: State, id: string): boolean | undefined {
  const folder = snapshot.trashFolders.folders.find((candidate) => candidate.id === id);
  return folder ? isTrashedFolder(folder) : undefined;
}

/** Move a folder to Trash, first filing kept sessions and subfolders into
 *  `destination` (`null` = Global) and waiting for the Controller to apply them. */
export async function trashFolderKeeping(
  folder: string,
  keep: readonly string[],
  destination: string | null,
  keepFolders: readonly string[] = [],
  owner?: SessionActionOwner,
): Promise<void> {
  for (const child of keepFolders) moveSessionFolder(child, destination);
  if (keep.length > 0) placeSessions(keep, destination);
  if (keep.length > 0 || keepFolders.length > 0) {
    await waitForState(() => foldersSync.pending() === 0, "Move kept items");
    const view = foldersSync.view();
    const target = destination ?? TOP_LEVEL_PLACEMENT;
    if (keep.some((id) => view.placement[id] !== target) || keepFolders.some((id) => view.folders.find((c) => c.id === id)?.parent !== destination)) {
      throw new Error("Could not move the items to keep. Nothing was moved to Trash.");
    }
  }
  await trashItems({ folders: [folder] }, owner);
}

/** Stop a working session's turn, then move it to Trash once it is idle. */
export async function stopAndTrashSession(sessionId: string, owner?: SessionActionOwner): Promise<void> {
  if (!rt.ops.cancelTurn(sessionId)) throw new Error("Needs a connection to stop this session.");
  await waitForState((snapshot) => {
    const session = snapshot.sessions.find((candidate) => candidate.id === sessionId);
    return session === undefined || session.status !== "busy";
  }, "Stop session");
  await trashItems({ sessions: [sessionId] }, owner);
}

/** Move sessions and folders to Trash. Rejects with the Controller's reason
 *  (for example a working session) and leaves everything in place. */
export async function trashItems(all: TrashSelection, owner?: SessionActionOwner): Promise<void> {
  const items = { ...all, sessions: await manageJoined(all.sessions ?? [], "trash") };
  if (items.sessions.length === 0 && !items.folders?.length) return;
  return trashCommand(
    "trash_items",
    items,
    (snapshot) =>
      (items.sessions ?? []).every((id) => snapshot.trashedSessions.some((session) => session.id === id)) &&
      (items.folders ?? []).every((id) => folderTrashed(snapshot, id) === true),
    "Move to Trash",
    owner,
  );
}

export async function restoreItems(all: TrashSelection): Promise<void> {
  const items = { ...all, sessions: await manageJoined(all.sessions ?? [], "restore") };
  if (items.sessions.length === 0 && !items.folders?.length) return;
  return trashCommand(
    "restore_items",
    items,
    (snapshot) =>
      (items.sessions ?? []).every((id) => snapshot.sessions.some((session) => session.id === id)) &&
      (items.folders ?? []).every((id) => folderTrashed(snapshot, id) === false),
    "Restore",
  );
}

/** Delete trashed items permanently. A remote session can take a moment to
 *  confirm its stop; it shows as deleting until then. */
export function purgeItems(items: TrashSelection): Promise<void> {
  return trashCommand(
    "purge_items",
    items,
    (snapshot) =>
      (items.sessions ?? []).every((id) =>
        !snapshot.trashedSessions.some((session) => session.id === id && !session.closing)
      ) &&
      (items.folders ?? []).every((id) =>
        folderTrashed(snapshot, id) === undefined ||
        snapshot.trashedSessions.some((session) => session.closing)
      ),
    "Delete permanently",
  );
}

// --- Sessions-sidebar folders (docs/sessions-folders.md) --------------------
// Optimistic via the "folders" sync state, exactly like title/order: the local
// reducer applies instantly, the arbiter validates and echoes a `sync_patch`.

/** Create a folder under `parent` (`null` = root); returns its id, or `null`
 *  when the name is empty. `project` binds the folder so that project's
 *  sessions file themselves. */
export function createSessionFolder(
  name: string,
  parent: string | null,
  project: string | null = null,
  defaults: import("../folderDefaults").FolderDefaults = {},
): string | null {
  if (normalizeSessionFolderName(name) === null) return null;
  let id: string;
  do {
    id = mintShortId("f", SHORT_ID_TIER_S);
  } while (foldersSync.view().folders.some((folder) => folder.id === id));
  foldersSync.mutate("create", { id, name, parent, project, defaults });
  return id;
}

export function renameSessionFolder(id: string, name: string): void {
  if (normalizeSessionFolderName(name) === null) return;
  foldersSync.mutate("rename", { id, name });
}

/** Same optimistic folders outbox, with the exact operation's receipt. */
export function renameSessionFolderAcknowledged(id: string, name: string): Promise<void> {
  if (normalizeSessionFolderName(name) === null) return Promise.reject(new Error("Invalid folder name"));
  return foldersSync.mutateAcknowledged("rename", { id, name });
}

export function moveSessionFolder(id: string, parent: string | null): void {
  if (folderIsWithin(foldersSync.view(), parent, id)) return;
  foldersSync.mutate("move", { id, parent });
}

export function reorderSessionFolders(parent: string | null, order: string[]): void {
  foldersSync.mutate("reorder", { parent, order });
}

export function bindSessionFolderProject(id: string, project: string | null): void {
  foldersSync.mutate("bind", { id, project });
}

export function setSessionFolderDefault(id: string, key: import("../folderDefaults").FolderDefaultKey, value: string | null | undefined): void {
  foldersSync.mutate("defaults", { id, values: value === undefined ? {} : { [key]: value }, inherit: value === undefined ? [key] : [] });
}

/** Save several explicit defaults in one mutation (Create → "Save as defaults"). */
export function setSessionFolderDefaults(id: string, values: import("../folderDefaults").FolderDefaults): void {
  foldersSync.mutate("defaults", { id, values, inherit: [] });
}

/** File sessions into `folder` (`null` = back to the root). */
export function placeSessions(sessionIds: readonly string[], folder: string | null): void {
  if (sessionIds.length === 0) return;
  foldersSync.mutate("place", { session_ids: [...sessionIds], folder });
}

/** Delete a folder; its subfolders and sessions move to its parent, or to the
 *  top level as the new Matrix does it. */
export function removeSessionFolder(id: string, top = false): void {
  foldersSync.mutate("remove", { id, ...(top ? { top } : {}) });
}

/** One bound folder per project label that has none yet: an unbound folder
 *  already named after the project is adopted, otherwise a root folder is
 *  created. Writes no placements, so current and future sessions of each
 *  project file themselves. Returns how many projects gained a folder. */
export function organizeSessionsByProject(): number {
  const plan = planProjectFolders(rt.state.sessions, foldersSync.view());
  for (const { id, project } of plan.bind) bindSessionFolderProject(id, project);
  for (const label of plan.create) createSessionFolder(label, null, label);
  return plan.bind.length + plan.create.length;
}

/** Optimistic rename via the title-sync engine: instant local + send; re-sent on
 *  reconnect (id ⇒ idempotent). Empty title is a no-op (also rejected server). */
export function renameSession(sessionId: string, title: string): void {
  const trimmed = title.trim();
  if (trimmed === "") return;
  if (joinedSession(sessionId)) {
    if (heldReason("session.rename", sessionId)) return;
    void manageSession(sessionId, { kind: "rename", title: trimmed }).catch((error: unknown) => notify(error instanceof Error ? error.message : String(error)));
    return;
  }
  titleSync.mutate("rename", { session_id: sessionId, title: trimmed });
}

export function renameSessionAcknowledged(sessionId: string, title: string): Promise<void> {
  const trimmed = title.trim();
  if (!trimmed) return Promise.reject(new Error("Title cannot be empty"));
  if (joinedSession(sessionId)) return manageSession(sessionId, { kind: "rename", title: trimmed });
  return titleSync.mutateAcknowledged("rename", { session_id: sessionId, title: trimmed });
}

// --- Reorder (drag) ---------------------------------------------------------
// Optimistic via the "order" sync state: apply the new ordering locally (instant
// drag result) + send; the arbiter echoes a `sync_patch` every terminal folds.

export function reorderWorkspaceItems(order: string[]): void {
  workspaceOrderSync.mutate("reorder", { order });
}

export function reorderSessions(order: string[]): void {
  orderSync.mutate("reorder", { order });
}

export function reorderQueue(sessionId: string, order: string[]): void {
  rt.ops.send({ type: "reorder_queue", session_id: sessionId, order });
}

export function reorderDrafts(sessionId: string, order: string[]): void {
  rt.ops.send({ type: "reorder_drafts", session_id: sessionId, order });
}

/** Read the current usage snapshot into the shared store. On failure the
 *  last value stays; the next broadcast or read replaces it. */
export async function loadUsageSnapshot(signal?: AbortSignal): Promise<void> {
  if (signal?.aborted) return;
  if (rt.usageRead) return rt.usageRead;
  const before = rt.state.usage;
  const lifetime = productSessionSignal();
  rt.usageRead = (async () => {
    const usage = await readUsage(lifetime);
    // A pushed start/result is newer than an HTTP read already in flight.
    if (!lifetime.aborted && rt.state.usage === before) setState({ ...rt.state, usage });
  })().finally(() => { rt.usageRead = undefined; });
  return rt.usageRead;
}

/** Ask the Controller to refresh one account (or all). Returns once the
 *  request is accepted; progress and results arrive as broadcasts. */
export async function requestUsageRefresh(accountProvider?: string): Promise<void> {
  const before = rt.state.usage;
  const lifetime = productSessionSignal();
  const usage = await startUsageRefresh(accountProvider);
  if (!lifetime.aborted && rt.state.usage === before) setState({ ...rt.state, usage });
}
