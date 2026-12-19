import { usePresentationClock } from "../../tasks/presentationClock";
import { observedTaskNeedsClock } from "../../tasks/unifiedTasks";
import { agentDetailAt } from "./agentsModel";
import { GroupsOutlined, PendingActionsOutlined, PushPinOutlined } from "@mui/icons-material";
import { Box, ButtonBase, Popover, Stack } from "@mui/material";
import { useRef } from "react";
import { HintTooltip } from "../../HintTooltip";
import { ProviderIcon } from "../../ProviderIcon";
import {
  Action,
  ChromeAction,
  FirstLineGlyph,
  Keycap,
  KeyScope,
  LoadingMark,
  MetricTooltipWidget,
  MicroBadge,
  StatusGlyph,
  Text,
  UI_CHIP_LABEL,
  UI_FOCUS_ITEM_GUTTER,
  UI_ICON,
  UI_RADIUS,
  UI_WEIGHT,
  uiHitSlop,
  uiFocusControlChromeSx,
  uiFocusItemSx,
  uiFocusSurfaceSx,
  uiHoverRow,
  uiSize,
  useFocusLayerTop,
  useUiTokens,
} from "../../ui";
import { DESKTOP_FOCUS_LAYER_ATTRIBUTE, useDesktopFocusLayer } from "../desktopLayerFocusStore";
import { DesktopCallCleanup } from "../attention";
import type { PaneSlotId } from "../stage/tilingStore";
import { DESKTOP_JUMP_LABELS } from "../commands/workspaceShortcuts";
import { useAgentsGroup } from "./agentsContext";
import {
  COMPLETED_TOGGLE,
  isTerminalAgentSection,
  type StageAgent,
} from "./agentsModel";
import { selectInlineAgentRows, summarizeFoldedAgents } from "./inlineAgentTabs";
import { activeTab, agentPinned, childKeyOf, PINNED_AGENT_PREFIX } from "./stageModel";
import { useDesktopStage } from "./stageContext";
import { useAgentsFlyout } from "./useAgentsFlyout";

function AgentDetail({ row }: { row: StageAgent }) {
  const task = row.detailTask?.unified;
  const active = !!task && observedTaskNeedsClock(task);
  const now = usePresentationClock(active);
  return active ? agentDetailAt(row, now) : row.detail;
}

function AgentRow({
  row,
  selected,
  focused,
  pinned,
  label,
  onClick,
  onFocus,
}: {
  row: StageAgent;
  selected: boolean;
  focused: boolean;
  pinned: boolean;
  label?: string | undefined;
  onClick: () => void;
  onFocus: () => void;
}) {
  const tokens = useUiTokens();
  return (
    <ButtonBase
      role="menuitem"
      data-agent-row={row.key}
      aria-current={selected || undefined}
      onClick={onClick}
      onFocus={onFocus}
      sx={{
        display: "flex",
        width: "100%",
        alignItems: "center",
        justifyContent: "start",
        textAlign: "left",
        minHeight: uiSize(36),
        gap: uiSize(7),
        px: uiSize(9),
        py: uiSize(3),
        borderRadius: 1,
        border: "1px solid transparent",
        position: "relative",
        zIndex: focused ? 1 : undefined,
        bgcolor: selected || focused ? tokens.accent.softBg : undefined,
        ...uiHoverRow(tokens, selected || focused),
        ...uiFocusItemSx(false, focused),
      }}
    >
      <FirstLineGlyph linePx={12.5} sx={{ gap: uiSize(4) }}>
        <StatusGlyph
          status={row.glyphStatus ?? (row.section === "needs" ? "interrupted" : row.section)}
          label={row.state}
        />
        <ProviderIcon
          provider={row.provider ?? "unknown"}
          providerVersion={row.providerVersion}
          providerDigest={row.providerDigest}
          sx={{ fontSize: UI_ICON.sm, flexShrink: 0 }}
        />
      </FirstLineGlyph>
      <Stack sx={{ flex: 1, minWidth: 0 }}>
        <Text truncate weight={UI_WEIGHT.strong}>
          {row.title}
        </Text>
        <Text truncate tabular={Boolean(row.task?.unified)} tone="muted" role="caption">
          <AgentDetail row={row} />
        </Text>
      </Stack>
      {pinned && <PushPinOutlined sx={{ fontSize: uiSize(13) }} />}
      {label && <Keycap keys={label.toUpperCase()} size="xs" state="active" />}
    </ButtonBase>
  );
}

function CompletedToggle({
  count,
  expanded,
  focused,
  onFocus,
  onClick,
}: {
  count: number;
  expanded: boolean;
  focused: boolean;
  onFocus: () => void;
  onClick: () => void;
}) {
  const tokens = useUiTokens();
  return (
    <ButtonBase
      role="menuitem"
      aria-expanded={expanded}
      data-agent-row={COMPLETED_TOGGLE}
      onFocus={onFocus}
      onClick={onClick}
      sx={{
        width: "100%",
        justifyContent: "flex-start",
        px: uiSize(8),
        py: uiSize(5),
        borderRadius: `${UI_RADIUS.control}px`,
        border: "1px solid transparent",
        position: "relative",
        zIndex: focused ? 1 : undefined,
        bgcolor: focused ? tokens.accent.softBg : "transparent",
        ...uiHoverRow(tokens, focused),
        ...uiFocusItemSx(false, focused),
      }}
    >
      <Text role="overline" tone="muted">
        Completed ({count}) {expanded ? "▾" : "▸"}
      </Text>
    </ButtonBase>
  );
}

function agentFlyoutGroups(rows: readonly StageAgent[]) {
  return [
    {
      id: "needs",
      title: "Needs you",
      rows: rows.filter((row) => row.section === "needs"),
      collapsible: false,
    },
    {
      id: "running",
      title: "Running",
      rows: rows.filter((row) => row.section === "running"),
      collapsible: false,
    },
    {
      id: "finished",
      title: "Completed",
      rows: rows.filter((row) => isTerminalAgentSection(row.section)),
      collapsible: true,
    },
  ] as const;
}

function AgentsFlyout({
  paneId,
  anchor,
  selected,
}: {
  paneId: PaneSlotId;
  anchor: HTMLElement | null;
  selected: string | null;
}) {
  const stage = useDesktopStage();
  const agents = useAgentsGroup();
  const open = stage.agentsPane === paneId && anchor !== null;
  const tokens = useUiTokens();
  const layerId = `agents-flyout:${paneId}`;
  useDesktopFocusLayer({ id: layerId, kind: "popup", label: "Agents" }, open);
  const live = useFocusLayerTop(layerId, open);
  const cleanupRef = useRef<HTMLDivElement>(null);
  const close = () => stage.setAgentsPane(null);
  const clear = () => {
    agents.clearFinished();
    cleanupRef.current?.querySelector<HTMLButtonElement>("button:not(:disabled)")?.click();
  };
  const ctrl = useAgentsFlyout({
    open,
    rows: agents.rows,
    selected,
    close,
    choose: (row) => agents.pick(paneId, row),
    pin: (row) => agents.togglePin(paneId, row),
    clear,
  });
  const calls = agents.background.calls.filter(
    (call) => !agentPinned(stage.state, `task:${agents.parentId}:call:${call.call_id}`),
  );
  return (
    <Popover
      open={open}
      anchorEl={anchor}
      marginThreshold={44}
      onClose={close}
      anchorOrigin={{ vertical: "bottom", horizontal: "left" }}
      slotProps={{
        root: { [DESKTOP_FOCUS_LAYER_ATTRIBUTE]: layerId } as Record<string, unknown>,
        paper: {
          "data-ui-exclusive-layer": "",
          "data-desktop-keys": "own",
          sx: {
            width: uiSize(420),
            maxWidth: "calc(100vw - 24px)",
            maxHeight: "min(calc(100dvh - 88px), 62dvh)",
            overflowY: "auto",
            borderRadius: `${UI_RADIUS.panel}px`,
            bgcolor: tokens.surface.panel,
            ...uiFocusSurfaceSx(live),
          },
        } as object,
      }}
    >
      <KeyScope focused>
        <Stack
          ref={ctrl.ref}
          role="menu"
          aria-label="Agents"
          tabIndex={-1}
          onKeyDown={ctrl.onKeyDown}
          sx={{ outline: "none", p: UI_FOCUS_ITEM_GUTTER }}
        >
          {agentFlyoutGroups(agents.rows).map(({ id, title, rows, collapsible }) =>
            rows.length > 0 ? (
              <Box key={id}>
                {collapsible ? (
                  <CompletedToggle
                    count={rows.length}
                    expanded={ctrl.expanded}
                    focused={live && ctrl.focusedKey === COMPLETED_TOGGLE}
                    onFocus={() => ctrl.focusKey(COMPLETED_TOGGLE)}
                    onClick={ctrl.toggleCompleted}
                  />
                ) : (
                  <Text
                    role="overline"
                    tone="muted"
                    sx={{ px: uiSize(8), py: uiSize(5), display: "block" }}
                  >
                    {title} · {rows.length}
                  </Text>
                )}
                {(!collapsible || ctrl.expanded) &&
                  rows.map((row) => (
                    <AgentRow
                      key={row.key}
                      row={row}
                      selected={selected === row.key}
                      focused={live && ctrl.focusedKey === row.key}
                      pinned={agentPinned(stage.state, row.key)}
                      label={
                        ctrl.labels ? DESKTOP_JUMP_LABELS[ctrl.visibleRows.indexOf(row)] : undefined
                      }
                      onFocus={() => ctrl.focusKey(row.key)}
                      onClick={() => agents.pick(paneId, row)}
                    />
                  ))}
              </Box>
            ) : null,
          )}
          {agents.rows.length === 0 && (
            <Text tone="muted" sx={{ p: uiSize(8) }}>
              No conversational child agents.
            </Text>
          )}
          <Stack direction="row" flexWrap="wrap" gap={uiSize(4)} sx={{ p: uiSize(5) }}>
            <Action
              shortcut="P"
              disabled={!ctrl.focused}
              onClick={() => ctrl.focused && agents.togglePin(paneId, ctrl.focused)}
            >
              {ctrl.focused && agentPinned(stage.state, ctrl.focused.key)
                ? "Return to Agents"
                : "Pin as tab"}
            </Action>
            <Action shortcut="X" onClick={clear}>
              Clear finished
            </Action>
            <Action
              onClick={() => {
                stage.showTab(paneId, {
                  id: "tasks:all",
                  surface: { kind: "tasks", sessionId: agents.parentId, itemId: "all" },
                });
                close();
              }}
            >
              All background tasks
            </Action>
          </Stack>
          <Box ref={cleanupRef} sx={{ px: uiSize(5) }}>
            <DesktopCallCleanup
              parent={agents.parentId}
              calls={calls}
              onChange={agents.background.refreshCalls}
            />
          </Box>
        </Stack>
      </KeyScope>
    </Popover>
  );
}

function InlineAgentTab({
  row,
  selected,
  maxWidth,
  onClick,
}: {
  row: StageAgent;
  selected: boolean;
  maxWidth: number;
  onClick: () => void;
}) {
  const tokens = useUiTokens();
  const iconSize = uiSize(11.5);
  return (
    <HintTooltip title={row.title} detail={<AgentDetail row={row} />} tooltipGroup="list">
      <ButtonBase
        role="tab"
        aria-selected={selected}
        data-inline-agent-tab={row.key}
        onClick={onClick}
        sx={{
          ...UI_CHIP_LABEL,
          ...uiHitSlop(24, "block"),
          display: "inline-flex",
          alignItems: "center",
          gap: uiSize(4),
          height: uiSize(24),
          maxWidth: uiSize(maxWidth),
          minWidth: 0,
          px: uiSize(6),
          borderRadius: `${UI_RADIUS.control}px`,
          border: "1px solid transparent",
          bgcolor: selected ? tokens.accent.softBg : "transparent",
          color: selected ? tokens.accent.fg : tokens.text.secondary,
          flexShrink: 0,
          ...uiHoverRow(tokens, selected),
          ...uiFocusControlChromeSx(true),
        }}
      >
        <Box component="span" sx={{ display: "inline-flex", pointerEvents: "none" }}>
          <StatusGlyph
            status={row.glyphStatus ?? (row.section === "needs" ? "interrupted" : row.section)}
            size="xs"
            label={row.state}
          />
        </Box>
        <ProviderIcon
          provider={row.provider ?? "unknown"}
          providerVersion={row.providerVersion}
          providerDigest={row.providerDigest}
          sx={{ fontSize: iconSize, width: iconSize, height: iconSize, flexShrink: 0 }}
        />
        <Box
          component="span"
          sx={{
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
            minWidth: 0,
          }}
        >
          {row.title}
        </Box>
      </ButtonBase>
    </HintTooltip>
  );
}

function agentSectionCounts(rows: readonly StageAgent[]) {
  const counts = { running: 0, needs: 0, failed: 0, done: 0 };
  for (const row of rows) counts[row.section]++;
  return counts;
}

export function foldedAgentStatusCounts(
  rows: readonly StageAgent[],
  inline: readonly StageAgent[],
  pinnedKeys: ReadonlySet<string>,
) {
  const inlineKeys = new Set(inline.map((row) => row.key));
  const counts = agentSectionCounts(
    rows.filter((row) => !inlineKeys.has(row.key) && !pinnedKeys.has(row.key)),
  );
  return {
    running: counts.running,
    attention: counts.needs,
    history: counts.done + counts.failed,
  };
}

/** Disjoint folded counts: a running mark always counts running agents,
 * not everything that happens to be in the flyout. */
export function AgentsFoldedBadges({
  counts,
}: {
  counts: ReturnType<typeof foldedAgentStatusCounts>;
}) {
  const { running, attention, history } = counts;
  return (
    <Box component="span" sx={{ display: "inline-flex", alignItems: "center", gap: uiSize(3) }}>
      {attention > 0 && (
        <MicroBadge
          id="attention"
          label={`${attention} folded agents need attention`}
          tone="warning"
          icon={<PendingActionsOutlined />}
          count={attention}
          tooltip={false}
        />
      )}
      {running > 0 && (
        <MicroBadge
          id="running"
          label={`${running} folded agents running`}
          tone="accent"
          icon={<LoadingMark size={10.5} decorative />}
          count={running}
          tooltip={false}
        />
      )}
      {history > 0 && (
        <MicroBadge
          id="history"
          label={`${history} folded completed agents`}
          tone="neutral"
          count={running || attention ? `+${history}` : history}
          tooltip={false}
        />
      )}
    </Box>
  );
}

export function AgentsSummaryTooltip({
  rows,
  foldedCount,
  foldedCounts,
}: {
  rows: readonly StageAgent[];
  foldedCount: number;
  foldedCounts?: ReturnType<typeof foldedAgentStatusCounts> | undefined;
}) {
  const counts = agentSectionCounts(rows);
  return (
    <MetricTooltipWidget
      title="Agents"
      leading={<GroupsOutlined />}
      primary={rows.length}
      primaryLabel={rows.length === 1 ? "agent" : "agents"}
      rows={[
        { label: "Running", value: counts.running, mono: true, tone: "accent" },
        { label: "Attention", value: counts.needs, mono: true, tone: "warning" },
        { label: "Failed", value: counts.failed, mono: true, tone: "error" },
        { label: "Completed", value: counts.done, mono: true, tone: "success" },
        { label: "Folded into Agents", value: foldedCount, mono: true },
        ...(foldedCounts && foldedCount < rows.length
          ? [
              {
                label: "Folded running",
                value: foldedCounts.running,
                mono: true,
                tone: "accent" as const,
              },
              {
                label: "Folded attention",
                value: foldedCounts.attention,
                mono: true,
                tone: "warning" as const,
              },
              { label: "Folded completed", value: foldedCounts.history, mono: true },
            ]
          : []),
      ]}
      footer="Open Agents"
    />
  );
}

export function DesktopAgentsGroup({
  paneId,
  inlineLimit = 0,
  inlineMaxWidth = 180,
  pinnedKeys,
}: {
  paneId: PaneSlotId;
  compact?: boolean;
  inlineLimit?: number;
  inlineMaxWidth?: number;
  pinnedKeys?: ReadonlySet<string> | undefined;
}) {
  const stage = useDesktopStage();
  const agents = useAgentsGroup();
  const anchor = useRef<HTMLDivElement>(null);
  const tab = activeTab(stage.state, paneId);
  const activeKey = tab && !tab.id.startsWith(PINNED_AGENT_PREFIX) ? childKeyOf(tab) : null;
  const viewed = activeKey ? agents.all.find((row) => row.key === activeKey) : undefined;
  const { inline, foldedCount } = selectInlineAgentRows({
    rows: agents.rows,
    pinnedKeys: pinnedKeys ?? new Set<string>(),
    activeKey,
    maxInline: inlineLimit,
  });
  const viewedInline = Boolean(viewed && inline.some((row) => row.key === viewed.key));
  const open = stage.agentsPane === paneId;
  const active = Boolean((viewed && !viewedInline) || open);
  const summary = summarizeFoldedAgents(agents.rows, inline, pinnedKeys ?? new Set<string>());
  const counts = foldedAgentStatusCounts(agents.rows, inline, pinnedKeys ?? new Set<string>());
  return (
    <>
      {inline.map((row) => (
        <InlineAgentTab
          key={row.key}
          row={row}
          selected={activeKey === row.key}
          maxWidth={inlineMaxWidth}
          onClick={() => agents.pick(paneId, row)}
        />
      ))}
      <HintTooltip
        title="Agents"
        density="card"
        tooltipGroup="toolbar"
        widget={
          <AgentsSummaryTooltip
            rows={agents.rows}
            foldedCount={foldedCount}
            foldedCounts={counts}
          />
        }
        suppressed={open}
      >
        <Box ref={anchor} sx={{ flexShrink: 0, display: "inline-flex" }}>
          <ChromeAction
            nativeTitle={false}
            label={
              inline.length > 0 && foldedCount === 0
                ? `All ${agents.rows.length} agents shown`
                : viewed && !viewedInline
                  ? `Agents · ${viewed.title}${summary.detail ? ` · ${summary.detail}` : ""}`
                  : `Agents · ${summary.detail || "No folded agents"}`
            }
            appearance="ghost"
            icon={<GroupsOutlined />}
            text={foldedCount > 0 ? <AgentsFoldedBadges counts={counts} /> : undefined}
            active={active}
            dropdown={open ? "open" : true}
            onClick={() => {
              stage.focusPane(paneId);
              stage.setAgentsPane(open ? null : paneId);
            }}
            inScope={stage.state.focusedPaneId === paneId}
          />
        </Box>
      </HintTooltip>
      {open && <AgentsFlyout paneId={paneId} anchor={anchor.current} selected={childKeyOf(tab)} />}
    </>
  );
}
