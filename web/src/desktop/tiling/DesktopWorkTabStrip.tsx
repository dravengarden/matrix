import { hasActivity } from "../../api/workerActivity";
import { reviewsAvailable } from "../../service/ReviewCalls";
import { ServiceGate } from "../../service/ServiceGate";
import { heldReason, tabFunction } from "../../service/serviceFunctions";
import { knownPinnedDoc, useSessionPinnedDocs, useSessionPinnedDocLists } from "../../pinnedDocs/library";
import { showSessionReview } from "./usePinnedStageRoutes";
import { pinnedReviewTab } from "./stageModel";
import { toolOnlyTask } from "../../backgroundWorkModel";
import {
  AddRounded,
  CodeOutlined,
  DescriptionOutlined,
  FolderOutlined,
  GroupsOutlined,
} from "@mui/icons-material";
import { Box, Button, Stack } from "@mui/material";
import { useLayoutEffect, useRef, useState, type Ref } from "react";
import {
  ChromeAction,
  ChoiceMenu,
  TabStrip,
  Text,
  UI_ICON,
  type ChoiceMenuOption,
  type TabStripItem,
  uiSize,
  useUiTokens,
} from "../../ui";
import { ProviderIcon } from "../../ProviderIcon";
import { isManagedChild } from "../../managedCalls";
import type { SessionMeta } from "../../protocol";
import type { PaneSlot, WorkPaneTab } from "../stage/tilingStore";
import {
  AGENT_TAB_PREFIX,
  MAIN_TAB,
  PINNED_AGENT_PREFIX,
  activeTab,
  agentTab,
  childKeyOf,
  mainTab,
  sessionAvailable,
  sessionTab,
} from "./stageModel";
import { useStageFleetSnapshot } from "./stageFleet";
import { useDesktopStage } from "./stageContext";
import { useAgentsGroup } from "./agentsContext";
import { DesktopAgentsGroup } from "./DesktopAgentsGroup";
import { computeInlineAgentLimit, computeInlineAgentMaxWidth } from "./inlineAgentTabs";
import { PaneHeaderBadge, PaneHeaderChrome } from "./PaneHeaderChrome";
import { useStageMessageDocTitles } from "./useStageSurfaces";

function labelForTab(
  tab: WorkPaneTab,
  stage: ReturnType<typeof useDesktopStage>,
  agents: ReturnType<typeof useAgentsGroup>,
  messageTitles: ReadonlyMap<string, string>,
  sessions = stage.sessions,
): string {
  const child = childKeyOf(tab);
  const agent = child && agents.all.find((row) => row.key === child);
  if (agent) return agent.title;
  const surface = tab.surface;
  switch (surface.kind) {
    case "session":
      return sessions.get(surface.sessionId)?.title ?? "Session";
    case "review":
      return surface.itemId === "reviews" ? "Review" : "Code";
    case "plan":
      return "Plan";
    case "tasks":
      return "Tasks";
    case "call":
      return "Call";
    case "draft":
      return stage.drafts.find((draft) => draft.id === surface.itemId)?.title ?? "Draft";
    case "artifact":
      return "Artifacts";
    case "pinned_doc":
      return knownPinnedDoc(surface.itemId)?.title ?? "Pinned review";
    case "doc":
      return messageTitles.get(tab.id) ?? surface.itemId;
    case "browser":
      return "Browser";
  }
}

function tabIcon(kind: WorkPaneTab["surface"]["kind"]) {
  if (kind === "review") return <CodeOutlined />;
  if (kind === "artifact") return <FolderOutlined />;
  if (kind === "tasks" || kind === "call") return <GroupsOutlined />;
  return <DescriptionOutlined />;
}

function WorkTabPicker({ pane }: { pane: PaneSlot }) {
  const stage = useDesktopStage();
  const agents = useAgentsGroup();
  const root = stage.root;
  const open = stage.newTabPane === pane.id;
  const fleet = useStageFleetSnapshot(stage.fleet, open);
  const pins = useSessionPinnedDocs(root?.id);
  const selectedSession = activeTab(stage.state, pane.id)?.surface.sessionId;
  const childPins = useSessionPinnedDocs(selectedSession !== root?.id ? selectedSession : undefined);
  const tabs: WorkPaneTab[] = !open || !root ? [] : [
    mainTab(root.id),
    ...[...pins.docs, ...childPins.docs].flatMap((doc) =>
      doc.session_id && doc.status === "active" && doc.trashed_at_ms == null
        ? [pinnedReviewTab(doc.id, doc.session_id)]
        : [],
    ),
    { id: "plan", surface: { kind: "plan", itemId: "plan", sessionId: root.id } },
    { id: "review", surface: { kind: "review", itemId: "code", sessionId: root.id } },
    { id: "artifacts", surface: { kind: "artifact", itemId: "workspace", sessionId: root.id } },
    { id: "tasks:all", surface: { kind: "tasks", itemId: "all", sessionId: root.id } },
    ...agents.rows.map((agent) => agentTab(stage.state, agent.key, agent.surface)),
    ...[...fleet.values()]
      .filter(
        (session) =>
          sessionAvailable(session) &&
          session.id !== root.id &&
          !stage.parents.has(session.id) &&
          !isManagedChild(session) &&
          !agents.rows.some((agent) => agent.sessionId === session.id),
      )
      .map((session) => sessionTab(session.id, root.id)),
    ...stage.drafts
      .filter((draft) => draft.kind === "document" && !draft.deleted)
      .map(
        (draft): WorkPaneTab => ({
          id: `draft:${draft.id}`,
          surface: { kind: "draft", sessionId: root.id, itemId: draft.id },
        }),
      ),
  ];
  const messageTitles = useStageMessageDocTitles(tabs, fleet);
  if (!root) return null;
  const options: ChoiceMenuOption<string>[] = tabs.map((tab) => ({
    id: tab.id,
    title: tab.id === MAIN_TAB ? "Main" : labelForTab(tab, stage, agents, messageTitles, fleet),
    icon: tabIcon(tab.surface.kind),
    held: tab.id === MAIN_TAB ? undefined : heldReason(tabFunction(tab.surface), root.id, root),
  }));
  return (
    <ChoiceMenu
      label="New work tab"
      chord="␣WN"
      triggerIcon={<AddRounded />}
      align="end"
      open={open}
      onOpenChange={(open) => {
        stage.focusPane(pane.id);
        stage.setNewTabPane(open ? pane.id : null);
      }}
      options={options}
      onChange={(id) => {
        const tab = tabs.find((candidate) => candidate.id === id);
        if (tab?.surface.kind === "pinned_doc") showSessionReview(stage, tab.surface.sessionId ?? root.id, tab);
        else if (tab) stage.showTab(pane.id, tab);
        stage.setNewTabPane(null);
      }}
    />
  );
}

function useWorkStripWidth(scale: number) {
  const ref = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(Number.POSITIVE_INFINITY);
  useLayoutEffect(() => {
    const element = ref.current;
    if (!element) return;
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(([entry]) => {
      const next = (entry?.contentRect.width ?? 0) / scale;
      if (next > 0) setWidth(next);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [scale]);
  return { ref, width };
}

function MainWorkTab({
  pane,
  root,
  active,
}: {
  pane: PaneSlot;
  root: SessionMeta;
  active: boolean;
}) {
  const stage = useDesktopStage();
  const tokens = useUiTokens();
  const mark = (
    <ProviderIcon
      provider={root.provider}
      providerVersion={root.provider_version}
      providerDigest={root.provider_generation_digest}
      fontSize="inherit"
    />
  );
  if (root.system)
    return (
      <Stack
        direction="row"
        alignItems="center"
        gap={uiSize(5)}
        sx={{ flex: 1, minWidth: 0, fontSize: UI_ICON.sm }}
      >
        {mark}
        <Text role="caption" truncate>
          {root.title}
        </Text>
      </Stack>
    );
  return (
    <Box
      sx={{
        flexShrink: 0,
        // Main participates in the T2 tab surface, not a second action rail.
        "& [data-ui-chrome-action]": {
          bgcolor: active ? tokens.accent.softBg : "transparent",
          borderColor: active ? tokens.accent.softBorder : "transparent",
          boxShadow: active ? tokens.shadow.control : "none",
          "&:hover": {
            bgcolor: active ? tokens.accent.softBg : tokens.surface.hover,
            borderColor: active ? tokens.accent.softBorder : "transparent",
          },
        },
      }}
    >
      <ChromeAction
        label={`Main conversation · ${root.title}`}
        icon={mark}
        text="Main"
        shortcut="␣C"
        active={active}
        inScope={stage.state.focusedPaneId === pane.id}
        onClick={() => stage.showTab(pane.id, mainTab(root.id))}
      />
    </Box>
  );
}

function OpenWorkTabs({ pane, tabs }: { pane: PaneSlot; tabs: readonly WorkPaneTab[] }) {
  const stage = useDesktopStage();
  const agents = useAgentsGroup();
  useSessionPinnedDocLists(tabs.flatMap(({ surface }) =>
    surface.kind === "pinned_doc" && surface.sessionId ? [surface.sessionId] : [],
  ));
  const messageTitles = useStageMessageDocTitles(tabs, stage.sessions);
  const current = activeTab(stage.state, pane.id);
  const items: TabStripItem[] = tabs.map((tab) => {
    const row = agents.all.find((agent) => agent.key === childKeyOf(tab));
    return {
      id: tab.id,
      label: labelForTab(tab, stage, agents, messageTitles),
      icon: row ? (
        <ProviderIcon provider={row.provider ?? "unknown"} providerVersion={row.providerVersion} providerDigest={row.providerDigest} />
      ) : tabIcon(tab.surface.kind),
      ...(row && {
        badge: row.section === "needs" ? "Interrupted" : row.section === "running" ? "Running" : row.section === "failed" ? "Failed" : "Done",
        badgeTone: row.section === "needs" ? "warning" as const : row.section === "failed" ? "error" as const : row.section === "running" ? "accent" as const : "success" as const,
        running: row.section === "running",
      }),
      closable: true,
      pinned: tab.id.startsWith(PINNED_AGENT_PREFIX),
    };
  });
  if (!items.length) return null;
  return (
    <TabStrip
      level="t2"
      items={items}
      activeId={current?.id ?? ""}
      onSelect={(id) => {
        const tab = tabs.find((candidate) => candidate.id === id);
        if (tab) stage.showTab(pane.id, tab);
      }}
      onClose={(id) => {
        if (id.startsWith(PINNED_AGENT_PREFIX)) {
          const row = agents.all.find(
            (agent) => agent.key === id.slice(PINNED_AGENT_PREFIX.length),
          );
          if (row) {
            agents.togglePin(pane.id, row);
            return;
          }
        }
        stage.closeTab(pane.id, id);
      }}
    />
  );
}

/** One 32px bar owns work tabs and window
 * actions. The built-in T2 allocator folds artifact tabs before clipping,
 * and tight split panes fold secondary window controls as a whole. */
export function DesktopWorkTabStrip({ pane }: { pane: PaneSlot }) {
  const stage = useDesktopStage();
  const { ref, width } = useWorkStripWidth(stage.geometry.scale);
  return <WorkTabStripContent pane={pane} width={width} stripRef={ref} />;
}

/** Width-driven view, also used by the deterministic strip invariant tests. */
export function WorkTabStripContent({ pane, width, stripRef }: {
  pane: PaneSlot;
  width: number;
  stripRef?: Ref<HTMLDivElement>;
}) {
  const stage = useDesktopStage();
  const tokens = useUiTokens();
  const current = activeTab(stage.state, pane.id);
  const tabs = pane.tabs.filter(
    (tab) => tab.id !== MAIN_TAB && !tab.id.startsWith(AGENT_TAB_PREFIX) &&
      !(tab.id === "reviews" && reviewsAvailable(stage.root?.id ?? "")) && !(tab.id === "tasks:all" && hasActivity(stage.root?.id ?? "")),
  );
  const agents = useAgentsGroup();
  const isToolTab = (tab: WorkPaneTab) => {
    const task = tab.surface.kind === "tasks" && tab.surface.sessionId === agents.parentId ? agents.background.byKey.get(tab.surface.itemId) : undefined;
    return !!task && toolOnlyTask(task);
  };
  const pinned = stage.state.slots.flatMap((slot) =>
    slot.tabs.filter((tab) => tab.id.startsWith(PINNED_AGENT_PREFIX) && !isToolTab(tab)),
  );
  const unique = [...new Map([...tabs.filter(tab => !isToolTab(tab)), ...pinned].map((tab) => [tab.id, tab])).values()];
  const pinnedKeys = new Set(pinned.map((tab) => tab.id.slice(PINNED_AGENT_PREFIX.length)));
  const tabFloor = unique.length > 1 ? 194 : unique.length ? 132 : 0;
  const compact = width - tabFloor < 520;
  const fold = width - tabFloor < 475 ? "all" : width - tabFloor < 640 ? "secondary" : "none";
  const inlineAgentLimit = computeInlineAgentLimit({
    stripWidth: width,
    otherTabCount: unique.length,
    otherTabFloor: tabFloor,
    fold,
  });
  const unpinnedAgentCount = agents.rows.filter((row) => !pinnedKeys.has(row.key)).length;
  const inlineAgentMaxWidth = computeInlineAgentMaxWidth({
    stripWidth: width,
    otherTabCount: unique.length,
    otherTabFloor: tabFloor,
    fold,
    inlineCount: Math.min(inlineAgentLimit, unpinnedAgentCount),
  });
  const root = stage.root;
  if (!root) return null;
  return (
    <Stack
      ref={stripRef}
      data-desktop-pane-header
      data-cockpit-pane-header={pane.id}
      data-cockpit-work-tabs={pane.id}
      direction="row"
      alignItems="center"
      gap={uiSize(compact ? 2 : 4)}
      sx={{
        flexShrink: 0,
        height: uiSize(32),
        boxSizing: "border-box",
        minWidth: 0,
        px: uiSize(compact ? 3 : 6),
        borderBottom: `1px solid ${tokens.border.subtle}`,
        bgcolor: tokens.surface.subtle,
        overflowX: "auto",
        overflowY: "hidden",
        scrollbarWidth: "none",
        // Preserve the selected tab's readable floor and +N menu. At the
        // smallest split widths the one row itself can still be scrolled.
        "& [data-ui-tab-strip='t2']": { minWidth: uiSize(tabFloor) },
        ...(compact && {
          // Tight panes keep entire glyph/keycap pairs; reclaim padding
          // before falling back to the horizontal rail.
          "& [data-ui-chrome-action], & [data-ui-choice-menu]": {
            pl: uiSize(3),
            pr: uiSize(2),
            gap: uiSize(2),
            // These controls are already wider than their pointer target.
            // Keep vertical hit slop without stealing the neighboring chip.
            "&::after": { left: 0, right: 0 },
          },
        }),
      }}
    >
      <Stack direction="row" alignItems="center" gap={uiSize(compact ? 2 : 4)}
        data-main-work-tab
        sx={{ position: "sticky", left: 0, zIndex: 1, flexShrink: 0, bgcolor: tokens.surface.subtle }}>
        <PaneHeaderBadge pane={pane} />
        <MainWorkTab pane={pane} root={root} active={current?.id === MAIN_TAB} />
        {reviewsAvailable(root.id) && <Button size="small" aria-pressed={current?.id === "reviews"} onClick={() => stage.showTab(pane.id, { id: "reviews", surface: { kind: "review", itemId: "reviews", sessionId: root.id } })}>Review</Button>}
        {hasActivity(root.id) && <Button size="small" aria-pressed={current?.id === "tasks:all"} onClick={() => stage.showTab(pane.id, { id: "tasks:all", surface: { kind: "tasks", itemId: "all", sessionId: root.id } })}>Tasks</Button>}
      </Stack>
      {!root.system && (
        <>
          {(!heldReason("session.workTabs", root.id, root) || !heldReason("message.pin", root.id)) && <OpenWorkTabs pane={pane} tabs={unique} />}
          <ServiceGate fn="session.subagents" session={root.id} offers={root}>
          <DesktopAgentsGroup
            paneId={pane.id}
            compact={compact}
            inlineLimit={inlineAgentLimit}
            inlineMaxWidth={inlineAgentMaxWidth}
            pinnedKeys={pinnedKeys}
          />
          </ServiceGate>
        </>
      )}
      <Stack
        direction="row"
        alignItems="center"
        gap={uiSize(compact ? 2 : 4)}
        sx={{ ml: "auto", flexShrink: 0 }}
      >
        {!root.system && (
          <>
            <ServiceGate fn="session.workTabs" session={root.id} offers={root}><WorkTabPicker pane={pane} /></ServiceGate>
            <PaneHeaderChrome pane={pane} fold={fold} />
          </>
        )}
      </Stack>
    </Stack>
  );
}
