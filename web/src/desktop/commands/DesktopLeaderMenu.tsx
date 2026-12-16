import { presentUiResponse } from "@cowboy/app-shell";
import { ScrollEdges } from "@cowboy/app-shell";
import { type ReactNode, useLayoutEffect, useEffect, useReducer, useState } from "react";
import { Box, ButtonBase, Portal, Stack, Typography } from "@mui/material";
import { HintTooltip } from "../../HintTooltip";
import { Keycap } from "../../ui/primitives/Keycap";
import { KeyClaim } from "../../ui/primitives/KeyClaim";
import {
  focusLayerStore,
  KeyLayerGate,
  KeyScope,
  STATUS_CLEARANCE,
  useKeyLayerLive,
} from "../../ui/primitives/KeyScope";
import { UI_FOCUS_ITEM_GUTTER, uiFocusItemSx, uiFocusSurfaceSx } from "../../ui/primitives/focusStyles";
import { useUiTokens } from "../../ui/primitives/useUiTokens";
import {
  type MatrixUiTokens,
  UI_RADIUS,
  UI_TYPE,
  UI_VIEWPORT_MARGIN_PX,
  UI_WEIGHT,
  uiSize,
} from "../../ui/tokens/designTokens";
import { DESKTOP_LEADER_FOCUS_ID, useDesktopFocusLayer } from "../desktopLayerFocusStore";
import { useDesktopWorkspace } from "../DesktopWorkspaceController";
import {
  type DesktopCommand,
  desktopCommandInScope,
  desktopLeaderGroupAvailable,
  desktopLeaderGroupCommands,
  desktopSurfaceCommandOwnsKey,
  useDesktopCommands,
} from "./DesktopCommandProvider";
import { executeLeaderAction } from "./desktopLeaderKeydown";
import { useDesktopHints, useDesktopLeaderOptional } from "./leaderContext";
import { activateHint, isHintActionable, topmostModal } from "./hintTargets";
import {
  currentSessionJumpTargets,
  DESKTOP_SESSION_JUMP_EVENT,
  useSessionJumpTargets,
} from "./sessionJump";
import {
  DESKTOP_LEADER_GLYPH,
  DESKTOP_LEADER_GROUPS,
  desktopLeaderGroupKey,
  desktopLeaderKey,
  desktopLeaderLabel,
} from "./workspaceShortcuts";

/** which-key waits this long before painting, so a fluent `␣N` never flashes
 *  a panel; the on-screen slots light at once regardless. */
export const DESKTOP_LEADER_MENU_DELAY_MS = 180;

interface LeaderEntry {
  key: string;
  command: DesktopCommand;
  enabled: boolean;
  normal?: boolean;
}

function leaderSortKey(key: string): string {
  // Letters first in alphabetical order, then punctuation, Space last.
  if (key === " ") return "~~";
  return /^[a-z]$/.test(key) ? `a${key}` : `b${key}`;
}

/**
 * The which-key panel (FOCUS.md "Leader"). It is a live legend of the armed
 * leader: every entry is a key that runs now in the current focus, grouped
 * by command group with the focused surface's own actions first. Entries are
 * also clickable, so the panel doubles as a pointer menu.
 */
export function DesktopLeaderMenu(): React.JSX.Element | null {
  const leader = useDesktopLeaderOptional();
  const armed = leader?.armed === true;
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    if (!armed) {
      setVisible(false);
      return undefined;
    }
    const timer = globalThis.setTimeout(() => setVisible(true), DESKTOP_LEADER_MENU_DELAY_MS);
    return () => globalThis.clearTimeout(timer);
  }, [armed]);
  if (!leader || !armed || !visible) return null;
  // Move pick draws its own legend in the Sessions sidebar.
  if (leader.layer === "move") return null;
  return <DesktopLeaderMenuContent leader={leader} />;
}

function computeLeaderGroups(
  commands: readonly DesktopCommand[],
  layer: string,
  focusedPane: ReturnType<typeof useDesktopWorkspace>["focusedPane"],
  focusedRegion: ReturnType<typeof useDesktopWorkspace>["focusedRegion"],
  openGroup: (layer: `group:${string}`) => void,
): Map<string, LeaderEntry[]> {
  const sessionsLayer = layer === "sessions";
  const modalLayer = layer === "modal";
  const groupKey = layer.startsWith("group:") ? layer.slice("group:".length) : null;
  const entries: LeaderEntry[] = [];
  if (groupKey !== null) {
    for (const [key, name] of Object.entries(DESKTOP_LEADER_GROUPS)) {
      if (
        key.length !== groupKey.length + 1 ||
        !key.startsWith(groupKey) ||
        !desktopLeaderGroupAvailable(commands, key, focusedPane, focusedRegion)
      )
        continue;
      entries.push({
        key: key.slice(-1),
        command: {
          id: `group.${key}`,
          title: `${name} …`,
          group: DESKTOP_LEADER_GROUPS[groupKey] ?? "Groups",
          run: () => openGroup(`group:${key}`),
        },
        enabled: true,
      });
    }
    for (const command of desktopLeaderGroupCommands(
      commands,
      groupKey,
      focusedPane,
      focusedRegion,
    )) {
      const path = desktopLeaderGroupKey(command)!;
      if (entries.some((entry) => entry.key === path.key)) continue;
      const enabled = command.when?.() !== false;
      if (!enabled && !command.disabledReason) continue;
      entries.push({
        key: path.key,
        command,
        enabled,
      });
    }
  } else if (!sessionsLayer && !modalLayer) {
    for (const [key, name] of Object.entries(DESKTOP_LEADER_GROUPS)) {
      if (key.length !== 1) continue;
      if (desktopSurfaceCommandOwnsKey(commands, key)) continue;
      if (!desktopLeaderGroupAvailable(commands, key, focusedPane, focusedRegion)) continue;
      entries.push({
        key,
        command: {
          id: `group.${key}`,
          title: `${name} …`,
          group: "Groups",
          run: () => openGroup(`group:${key}`),
        },
        enabled: true,
      });
    }
    const seen = new Set<string>(entries.map((entry) => entry.key));
    const candidates = new Map<string, DesktopCommand[]>();
    for (const command of commands) {
      const key = desktopLeaderKey(command);
      if (key === null || seen.has(key)) continue;
      if (!desktopCommandInScope(command, focusedPane, focusedRegion)) continue;
      candidates.set(key, [...(candidates.get(key) ?? []), command]);
    }
    for (const [key, list] of candidates) {
      const runnable = list.find((command) => command.when?.() !== false);
      const command = runnable ?? list.find((c) => !!c.regions || c.contextual === true);
      if (!command) continue;
      entries.push({ key, command, enabled: runnable !== undefined });
    }
    // Item-scoped Normal chords are discoverable here too. They are not
    // leader continuations: click to run, or close the leader and type them.
    for (const command of commands) {
      if (
        command.contextual &&
        command.vimSequence &&
        desktopCommandInScope(command, focusedPane, focusedRegion) &&
        command.when?.() !== false
      ) {
        entries.push({
          key: command.vimSequence.join(""),
          command,
          enabled: true,
          normal: true,
        });
      }
    }
  }
  const here = (entry: LeaderEntry): boolean =>
    groupKey === null && (!!entry.command.regions || entry.command.contextual === true);
  const scoped = entries.filter(here);
  const groups = new Map<string, LeaderEntry[]>();
  if (scoped.length > 0) groups.set("Here", scoped);
  for (const entry of entries) {
    if (here(entry)) continue;
    const name =
      groupKey === null
        ? entry.command.group
        : (DESKTOP_LEADER_GROUPS[groupKey] ?? entry.command.group);
    const group = groups.get(name) ?? [];
    group.push(entry);
    groups.set(name, group);
  }
  for (const group of groups.values()) {
    group.sort((left, right) => leaderSortKey(left.key).localeCompare(leaderSortKey(right.key)));
  }
  return groups;
}

function LeaderModalHints({
  hints,
  onClose,
}: {
  hints: ReturnType<typeof useDesktopHints>;
  onClose: () => void;
}): React.JSX.Element {
  const [, reflow] = useReducer((value: number) => value + 1, 0);
  useEffect(() => {
    let frame = 0;
    const schedule = (): void => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(reflow);
    };
    globalThis.addEventListener("scroll", schedule, true);
    globalThis.addEventListener("resize", schedule);
    return () => {
      cancelAnimationFrame(frame);
      globalThis.removeEventListener("scroll", schedule, true);
      globalThis.removeEventListener("resize", schedule);
    };
  }, []);
  const modal = topmostModal();
  const visibleHints = hints.filter((hint) => isHintActionable(hint.element, modal));
  const tokens = useUiTokens();
  return (
    <Box
      sx={{
        display: "grid",
        gridTemplateColumns: `repeat(auto-fill, minmax(min(100%, ${uiSize(112)}), 1fr))`,
        columnGap: uiSize(6),
      }}
    >
      {visibleHints.map((hint) => (
        <ButtonBase
          key={`${hint.label}:${hint.name}`}
          data-modal-leader-entry={hint.label}
          onClick={() => {
            const currentModal = topmostModal();
            onClose();
            if (isHintActionable(hint.element, currentModal)) {
              activateHint(hint.element);
            }
          }}
          sx={entrySx(tokens, false)}
        >
          <Keycap keys={hint.label.toUpperCase()} state="active" size="xs" />
          <Typography noWrap sx={entryTitleSx(tokens)}>
            {hint.name}
          </Typography>
        </ButtonBase>
      ))}
    </Box>
  );
}

function LeaderSessionsList({ onClose }: { onClose: () => void }): React.JSX.Element {
  useSessionJumpTargets();
  const sessions = currentSessionJumpTargets();
  const tokens = useUiTokens();
  return (
    <Stack gap={uiSize(2)}>
      {sessions.length === 0 && (
        <Typography
          sx={{ fontSize: UI_TYPE.sm, color: tokens.text.muted, px: uiSize(6), py: uiSize(4) }}
        >
          No sessions yet.
        </Typography>
      )}
      {sessions.map((target) => (
        <ButtonBase
          key={target.id}
          data-session-jump-entry={target.label}
          onClick={() => {
            onClose();
            document
              .querySelector<HTMLElement>("[data-desktop-region='sessions.list'] ul")
              ?.dispatchEvent(
                new CustomEvent(DESKTOP_SESSION_JUMP_EVENT, {
                  cancelable: true,
                  detail: { label: target.label },
                }),
              );
          }}
          sx={entrySx(tokens, target.current)}
        >
          <Keycap keys={target.label.toUpperCase()} state="active" size="xs" />
          <Box sx={{ minWidth: 0, flex: 1, textAlign: "left" }}>
            <Typography
              noWrap
              sx={{
                ...entryTitleSx(tokens),
                fontWeight: target.current ? UI_WEIGHT.strong : UI_WEIGHT.medium,
              }}
            >
              {target.title}
            </Typography>
            {target.detail && (
              <Typography
                noWrap
                component="div"
                sx={{ fontSize: UI_TYPE.xs, color: tokens.text.muted }}
              >
                {target.detail}
              </Typography>
            )}
          </Box>
          {target.current && (
            <Typography sx={{ fontSize: UI_TYPE.xs, color: tokens.accent.fg }}>open</Typography>
          )}
        </ButtonBase>
      ))}
    </Stack>
  );
}

function DesktopLeaderMenuContent({
  leader,
}: {
  leader: NonNullable<ReturnType<typeof useDesktopLeaderOptional>>;
}): React.JSX.Element {
  const registry = useDesktopCommands();
  const workspace = useDesktopWorkspace();
  const hints = useDesktopHints();
  useLayoutEffect(() => { presentUiResponse("overlay"); }, [leader.layer]);

  const run = (command: DesktopCommand): void => {
    if (command.id.startsWith("group.")) {
      command.run();
      return;
    }
    if (
      registry.list().find((candidate) => candidate.id === command.id) !== command ||
      command.when?.() === false
    )
      return;
    leader.close();
    const path = command.sequence?.slice(1).join("");
    if (path) {
      leader.hit?.(path);
      executeLeaderAction(command, path);
    } else command.run();
  };
  const sessionsLayer = leader.layer === "sessions";
  const modalLayer = leader.layer === "modal";
  const groupKey = leader.layer.startsWith("group:") ? leader.layer.slice("group:".length) : null;
  const title = sessionsLayer
    ? "Switch session"
    : modalLayer
      ? "This dialog"
      : groupKey !== null
        ? (DESKTOP_LEADER_GROUPS[groupKey] ?? "Group")
        : "Leader";
  const showBack = sessionsLayer || groupKey !== null;
  // Reuse the arm-time ID from the DOM observer: painting the delayed
  // which-key card refines that entry, it must not push a second layer.
  useDesktopFocusLayer(
    {
      id: DESKTOP_LEADER_FOCUS_ID,
      kind: "leader",
      label: title,
      hints: showBack
        ? [
            { keys: "Backspace", label: "Back" },
            { keys: "Esc", label: "Close" },
          ]
        : [{ keys: "Esc", label: "Close" }],
    },
    true,
  );
  const [claimOrder] = useState(() => focusLayerStore.reserveOrder());
  const groups = computeLeaderGroups(
    registry.commands,
    leader.layer,
    workspace.focusedPane,
    workspace.focusedRegion,
    (next) => leader.open(next),
  );

  const viewGroups: DesktopLeaderMenuGroup[] = [...groups.entries()].map(([group, list]) => ({
    label: group,
    highlight: group === "Here",
    entries: list.map((entry) => ({
      key: entry.key,
      keyLabel: entry.normal
        ? entry.key
        : desktopLeaderLabel(entry.key).slice(DESKTOP_LEADER_GLYPH.length),
      title: entry.normal ? `${entry.command.title} (Normal)` : entry.command.title,
      normal: entry.normal,
      description: entry.normal
        ? [entry.command.description, "Normal mode (without leader)"].filter(Boolean).join(" · ")
        : entry.command.description,
      enabled: entry.enabled,
      onRun: () => run(entry.command),
    })),
  }));

  return (
    <Portal>
      <KeyLayerGate layerId={DESKTOP_LEADER_FOCUS_ID} live>
        <KeyScope focused>
          <KeyClaim keys={showBack ? ["⌫", "Esc"] : ["Esc"]} active layer layerOrder={claimOrder}>
            <DesktopLeaderMenuView
              layer={leader.layer}
              ariaLabel={
                sessionsLayer ? "Switch session" : modalLayer ? "Dialog keys" : "Leader keys"
              }
              compact={sessionsLayer || modalLayer || groupKey !== null}
              badgeLabel={
                sessionsLayer
                  ? desktopLeaderLabel(" ")
                  : groupKey !== null
                    ? desktopLeaderLabel(groupKey)
                    : DESKTOP_LEADER_GLYPH
              }
              title={title}
              showBack={showBack}
              groups={modalLayer || sessionsLayer ? undefined : viewGroups}
              body={
                modalLayer ? (
                  <LeaderModalHints hints={hints} onClose={leader.close} />
                ) : sessionsLayer ? (
                  <LeaderSessionsList onClose={leader.close} />
                ) : undefined
              }
            />
          </KeyClaim>
        </KeyScope>
      </KeyLayerGate>
    </Portal>
  );
}

export interface DesktopLeaderMenuEntry {
  key: string;
  keyLabel: string;
  title: string;
  description?: string | undefined;
  enabled: boolean;
  normal?: boolean | undefined;
  onRun: () => void;
}

export interface DesktopLeaderMenuGroup {
  label: string;
  highlight?: boolean | undefined;
  entries: readonly DesktopLeaderMenuEntry[];
}

function LeaderMenuHeader({
  badgeLabel,
  title,
  showBack,
}: {
  badgeLabel: string;
  title: string;
  showBack: boolean;
}) {
  const tokens = useUiTokens();
  return (
    <Stack
      direction="row"
      alignItems="center"
      gap={uiSize(6)}
      sx={{
        flexShrink: 0,
        minWidth: 0,
        px: uiSize(10),
        pt: uiSize(6),
        pb: uiSize(6),
        borderBottom: `1px solid ${tokens.border.subtle}`,
        whiteSpace: "nowrap",
      }}
    >
      <Keycap keys={badgeLabel} state="active" size="xs" />
      <Typography
        noWrap
        sx={{
          flex: 1,
          minWidth: 0,
          fontSize: UI_TYPE.sm,
          fontWeight: UI_WEIGHT.heading,
          color: tokens.text.primary,
          whiteSpace: "nowrap",
          textOverflow: "ellipsis",
        }}
      >
        {title}
      </Typography>
      <Stack direction="row" alignItems="center" gap={uiSize(6)} sx={{ flexShrink: 0 }}>
        {showBack ? (
          <Stack direction="row" alignItems="center" gap={uiSize(3)}>
            <Keycap keys="⌫" size="xs" />
            <Typography sx={{ fontSize: UI_TYPE.xs, color: tokens.text.muted }}>Back</Typography>
          </Stack>
        ) : null}
        <Stack direction="row" alignItems="center" gap={uiSize(3)}>
          <Keycap keys="Esc" size="xs" />
          <Typography sx={{ fontSize: UI_TYPE.xs, color: tokens.text.muted }}>Close</Typography>
        </Stack>
      </Stack>
    </Stack>
  );
}

function LeaderMenuGroups({ groups }: { groups: readonly DesktopLeaderMenuGroup[] }) {
  const tokens = useUiTokens();
  return (
    <Box
      sx={{
        display: "grid",
        gridTemplateColumns: `repeat(auto-fill, minmax(min(100%, ${uiSize(156)}), 1fr))`,
        columnGap: uiSize(10),
        rowGap: uiSize(6),
      }}
    >
      {groups.map((group) => (
        <Box key={group.label} sx={{ minWidth: 0 }}>
          <Typography
            variant="overline"
            noWrap
            sx={{
              color: group.highlight ? tokens.accent.fg : tokens.text.muted,
              fontSize: UI_TYPE.xs,
              fontWeight: UI_WEIGHT.overline,
              px: uiSize(4),
              lineHeight: 1.6,
              display: "block",
            }}
          >
            {group.label}
          </Typography>
          {group.entries.map((entry) => (
            <HintTooltip
              key={entry.key}
              title={entry.enabled ? (entry.description ?? "") : ""}
              placement="left"
            >
              <ButtonBase
                data-leader-entry={entry.key}
                data-leader-normal-command={entry.normal ? "" : undefined}
                disabled={!entry.enabled}
                onPointerDown={(event) => {
                  if (entry.normal) event.preventDefault();
                }}
                onClick={entry.onRun}
                sx={entrySx(tokens, false)}
              >
                <Keycap
                  keys={entry.keyLabel}
                  state={entry.enabled ? "active" : "inactive"}
                  size="xs"
                />
                <Typography
                  noWrap
                  sx={{
                    ...entryTitleSx(tokens),
                    color: entry.enabled ? tokens.text.primary : tokens.text.muted,
                  }}
                >
                  {entry.title}
                </Typography>
              </ButtonBase>
            </HintTooltip>
          ))}
        </Box>
      ))}
    </Box>
  );
}

export function DesktopLeaderMenuView({
  layer = "root",
  ariaLabel = "Leader keys",
  compact = false,
  badgeLabel = DESKTOP_LEADER_GLYPH,
  title = "Leader",
  showBack = false,
  groups,
  body,
}: {
  layer?: string;
  ariaLabel?: string;
  compact?: boolean;
  badgeLabel?: string;
  title?: string;
  showBack?: boolean;
  groups?: readonly DesktopLeaderMenuGroup[] | undefined;
  body?: ReactNode | undefined;
}): React.JSX.Element {
  const tokens = useUiTokens();
  const live = useKeyLayerLive();
  const margin = `${UI_VIEWPORT_MARGIN_PX}px`;
  const clearance = `calc(max(36px, ${STATUS_CLEARANCE}) + ${margin})`;
  return (
    <Box
      data-desktop-leader-menu={layer}
      role="group"
      aria-label={ariaLabel}
      sx={{
        position: "fixed",
        right: margin,
        bottom: clearance,
        zIndex: (theme) => theme.zIndex.modal + 2,
        width: `min(${uiSize(compact ? 320 : 780)}, calc(100vw - 2 * ${margin}))`,
        maxHeight: `min(62dvh, calc(100dvh - ${clearance} - ${margin}))`,
        boxSizing: "border-box",
        display: "flex",
        flexDirection: "column",
        overflow: "hidden",
        borderRadius: `${UI_RADIUS.panel}px`,
        bgcolor: tokens.surface.panel,
        ...uiFocusSurfaceSx(live),
        animation: "matrixLeaderMenuIn 120ms ease-out",
        "@keyframes matrixLeaderMenuIn": {
          from: { opacity: 0, transform: "translateY(6px)" },
          to: { opacity: 1, transform: "none" },
        },
        "@media (prefers-reduced-motion: reduce)": { animation: "none" },
      }}
    >
      <LeaderMenuHeader {...{ badgeLabel, title, showBack }} />
      <Box
        sx={{
          minHeight: 0,
          overflowY: "auto",
          overflowX: "hidden",
          overscrollBehavior: "contain",
          p: UI_FOCUS_ITEM_GUTTER,
        }}
      >
        {body ?? <LeaderMenuGroups groups={groups ?? []} />}
        <ScrollEdges />
      </Box>
    </Box>
  );
}

function entryTitleSx(tokens: MatrixUiTokens) {
  return {
    flex: 1,
    minWidth: 0,
    textAlign: "left" as const,
    fontSize: UI_TYPE.sm,
    color: tokens.text.primary,
  };
}

function entrySx(tokens: MatrixUiTokens, current: boolean): object {
  return {
    width: "100%",
    minHeight: uiSize(28),
    display: "flex",
    alignItems: "center",
    gap: uiSize(5),
    px: uiSize(4),
    py: uiSize(2),
    borderRadius: `${UI_RADIUS.inset}px`,
    border: "1px solid transparent",
    justifyContent: "flex-start",
    bgcolor: current ? tokens.surface.selected : "transparent",
    ...uiFocusItemSx(false, false),
    "&:hover": { bgcolor: current ? tokens.surface.selected : tokens.surface.hover },
    "&:focus-visible": {
      ...uiFocusItemSx(),
      bgcolor: tokens.accent.softBg,
    },
  };
}
