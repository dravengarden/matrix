import { useEffect, useMemo, useRef } from "react";
import { currentCallApproval, useCallApprovalRevisions } from "../../callApproval";
import { useInstallRequests } from "../../installRequest";
import type { Envelope, SessionMeta } from "../../protocol";
import { sidebarParentId } from "../../sessions/sessionChildGroups";
import { peekSession, type State, useStoreSelector } from "../../store";
import {
  type AttentionRequest,
  attentionOwner,
  callAttention,
  installAttention,
  permissionsForOwner,
  sessionAttentionCount,
  sessionCanWait,
  unavailableAttention,
} from "./attentionRequests";
import { createAttentionOrder } from "./attentionQueue";
import { useServices } from "../../services";

interface PermissionProjection {
  requests: readonly AttentionRequest[];
  pins: readonly string[];
  sessions: readonly SessionMeta[];
}

function sameRequest(a: AttentionRequest, b: AttentionRequest): boolean {
  return (
    a.key === b.key &&
    a.count === b.count &&
    a.risk === b.risk &&
    a.subject === b.subject &&
    a.owner.who === b.owner.who &&
    a.owner.where === b.owner.where &&
    a.owner.provider === b.owner.provider &&
    a.owner.providerVersion === b.owner.providerVersion &&
    a.owner.providerDigest === b.owner.providerDigest &&
    ((a.kind !== "permission" && a.kind !== "question") ||
      ((b.kind === "permission" || b.kind === "question") &&
        a.summaryAuthoritative === b.summaryAuthoritative))
  );
}

function sameRequests(a: readonly AttentionRequest[], b: readonly AttentionRequest[]): boolean {
  return a.length === b.length && a.every((row, index) => sameRequest(row, b[index]!));
}

/** Don't derive every conversation on every store notification. Live
 * SessionMeta.attention tells us whose pending details need recovering even
 * when the MRU tail cache evicted that session. A visible pane is also read
 * from its own timeline (legacy Controllers may omit the summary). */
export function createPermissionProjection() {
  const seenSummary = new Set<string>();
  const cache = new WeakMap<Envelope[], { owner: string; requests: AttentionRequest[] }>();
  return (
    state: State,
    visible: ReadonlySet<string>,
    onlySession?: string,
  ): PermissionProjection => {
    const requests: AttentionRequest[] = [];
    const pins: string[] = [];
    const sessions = state.sessions.filter(
      (session) => !session.closing && session.trashed_at_ms === undefined,
    );
    if (state.sessionsSource !== "live") return { requests, pins, sessions: [] };
    for (const session of sessions) {
      if ((onlySession && session.id !== onlySession) || !sessionCanWait(session)) continue;
      const count = sessionAttentionCount(session);
      if (session.attention !== undefined) seenSummary.add(session.id);
      if (count === 0 && !visible.has(session.id)) continue;
      if (count > 0) pins.push(session.id);
      const parentId = sidebarParentId(session);
      const owner = attentionOwner(
        session.id,
        session,
        parentId ? state.sessionsById.get(parentId) : undefined,
      );
      const timeline = state.timelines.get(session.id);
      const source = state.transcriptSources.get(session.id);
      let details: readonly AttentionRequest[] = [];
      if (timeline && source?.source === "live") {
        const ownerKey = JSON.stringify(owner);
        const known = cache.get(timeline);
        if (known?.owner === ownerKey) details = known.requests;
        else {
          details = permissionsForOwner(owner, timeline);
          cache.set(timeline, { owner: ownerKey, requests: [...details] });
        }
      }
      const authoritative = seenSummary.has(session.id);
      // Native reconciliation can retire a request without a matching row
      // in a cached tail. If the live count contradicts those details,
      // don't guess which of the old options still belongs to a waiter.
      if (authoritative && details.length > count) details = [];
      if (authoritative)
        details = details.map((request) =>
          request.kind === "permission" || request.kind === "question"
            ? { ...request, summaryAuthoritative: true }
            : request,
        );
      // The summary is not an actionable request; if details are missing,
      // draw a route to the owner, never manufacture allow/decline options.
      requests.push(...details);
      const missing = count - details.length;
      if (missing > 0) requests.push(unavailableAttention(owner, missing));
    }
    return { requests, pins, sessions };
  };
}

function sameProjection(a: PermissionProjection, b: PermissionProjection): boolean {
  // Session metadata unrelated to input does not repaint the stage.
  return (
    sameRequests(a.requests, b.requests) &&
    a.pins.length === b.pins.length &&
    a.pins.every((id, i) => id === b.pins[i]) &&
    a.sessions.length === b.sessions.length &&
    a.sessions.every((s, i) => {
      const t = b.sessions[i]!;
      return (
        s.id === t.id &&
        s.status === t.status &&
        s.closing === t.closing &&
        s.trashed_at_ms === t.trashed_at_ms &&
        s.title === t.title &&
        sidebarParentId(s) === sidebarParentId(t) &&
        s.provider === t.provider &&
        s.provider_version === t.provider_version &&
        s.provider_generation_digest === t.provider_generation_digest &&
        s.machine_id === t.machine_id &&
        s.workspace_name === t.workspace_name &&
        s.cwd === t.cwd
      );
    })
  );
}

/** Pin only waiting sessions. This is the existing non-opening transcript
 * hydration path (no Worker revival and no independent poll). Reconnect
 * repairs these tails via the same store machinery as a peeked reader. */
function useWaitingTails(ids: readonly string[]): void {
  const leases = useRef(new Map<string, () => void>());
  useEffect(() => {
    const next = new Set(ids);
    for (const [id, release] of leases.current) {
      if (!next.has(id)) {
        release();
        leases.current.delete(id);
      }
    }
    for (const id of next) {
      if (!leases.current.has(id)) leases.current.set(id, peekSession(id));
    }
  }, [ids]);
  useEffect(
    () => () => {
      for (const release of leases.current.values()) release();
      leases.current.clear();
    },
    [],
  );
}

/** Used once by the stage, not once per pane. The single-session legacy
 * dock uses the same hook scoped to its session. */
export function useAttentionSources(visible: readonly string[], onlySession?: string) {
  const { clock } = useServices();
  const select = useMemo(createPermissionProjection, []);
  const visibleSet = useMemo(() => new Set(visible), [visible]);
  const projection = useStoreSelector(
    (state) => select(state, visibleSet, onlySession),
    sameProjection,
  );
  useWaitingTails(projection.pins);
  const callIds = useCallApprovalRevisions();
  const sessions = new Map(projection.sessions.map((session) => [session.id, session]));
  const calls = (JSON.parse(callIds) as [string, unknown][]).flatMap(([id]) => {
    const session = sessions.get(id);
    const approval = currentCallApproval(id, clock.now());
    if (!session || !sessionCanWait(session) || !approval || (onlySession && id !== onlySession))
      return [];
    const parent = sidebarParentId(session);
    const owner = attentionOwner(id, session, parent ? sessions.get(parent) : undefined);
    return [callAttention(owner, approval)];
  });
  const installs = useInstallRequests().flatMap((card) => {
    const session = sessions.get(card.session);
    if (!session || (onlySession && card.session !== onlySession)) return [];
    const parent = sidebarParentId(session);
    const owner = attentionOwner(card.session, session, parent ? sessions.get(parent) : undefined);
    return [installAttention(owner, card)];
  });
  const raw = [...projection.requests, ...calls, ...installs];
  const order = useRef(createAttentionOrder());
  const last = useRef<{
    raw: readonly AttentionRequest[];
    ordered: ReturnType<ReturnType<typeof createAttentionOrder>>;
  } | null>(null);
  if (!last.current || !sameRequests(last.current.raw, raw))
    last.current = { raw, ordered: order.current(raw, clock.now()) };
  return last.current.ordered;
}
