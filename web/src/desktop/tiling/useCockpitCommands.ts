import { BTW_OPEN, openBtw } from "../../btw/btwActions";
import { pinnedDocId } from "../../pinnedDocs/model";
import { movePinnedDocInStage } from "./usePinnedStageRoutes";
import { openBackgroundLineAgents, revealBackgroundWork } from "../../backgroundWorkNavigation";
import { focusedSubagentStop, SUBAGENT_STOP_KEY } from "../../subagents";
import { useEffect, useMemo, useRef, useState } from "react";
import { useDesktopCommandActions, type DesktopCommand } from "../commands/DesktopCommandProvider";
import { useDesktopLeaderOptional } from "../commands/leaderContext";
import { buildWorkspaceCommands, type CommandHostState } from "../commands/workspaceCommands";
import {
  buildJumplistCommands,
  buildStageShortcutCommands,
} from "../commands/stageShortcutCommands";
import { desktopLeaderSequence, DESKTOP_WORKSPACE_KEYS } from "../commands/workspaceShortcuts";
import { STAGE_LEADER_EVENT } from "../commands/desktopKeyOwnership";
import { spatialHintJumpCommand } from "../commands/spatialHintJump";
import { navigatorViewCommands, openNavigatorViewMenu } from "../sidebar/navigatorViewCommands";
import { useDesktopWorkspace } from "../DesktopWorkspaceController";
import { useDesktopInsertCommand } from "../editorInsert";
import { useDesktopAttention } from "../attention";
import { type DesktopSwitcherList, desktopSwitcherItems } from "../commands/desktopSwitcher";
import { useDoubleShift } from "../commands/doubleShift";
import type { DesktopRecentItem } from "../sessionVisits";
import { desktopJumplist } from "../sessionVisits";
import { useDesktopStage } from "./stageContext";
import { useOptionalAgentsGroup } from "./agentsContext";
import { useStageLegacyRoutes } from "./useStageLegacyRoutes";
import { detachableSession, useStageDetach } from "./useAgentsGroupController";
import { activeTab, childKeyOf, mainTab, agentPinned, showWorkTab, stageSessionTab } from "./stageModel";
import { focusStageSplitter } from "./useStageSplitter";
import { runShellAction, useShellActions } from "./useStageResilience";
import { resolveShellAction } from "../shell/shellActionBindings";
import { getTranscriptVimStatus } from "../reader/transcriptVimSelectStore";
import { useAgentStepKeys } from "./useAgentStepKeys";

const REPLACED = new Set([
  "session.new",
  "sessions.view.workspace",
  "sessions.view.automations",
  "sessions.view.trash",
  "workspace.focusSessions",
  "workspace.focusPrompt",
  "workspace.focusConversation",
  "workspace.toggleSessions",
  "workspace.togglePrompt",
  "workspace.toggleConversation",
  "workspace.toggleZoom",
  "workspace.expandAllPanes",
  "workspace.enterResize",
  "prompt.focusCalls",
  "conversation.toggleFollow",
  "jumplist.back",
  "jumplist.forward",
  "sync.retry",
  "update.reload",
  "settings.open",
]);

export interface CockpitCommandOptions {
  onNewSession: () => void;
  onOpenSettings: () => void;
  recent: readonly DesktopRecentItem[];
  onRenameSession?: (() => void) | undefined;
}

export function useCockpitCommands(options: CockpitCommandOptions) {
  const { register, execute } = useDesktopCommandActions();
  const stage = useDesktopStage();
  const workspace = useDesktopWorkspace();
  const attention = useDesktopAttention();
  const agents = useOptionalAgentsGroup();
  const routes = useStageLegacyRoutes();
  const detach = useStageDetach(stage);
  const shell = useShellActions();
  const leader = useDesktopLeaderOptional();
  const steps = useAgentStepKeys(agents);
  const [paletteScope, setPaletteScope] = useState<"all" | "sessions" | null>(null);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [recentOpen, setRecentOpen] = useState(false);
  const [switcher, setSwitcher] = useState<DesktopSwitcherList | null>(null);
  const pick = (key: string) => {
    attention?.cancelAutoReturn();
    stage.nav.pick(key);
  };
  const focusPrompt = () => {
    stage.revealPrompt();
    requestAnimationFrame(() => workspace.focusRegion("prompt.composer"));
  };
  useDoubleShift(
    () => setSwitcher(desktopSwitcherItems(attention?.partition.banner ?? [], options.recent)),
    () => workspace.mode === "normal",
  );
  useDesktopInsertCommand(stage.standalone, focusPrompt);
  const host: CommandHostState = {
    workspace,
    draftOpen: stage.standalone,
    moveFocusedPinnedDoc: () => {
      const surface = stage.focusedTab?.surface;
      const id = workspace.focusedRegion === "cockpit.doc"
        ? pinnedDocId(stage.rootKey) ?? (surface?.kind === "pinned_doc" ? surface.itemId : undefined)
        : undefined;
      if (!id) return false;
      movePinnedDocInStage(stage, id);
      return true;
    },
    onNewSession: options.onNewSession,
    onOpenSettings: options.onOpenSettings,
    recent: options.recent,
    onOpenRecent: pick,
    onRenameSession: options.onRenameSession,
    leader,
    openPalette: (scope = "all") => setPaletteScope(scope),
    openShortcuts: () => setShortcutsOpen(true),
    openRecentDialog: () => setRecentOpen(true),
    openRecent: pick,
  };
  const hostRef = useRef(host);
  hostRef.current = host;
  const live = useRef({ stage, workspace, attention, agents, shell, routes, detach, focusPrompt });
  live.current = { stage, workspace, attention, agents, shell, routes, detach, focusPrompt };
  useEffect(() => {
    // A pinned Prompt can ask from a different tab. Reveal its Conversation
    // without scheduling the usual slot focus over the popup input.
    const reveal = (event: Event) => {
      const id = (event as CustomEvent<string>).detail;
      const { stage, attention } = live.current;
      const session = stage.sessions.get(id);
      if (!stage.root || !session) return;
      attention?.cancelAutoReturn();
      if (stage.visibleAttentionPanes.some((pane) => pane.sessionId === id)) return;
      const root = stage.root.id;
      stage.nav.manualUpdate((state) =>
        showWorkTab(state, state.focusedPaneId, stageSessionTab(state, session, root, stage.parents)),
      );
    };
    window.addEventListener(BTW_OPEN, reveal);
    return () => window.removeEventListener(BTW_OPEN, reveal);
  }, []);
  const commands = useMemo(
    () => [
      ...buildWorkspaceCommands(hostRef).filter((command) => !REPLACED.has(command.id)),
      ...buildCockpitCommands(live, hostRef),
    ],
    [stage.standalone],
  );
  useEffect(() => {
    const releases = commands.map(register);
    return () => releases.forEach((release) => release());
  }, [commands, register]);
  useEffect(() => {
    // Older Plan buttons dispatch the pointer action as "wp". The keyboard
    // path now belongs to Fold Prompt; never register a second WP binding.
    const openPlan = (event: Event) => {
      if (
        (event as CustomEvent<{ chord?: string }>).detail?.chord === "wp" &&
        execute("stage.wo", { anyScope: true })
      )
        event.preventDefault();
    };
    window.addEventListener(STAGE_LEADER_EVENT, openPlan);
    return () => window.removeEventListener(STAGE_LEADER_EVENT, openPlan);
  }, [execute]);
  return {
    // The shared overlay owner registers this command once, including during shell handoff.
    spatialHintCommand: spatialHintJumpCommand,
    steps,
    pick,
    paletteScope,
    setPaletteScope,
    shortcutsOpen,
    setShortcutsOpen,
    recentOpen,
    setRecentOpen,
    switcher,
    closeSwitcher: () => setSwitcher(null),
  };
}

type Live = React.MutableRefObject<{
  stage: ReturnType<typeof useDesktopStage>;
  workspace: ReturnType<typeof useDesktopWorkspace>;
  attention: ReturnType<typeof useDesktopAttention>;
  agents: ReturnType<typeof useOptionalAgentsGroup>;
  shell: ReturnType<typeof useShellActions>;
  routes: ReturnType<typeof useStageLegacyRoutes>;
  detach: ReturnType<typeof useStageDetach>;
  focusPrompt: () => void;
}>;

function leaderCommand(
  id: string,
  title: string,
  path: string,
  run: () => void,
  when?: () => boolean,
): DesktopCommand {
  return {
    id,
    title,
    group: "Workspace",
    sequence: desktopLeaderSequence(path),
    leaderAnywhere: true,
    run,
    ...(when ? { when } : {}),
  };
}

function tilingCommands(live: Live): DesktopCommand[] {
  const s = () => live.current.stage;
  const session = () => !!s().root && !s().root?.system;
  const cancel = () => live.current.attention?.cancelAutoReturn();
  const manual = (run: () => void) => () => {
    cancel();
    run();
  };
  return buildStageShortcutCommands({
    wl1: { when: session, run: manual(() => s().setLayout("1")) },
    wl2: { when: session, run: manual(() => s().setLayout("1x2")) },
    wl3: { when: session, run: manual(() => s().setLayout("2x1")) },
    wl4: { when: session, run: manual(() => s().setLayout("1+2")) },
    wl5: { when: session, run: manual(() => s().setLayout("2x2")) },
    wz: { when: session, run: manual(() => s().toggleZoom()) },
    wm: { when: () => s().visiblePanes.length > 1, run: manual(() => s().swapPane()) },
    wx: { when: session, run: manual(() => s().closePane()) },
    wd: {
      when: () => !live.current.detach.busy && !!detachableSession(s()),
      run: () => {
        const child = detachableSession(s());
        if (child) {
          cancel();
          void live.current.detach.detach(child.id);
        }
      },
    },
    wn: { when: session, run: () => s().setNewTabPane(s().state.focusedPaneId) },
    wo: {
      when: session,
      run: manual(() => {
        const owner = s().focusedTab?.surface.sessionId ?? s().root!.id;
        s().showTab(s().state.focusedPaneId, {
          id: `plan:${owner}`,
          surface: { kind: "plan", sessionId: owner, itemId: "plan" },
        });
      }),
    },
    wt: {
      when: () => s().prompt.targets.length > 0 || s().prompt.state.pinned,
      run: () => {
        s().revealPrompt();
        s().setMenu("target");
      },
    },
    uz: { run: manual(() => s().toggleZen()) },
  });
}

function revealStageBackgroundWork(stage: Live["current"]["stage"]): void {
  const id = stage.prompt.bound?.sessionId ?? stage.focusedTab?.surface.sessionId ?? stage.root?.id;
  const pane = document.querySelector(`[data-desktop-stage-pane="${CSS.escape(String(stage.state.focusedPaneId))}"]`);
  if (id && !revealBackgroundWork(id, pane ?? document)) openBackgroundLineAgents(id);
}

function btwCommand(live: Live): DesktopCommand {
  const target = () => {
    const { stage, workspace } = live.current;
    const prompt = workspace.focusedPane === "prompt" && stage.prompt.bound?.sessionId;
    const id = prompt || stage.focusedTab?.surface.sessionId || stage.root?.id;
    return id ? stage.sessions.get(id) : undefined;
  };
  return leaderCommand("workspace.btw", "Ask a side question", DESKTOP_WORKSPACE_KEYS.btw, () => {
    const session = target();
    if (session) openBtw(session.id);
  }, () => target()?.btw?.supported === true);
}

function buildCockpitCommands(
  live: Live,
  host: React.MutableRefObject<CommandHostState>,
): DesktopCommand[] {
  const s = () => live.current.stage;
  const session = () => !!s().root && !s().root?.system;
  const cancel = () => live.current.attention?.cancelAutoReturn();
  const manual = (run: () => void) => () => {
    cancel();
    run();
  };
  return [
    ...tilingCommands(live),
    btwCommand(live),
    leaderCommand("session.new", "New Session", DESKTOP_WORKSPACE_KEYS.newSession, () =>
      host.current.onNewSession(),
    ),
    ...navigatorViewCommands((view) => s().revealSidebar(view)),
    leaderCommand(
      "sessions.viewMenu",
      "Sidebar view",
      DESKTOP_WORKSPACE_KEYS.sessionsViewMenu,
      () => openNavigatorViewMenu(s().geometry.sidebarW > 0, s().revealSidebar),
    ),
    ...buildJumplistCommands(
      {
        when: () => desktopJumplist().get().back.length > 0,
        run: () => {
          cancel();
          s().nav.jump(-1);
        },
      },
      {
        when: () => desktopJumplist().get().forward.length > 0,
        run: () => {
          cancel();
          s().nav.jump(1);
        },
      },
    ),
    leaderCommand(
      "stage.layoutZen",
      "Stage Zen",
      "WLZ",
      manual(() => s().toggleZen()),
    ),
    leaderCommand(
      "workspace.focusSessions",
      "Focus Sessions",
      DESKTOP_WORKSPACE_KEYS.focusSessions,
      () => s().revealSidebar(),
    ),
    {
      id: "workspace.focusPrompt",
      title: "Focus Prompt / Draft (keep mode)",
      group: "Workspace",
      run: () => live.current.focusPrompt(),
      when: () => s().hasPrompt || s().standalone,
    },
    leaderCommand(
      "workspace.focusConversation",
      "Show Main conversation",
      DESKTOP_WORKSPACE_KEYS.focusConversation,
      manual(() => {
        if (s().root) s().showTab(s().state.focusedPaneId, mainTab(s().root!.id));
      }),
      () => !!s().root,
    ),
    leaderCommand(
      "workspace.toggleSessions",
      "Fold / expand Sessions",
      DESKTOP_WORKSPACE_KEYS.toggleSessions,
      manual(() => s().toggleSidebar()),
    ),
    leaderCommand(
      "workspace.togglePrompt",
      "Fold / expand Prompt",
      DESKTOP_WORKSPACE_KEYS.togglePrompt,
      () => {
        if (s().geometry.promptW > 0) s().togglePrompt();
        else live.current.focusPrompt();
      },
      () => s().hasPrompt,
    ),
    leaderCommand(
      "workspace.toggleConversation",
      "Zoom Work Stage",
      DESKTOP_WORKSPACE_KEYS.toggleConversation,
      manual(() => s().toggleZoom()),
      session,
    ),
    leaderCommand(
      "workspace.expandAllPanes",
      "Restore shell chrome",
      DESKTOP_WORKSPACE_KEYS.expandAllPanes,
      () => s().expandChrome(),
    ),
    leaderCommand("workspace.enterResize", "Resize layout", DESKTOP_WORKSPACE_KEYS.resize, () =>
      focusStageSplitter(
        live.current.workspace.focusedPane === "sessions"
          ? "sidebar"
          : live.current.workspace.focusedPane === "prompt"
            ? "prompt"
            : "columns",
      ),
    ),
    leaderCommand(
      "prompt.focusCalls",
      "Focus Background Line / Agents",
      DESKTOP_WORKSPACE_KEYS.focusCalls,
      () => revealStageBackgroundWork(s()),
      session,
    ),
    leaderCommand(
      "agents.return",
      "Return pinned agent to Agents",
      "GP",
      () => {
        const key = childKeyOf(activeTab(s().tiling.get()));
        const agent = live.current.agents?.all.find((row) => row.key === key);
        if (agent) live.current.agents?.togglePin(s().state.focusedPaneId, agent);
      },
      () => {
        const key = childKeyOf(s().focusedTab);
        return key !== null && agentPinned(s().state, key);
      },
    ),
    leaderCommand(
      "review.open",
      "Review code",
      DESKTOP_WORKSPACE_KEYS.review,
      () => live.current.routes.showReview(),
      session,
    ),
    leaderCommand(
      "review.focus",
      "Focus Review",
      DESKTOP_WORKSPACE_KEYS.focusReview,
      () => live.current.workspace.focusRegion("review.document"),
      () => s().focusedTab?.surface.kind === "review",
    ),
    ...shellCommands(live, host),
    reviewSwitcherCommand(live, host),
    ...readerCommands(live),
  ];
}

function reviewSwitcherCommand(live: Live, host: React.MutableRefObject<CommandHostState>): DesktopCommand {
  return {
    id: "workspace.reviewSwitcher",
    title: "Switch spec or pinned document",
    group: "Review",
    sequence: desktopLeaderSequence("F"),
    regions: ["conversation.transcript", "cockpit.doc", "topbar.controls"],
    // The Artifacts tab has its own file switcher on this key.
    fallback: true,
    when: () => !!(live.current.stage.root || pinnedDocId(live.current.stage.rootKey)) &&
      !document.activeElement?.closest("[data-artifact-browser]"),
    run: () => host.current.openPalette("all"),
  };
}

function click(selector: string) {
  document.querySelector<HTMLElement>(selector)?.click();
}

function shellCommands(
  live: Live,
  host: React.MutableRefObject<CommandHostState>,
): DesktopCommand[] {
  const shell = () => live.current.shell;
  return [
    {
      id: "topbar.reload",
      title: "Reload focused session runtime",
      group: "Top Bar",
      shortcut: "L",
      sequence: desktopLeaderSequence("TL"),
      regions: ["topbar.controls"],
      leaderAnywhere: true,
      when: () => {
        const stage = live.current.stage;
        const id = activeTab(stage.tiling.get())?.surface.sessionId;
        return !!id && stage.fleet.get().has(id) && !stage.fleet.get().get(id)?.system;
      },
      run: () => live.current.stage.reloadPane(),
    },
    {
      id: "topbar.reauthenticate",
      title: "Verify Product Session",
      group: "Top Bar",
      shortcut: "A",
      sequence: desktopLeaderSequence("TA"),
      regions: ["topbar.controls"],
      leaderAnywhere: true,
      when: () => !!document.querySelector("[data-desktop-topbar-action='reauth']:not(:disabled)"),
      run: () =>
        runShellAction(shell(), "␣TA", () => click("[data-desktop-topbar-action='reauth']")),
    },

    leaderCommand(
      "sync.retry",
      "Retry sync or held delivery",
      ".",
      () => {
        const row = document.activeElement?.closest("[data-cockpit-held-row]");
        const button = row?.querySelector<HTMLButtonElement>("[data-held-retry]:not(:disabled)");
        if (button && !shell().fenced) {
          button.click();
          return;
        }
        runShellAction(shell(), "␣.", () => click("[data-desktop-sync-retry]"));
      },
      () =>
        !!document.activeElement?.closest("[data-cockpit-held-row]")?.querySelector("[data-held-retry]:not(:disabled)") ||
        resolveShellAction(shell(), "␣.").owned ||
        !!document.querySelector("[data-desktop-sync-retry]"),
    ),
    {
      id: "update.reload",
      title: "Reload into the new version",
      group: "Connection",
      shortcut: "Mod+R",
      allowInEditor: true,
      when: () => !!shell().update,
      run: () => runShellAction(shell(), "⌘R", () => click("[data-update-action]")),
    },
    leaderCommand("settings.open", "Open Settings", ",", () =>
      runShellAction(shell(), "␣,", host.current.onOpenSettings),
    ),
    leaderCommand(
      "stage.acknowledgeEffect",
      "Review uncertain effect",
      "A",
      () => runShellAction(shell(), "␣A", () => {}),
      () => !live.current.attention?.partition.target && !!resolveShellAction(shell(), "␣A").action,
    ),
  ];
}

function readerCommands(live: Live): DesktopCommand[] {
  const pane = () => live.current.stage.state.focusedPaneId;
  // The local caret/Visual grammar owns message verbs until it unwinds.
  const transcript = () => live.current.stage.focusedTab?.surface.kind === "session" && !getTranscriptVimStatus();
  return [
    {
      id: "conversation.stopSubagent",
      title: "Stop the focused subagent",
      group: "Conversation",
      shortcut: SUBAGENT_STOP_KEY,
      contexts: ["conversation"],
      regions: ["conversation.transcript"],
      when: () => transcript() && focusedSubagentStop() !== null,
      run: () => focusedSubagentStop()?.click(),
    },
    {
      id: "conversation.toggleProjection",
      title: "History / Explore",
      group: "Conversation",
      shortcut: "Shift+V",
      contexts: ["conversation"],
      when: transcript,
      run: () =>
        click(
          `[data-desktop-stage-pane="${pane()}"] [data-desktop-conversation-projection] button`,
        ),
    },
    {
      id: "conversation.toggleFollow",
      title: "Toggle Following",
      group: "Conversation",
      shortcut: "F",
      contexts: ["conversation"],
      when: transcript,
      run: () => click(`[data-cockpit-follow="${pane()}"] button`),
    },
  ];
}
