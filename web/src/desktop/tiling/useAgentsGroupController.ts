import { desktopRootKey } from "../desktopTabWorkingSet";
import { callConversationId } from "../../managedCalls";
import type { SessionMeta } from "../../protocol";
import { useCallApprovalSessionIds } from "../../callApproval";
import { useStoreSelector } from "../../store";
import { useEffect, useMemo, useRef, useState } from "react";
import { sidebarParentId } from "../../sessions/sessionChildGroups";
import { setSessionSidebarDetached } from "../../api/sessionDetachApi";
import { useBackgroundTasks, type BackgroundTasks } from "../../useBackgroundTasks";
import { notify, currentSessions } from "../../store";
import type { PaneSlotId } from "../stage/tilingStore";
import { useStageFleetSnapshot } from "./stageFleet";
import { useDesktopStage } from "./stageContext";
import {
  agentPinned,
  agentTab,
  childKeyOf,
  closeAgentTabs,
  toggleAgentTabPin,
  activeTab,
  sessionAvailable,
  writableSession,
} from "./stageModel";
import { projectAgents, stepAgent, visibleAgents, type StageAgent } from "./agentsModel";
import type { DesktopStageController } from "./useDesktopStageController";
import { registerDesktopTasksHost } from "../../tasks/taskEvents";
import { useDesktopAttention } from "../attention";

export function detachableSession(
  stage: DesktopStageController,
  paneId = stage.state.focusedPaneId,
) {
  const surface = activeTab(stage.state, paneId)?.surface;
  const session = surface?.kind === "session" ? stage.sessions.get(surface.sessionId) : undefined;
  return sessionAvailable(session) &&
    session.id !== stage.root?.id &&
    writableSession(session) &&
    !session.swarm_member_id &&
    !session.sidebar_detached &&
    sidebarParentId(session)
    ? session
    : null;
}

export function useStageDetach(stage: DesktopStageController) {
  const [busy, setBusy] = useState(false);
  const inFlight = useRef(new Set<string>());
  const latest = useRef(stage);
  latest.current = stage;
  return {
    busy,
    detach: async (id: string) => {
      const current = currentSessions().find((session) => session.id === id);
      if (
        !sessionAvailable(current) ||
        !writableSession(current) ||
        current.swarm_member_id ||
        current.sidebar_detached ||
        !sidebarParentId(current) ||
        inFlight.current.has(id)
      )
        return;
      inFlight.current.add(id);
      setBusy(true);
      const origin = latest.current.rootKey;
      try {
        await setSessionSidebarDetached(id);
        if (latest.current.rootKey === origin) {
          // A detach is placement only; keep provenance and the worker. The
          // usual top-level route opens the newly standalone session.
          latest.current.nav.pick(id, true);
        }
        notify(`Detached ${current.title}`, "info");
      } catch (error) {
        notify(error instanceof Error ? error.message : "Could not detach session", "warning");
      } finally {
        inFlight.current.delete(id);
        setBusy(inFlight.current.size > 0);
      }
    },
  };
}

const noClearedAgents = new Map<string, string>();

// The sessions map also changes for unrelated workspace activity. Retain
// the roster if its visible facts and task identities did not change.
export function sameAgentRoster(previous: readonly StageAgent[], next: readonly StageAgent[]) {
  return (
    previous.length === next.length &&
    previous.every((a, i) => {
      const b = next[i]!;
      return (
        a.key === b.key &&
        a.title === b.title &&
        a.detail === b.detail &&
        a.section === b.section &&
        a.state === b.state &&
        a.glyphStatus === b.glyphStatus &&
        a.sessionId === b.sessionId &&
        a.provider === b.provider &&
        a.providerVersion === b.providerVersion &&
        a.providerDigest === b.providerDigest &&
        a.task === b.task &&
        a.detailTask === b.detailTask &&
        a.detailPrefix === b.detailPrefix &&
        a.finishedMarker === b.finishedMarker &&
        a.surface.kind === b.surface.kind &&
        a.surface.sessionId === b.surface.sessionId &&
        (a.surface.kind === "session" ||
          (b.surface.kind !== "session" && a.surface.itemId === b.surface.itemId))
      );
    })
  );
}

export function useAgentsGroupController(parentId: string) {
  const stage = useDesktopStage();
  const attention = useDesktopAttention();
  const stageRef = useRef(stage);
  stageRef.current = stage;
  const attentionRef = useRef(attention);
  attentionRef.current = attention;
  const background = useBackgroundTasks(parentId);
  useEffect(() => (parentId ? registerDesktopTasksHost(parentId) : undefined), [parentId]);
  const [clearedByParent, setClearedByParent] = useState(
    new Map<string, ReadonlyMap<string, string>>(),
  );
  // Index once per fleet, including detached task targets via direct lookup.
  const fleet = useStageFleetSnapshot(stage.fleet);
  const groups = useMemo(() => {
    const roots = new Map<string, SessionMeta[]>();
    for (const session of fleet.values()) {
      const root = desktopRootKey(session.id, stage.parents);
      const group = roots.get(root);
      if (group) group.push(session);
      else roots.set(root, [session]);
    }
    return roots;
  }, [fleet, stage.parents]);
  const sessions = useMemo(() => {
    const group = new Set(groups.get(parentId));
    const include = (id?: string | null) => {
      const session = id && fleet.get(id);
      if (session) group.add(session);
    };
    include(parentId);
    for (const task of background.tasks) {
      include(task.watch?.target);
      include(task.unified?.child_session_id);
      if (task.call) include(callConversationId(task.call));
    }
    return [...group];
  }, [groups, fleet, parentId, background.tasks]);
  const calls = useCallApprovalSessionIds();
  const callIds = useMemo(() => new Set<string>(JSON.parse(calls)), [calls]);
  const authoritative = useStoreSelector(
    (state) => state.connected && state.sessionsSource === "live",
  );
  const projected = useMemo(
    () => projectAgents(parentId, sessions, background.tasks, callIds, authoritative, null, stage.parents),
    [parentId, sessions, background.tasks, callIds, authoritative, stage.parents],
  );
  const roster = useRef(projected);
  if (roster.current !== projected && !sameAgentRoster(roster.current, projected))
    roster.current = projected;
  const all = roster.current;
  const cleared = clearedByParent.get(parentId) ?? noClearedAgents;
  useEffect(() => {
    const resumed = all.filter(
      (agent) => agent.finishedMarker === undefined && cleared.has(agent.key),
    );
    if (!resumed.length) return;
    setClearedByParent((previous) => {
      const next = new Map(previous);
      const markers = new Map(next.get(parentId));
      for (const agent of resumed) markers.delete(agent.key);
      next.set(parentId, markers);
      return next;
    });
  }, [all, cleared, parentId]);
  const rows = useMemo(() => visibleAgents(all, cleared), [all, cleared]);
  const selected = childKeyOf(stage.focusedTab);
  return useMemo(() => {
    const pick = (pane: PaneSlotId, agent: StageAgent) => {
      attentionRef.current?.cancelAutoReturn();
      stageRef.current.showTab(
        pane,
        agentTab(stageRef.current.tiling.get(), agent.key, agent.surface),
      );
      stageRef.current.setAgentsPane(null);
    };
    const togglePin = (pane: PaneSlotId, agent: StageAgent) => {
      attentionRef.current?.cancelAutoReturn();
      pick(pane, agent);
      stageRef.current.nav.manualUpdate((current) => toggleAgentTabPin(current, agent.key));
      stageRef.current.setAgentsPane(null);
    };
    const clearFinished = () => {
      const state = stageRef.current.tiling.get();
      // Calls leave the actual ledger only through DesktopCallCleanup's
      // explicit ended-row selection. Others are hidden locally, never killed.
      const eligible = rows.filter(
        (row) =>
          row.finishedMarker !== undefined && !row.task?.call && !agentPinned(state, row.key),
      );
      if (eligible.length === 0) return;
      setClearedByParent((previous) => {
        const next = new Map(previous);
        const markers = new Map(next.get(parentId));
        for (const row of eligible) markers.set(row.key, row.finishedMarker!);
        next.set(parentId, markers);
        return next;
      });
      stageRef.current.nav.manualUpdate((current) =>
        closeAgentTabs(current, new Set(eligible.map((row) => row.key))),
      );
      notify(`Cleared ${eligible.length} finished agents from this list`, "info");
    };
    return {
      all,
      rows,
      background,
      selected,
      parentId,
      pick,
      togglePin,
      clearFinished,
      step: (dir: -1 | 1) => {
        const current = stageRef.current.tiling.get();
        const next = stepAgent(rows, childKeyOf(activeTab(current)), dir);
        if (next) pick(current.focusedPaneId, next);
      },
    };
  }, [all, rows, background, selected, parentId]);
}

export type AgentsGroupController = ReturnType<typeof useAgentsGroupController>;
export type { BackgroundTasks };
