import { reconcileWatchAttention } from "./backgroundTaskSummaries";
import { useCallApprovalSessionIds } from "./callApproval";
import { effectiveSessionFolder, projectFolderIndex } from "./sessionFolders";
import { groupSessionChildren } from "./sessions/sessionChildGroups";
import { useCallback, useEffect, useMemo, useSyncExternalStore } from "react";
import {
  type PeerWatch,
  type PeerWatchSnapshot,
  readPeerWatchSnapshot,
} from "./api/peerWatchesApi";
import { peerWatchReads } from "./peerWatchReads";
import type { SessionAwaiting, SessionMeta } from "./protocol";
import { jsonValueEqual } from "./sessionIdentity";
import { type State, useConnected, useStoreSelector } from "./store";

const EMPTY: readonly PeerWatch[] = [];

const EMPTY_SNAPSHOT: PeerWatchSnapshot = { watches: EMPTY };

interface Subscription {
  snapshot: PeerWatchSnapshot;
  invalidate: () => void;
  listeners: Set<() => void>;
  dispose: () => void;
}

const active = new Map<string, Subscription>();

function start(sessionId: string): Subscription {
  const subscription: Subscription = {
    snapshot: EMPTY_SNAPSHOT,
    invalidate: () => reads.invalidate(),
    listeners: new Set(),
    dispose: () => {
      window.removeEventListener("cowboy:peer-watches-updated", onUpdate);
      reads.dispose();
    },
  };
  let last: PeerWatchSnapshot = EMPTY_SNAPSHOT;
  const reads = peerWatchReads(
    async (signal) => {
      last = await readPeerWatchSnapshot(sessionId, signal);
      return last.watches;
    },
    (watches) => {
      const next = last.watches === watches ? last : EMPTY_SNAPSHOT;
      if (jsonValueEqual(subscription.snapshot, next)) return;
      subscription.snapshot = next;
      for (const listener of subscription.listeners) listener();
    },
  );
  function onUpdate(event: Event): void {
    if ((event as CustomEvent<{ sessionId: string }>).detail.sessionId === sessionId)
      reads.invalidate();
  }
  window.addEventListener("cowboy:peer-watches-updated", onUpdate);
  reads.invalidate();
  return subscription;
}

function listen(sessionId: string, listener: () => void): () => void {
  const subscription = active.get(sessionId) ?? start(sessionId);
  active.set(sessionId, subscription);
  subscription.listeners.add(listener);
  return () => {
    subscription.listeners.delete(listener);
    if (subscription.listeners.size === 0) {
      active.delete(sessionId);
      subscription.dispose();
    }
  };
}

const childrenCache = new WeakMap<
  readonly SessionMeta[],
  WeakMap<State["sessionFolders"], Map<string, SessionMeta[]>>
>();

function peerChildren(state: State): Map<string, SessionMeta[]> {
  let byFolders = childrenCache.get(state.sessions);
  if (!byFolders) {
    byFolders = new WeakMap();
    childrenCache.set(state.sessions, byFolders);
  }
  const cached = byFolders.get(state.sessionFolders);
  if (cached) return cached;
  const projects = projectFolderIndex(state.sessionFolders);
  const folders = new Map(
    state.sessions.map((session) => [
      session.id,
      effectiveSessionFolder(session, state.sessionFolders, projects),
    ]),
  );
  const { childrenByParent } = groupSessionChildren(state.sessions, folders);
  byFolders.set(state.sessionFolders, childrenByParent);
  return childrenByParent;
}

let parsedCalls: { key: string; ids: ReadonlySet<string> } | undefined;

function callIdSet(calls: string): ReadonlySet<string> {
  if (parsedCalls?.key !== calls) {
    parsedCalls = { key: calls, ids: new Set<string>(JSON.parse(calls)) };
  }
  return parsedCalls.ids;
}

export function peerWatchSignature(
  state: State,
  sessionId: string,
  calls: string,
  watches: readonly PeerWatch[],
): string {
  const childrenByParent = peerChildren(state);
  const callIds = callIdSet(calls);
  const ids = new Set([
    ...(childrenByParent.get(sessionId) ?? []).map((child) => child.id),
    ...watches.map((watch) => watch.target),
  ]);
  return JSON.stringify(
    [...ids].sort().map((id) => {
      const child = state.sessionsById.get(id);
      return [id, child?.status, child?.attention, callIds.has(id)];
    }),
  );
}

export function usePeerWatchSnapshot(sessionId: string): PeerWatchSnapshot {
  const connected = useConnected();
  const subscribe = useCallback(
    (listener: () => void) => (connected && sessionId ? listen(sessionId, listener) : () => {}),
    [connected, sessionId],
  );
  const snapshot = useCallback(
    () => (connected ? (active.get(sessionId)?.snapshot ?? EMPTY_SNAPSHOT) : EMPTY_SNAPSHOT),
    [connected, sessionId],
  );
  const result = useSyncExternalStore(subscribe, snapshot, () => EMPTY_SNAPSHOT);
  const calls = useCallApprovalSessionIds();
  const signature = useStoreSelector((state) =>
    peerWatchSignature(state, sessionId, calls, result.watches),
  );
  useEffect(() => {
    if (connected) active.get(sessionId)?.invalidate();
  }, [connected, sessionId, signature]);
  return result;
}

export function usePeerWatches(sessionId: string): readonly PeerWatch[] {
  const { watches } = usePeerWatchSnapshot(sessionId);
  const calls = useCallApprovalSessionIds();
  // Reconcile only the watched rows against the live session list. Cached
  // replicas cannot prove that an owner input has cleared.
  const targets = useStoreSelector(
    (state) =>
      state.connected && state.sessionsSource === "live"
        ? watches.map((watch) => state.sessionsById.get(watch.target))
        : null,
    (previous, next) =>
      previous === next ||
      (previous !== null &&
        next !== null &&
        previous.length === next.length &&
        previous.every((target, index) => target === next[index])),
  );
  return useMemo(() => {
    if (!targets || !watches.length) return watches;
    const ids = callIdSet(calls);
    const reconciled = watches.map((watch, index) =>
      reconcileWatchAttention(watch, targets[index], true, ids),
    );
    return reconciled.every((watch, index) => watch === watches[index]) ? watches : reconciled;
  }, [watches, targets, calls]);
}

export function useLiveAwaiting(
  awaiting: SessionAwaiting | undefined,
): SessionAwaiting | undefined {
  // Rows without a watch must not render for a reconnect.
  return useStoreSelector((state) => (state.connected ? awaiting : undefined));
}
