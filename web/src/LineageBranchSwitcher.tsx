import { ScrollEdges } from "@cowboy/app-shell";
import ChevronRightRounded from "@mui/icons-material/ChevronRightRounded";
import VisibilityOutlined from "@mui/icons-material/VisibilityOutlined";
import { Box, Button, ButtonBase, IconButton, Stack, Tooltip, Typography } from "@mui/material";
import FocusTrap from "@mui/material/Unstable_TrapFocus";
import { GitForkIcon } from "./GitForkIcon";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { releaseMobileComposerFocus } from "./composer/mobileComposerFocus";
import { layerAbove } from "./desktop/commands/desktopKeyOwnership";
import { branchModalAction, canOpenBranch } from "./lineage/branchModalKeys";
import { optionHalfPageSize } from "./ui/workbench/InputPickerChrome";
export { branchModalAction } from "./lineage/branchModalKeys";
import {
  isInteractiveControl,
  isTopmostDialog,
  modalHandlerShouldSkip,
} from "./desktop/commands/modalGuard";
import { desktopSessionActionSx } from "./desktop/DesktopEmbeddedControl";
import { desktopEmbeddedControlIconSx } from "./desktop/DesktopEmbeddedIcon";
import { desktopScrollbarSx } from "./desktop/desktopScrollbar";
import { LeaderKeycap } from "./desktop/commands/DesktopKeycap";
import { useDesktopCommand } from "./desktop/commands/DesktopCommandProvider";
import {
  DESKTOP_WORKSPACE_KEYS,
  desktopLeaderSequence,
} from "./desktop/commands/workspaceShortcuts";
import { ProviderIcon } from "./ProviderIcon";
import { requestPickSession } from "./sessionPickRequest";
import { requestNewFrom } from "./sessionSettingsOpen";
import { SessionHistoryPeek } from "./SessionHistoryPeek";
import { Sheet } from "./Sheet";
import { useBranchRelationCount, useLineageBranchSessions } from "./lineage/useLineageBranchStore";
import type { LineageHop } from "./ancestorHistory";
import { useSessionLineage } from "./useSessionLineage";
import {
  Action,
  CloseAction,
  FirstLineGlyph,
  Keycap,
  KeyLayerGate,
  LoadingLine,
  LoadingSurface,
  ModalLayer,
  StatusBadge,
  Text,
  UI_BORDER,
  UI_ICON,
  UI_RADIUS,
  UI_VIEWPORT_MARGIN_PX,
  UI_WEIGHT,
  uiSize,
  useUiTokens,
} from "./ui";

import {
  BranchListBody,
  buildEntries,
  entrySubtitle,
  hopToLink,
  isHopPeekable,
  type SwitcherEntry,
} from "./lineage/LineageTreeViews";
export {
  BranchListBody,
  BranchRow,
  EntryBadge,
  LineageNodeRail,
  type SwitcherEntry,
} from "./lineage/LineageTreeViews";

export { useBranchRelationCount };


interface DesktopBranchListProps {
  sessionId: string;
  entries: readonly SwitcherEntry[];
  loading: boolean;
  activeIndex: number;
  onSelectIndex: (index: number) => void;
  onOpen: (entry: SwitcherEntry) => void;
  onPeek: (hop: LineageHop) => void;
}

/** A structural rail, separate from the selectable row's fill and focus ring. */
function DesktopLineageNode({
  current,
  first,
  last,
}: {
  current: boolean;
  first: boolean;
  last: boolean;
}): React.JSX.Element {
  const tokens = useUiTokens();
  return (
    <Box
      aria-hidden
      data-lineage-rail-node
      sx={{
        position: "relative",
        width: uiSize(16),
        flexShrink: 0,
        display: "grid",
        placeItems: "center",
        "&::before": {
          content: '""',
          position: "absolute",
          // Adjacent segments meet in the middle of the two-design-pixel gap.
          top: first ? "50%" : uiSize(-1),
          bottom: last ? "50%" : uiSize(-1),
          left: "calc(50% - 0.5px)",
          width: "1px",
          bgcolor: tokens.border.subtle,
        },
        "&::after": {
          content: '""',
          position: "relative",
          width: uiSize(current ? 8 : 6),
          height: uiSize(current ? 8 : 6),
          borderRadius: "50%",
          bgcolor: current ? tokens.accent.main : tokens.text.muted,
        },
      }}
    />
  );
}

function DesktopLineageRow({
  entry,
  index,
  total,
  selected,
  onSelectIndex,
  onOpen,
  onPeek,
  onPointerMove,
}: Pick<DesktopBranchListProps, "onSelectIndex" | "onOpen" | "onPeek"> & {
  entry: SwitcherEntry;
  index: number;
  total: number;
  selected: boolean;
  onPointerMove: (event: React.MouseEvent, index: number) => void;
}): React.JSX.Element {
  const tokens = useUiTokens();
  const current = entry.section === "current";
  const interactive = canOpenBranch(entry);
  const peekHop = isHopPeekable(entry.hop) ? entry.hop : null;
  return (
    <Box
      component="li"
      data-lineage-row-index={index}
      data-lineage-cursor={selected ? "true" : undefined}
      data-lineage-current={current ? "true" : undefined}
      onMouseMove={interactive ? (event) => onPointerMove(event, index) : undefined}
      onFocusCapture={() => onSelectIndex(index)}
      sx={{ display: "flex", gap: uiSize(4), minWidth: 0 }}
    >
      <DesktopLineageNode current={current} first={index === 0} last={index === total - 1} />
      <Box
        data-lineage-row-card
        sx={{
          flex: 1,
          minWidth: 0,
          display: "flex",
          alignItems: "center",
          borderRadius: `${UI_RADIUS.inset}px`,
          border: `1px solid ${current ? tokens.accent.softBorder : "transparent"}`,
          bgcolor: current
            ? tokens.accent.softBg
            : selected
              ? tokens.surface.selected
              : "transparent",
          boxShadow: selected ? UI_BORDER.focusItem : "none",
          ...(interactive && !current && !selected
            ? { "&:hover": { bgcolor: tokens.surface.hover } }
            : {}),
        }}
      >
        <Box
          component={interactive ? ButtonBase : "div"}
          aria-current={current ? "true" : undefined}
          data-lineage-open-index={index}
          tabIndex={interactive ? 0 : -1}
          onClick={interactive ? () => onOpen(entry) : undefined}
          sx={{
            flex: 1,
            minWidth: 0,
            display: "flex",
            alignItems: "center",
            justifyContent: "flex-start",
            gap: uiSize(6),
            px: uiSize(8),
            py: uiSize(6),
            borderRadius: `${UI_RADIUS.inset}px`,
            textAlign: "left",
            outline: "none",
          }}
        >
          <FirstLineGlyph linePx={12.5} lineHeight={1.48} sx={{ width: UI_ICON.sm }}>
            <ProviderIcon
              provider={entry.provider}
              data-lineage-provider-icon={entry.provider}
              sx={{ fontSize: UI_ICON.sm, flexShrink: 0 }}
            />
          </FirstLineGlyph>
          <Box sx={{ flex: 1, minWidth: 0 }}>
            <Text
              role="body"
              truncate
              tone={interactive ? "primary" : "secondary"}
              weight={current ? UI_WEIGHT.strong : UI_WEIGHT.medium}
            >
              {entry.title}
            </Text>
            <Text role="micro" tone="muted" truncate>
              {entrySubtitle(entry)}
            </Text>
          </Box>
          {entry.badge && (
            <StatusBadge
              label={entry.badge}
              tone={current ? "accent" : "neutral"}
              size="xs"
              sx={
                entry.badge === "In Trash"
                  ? {
                      color: tokens.text.muted,
                      bgcolor: tokens.surface.subtle,
                      borderColor: tokens.border.subtle,
                    }
                  : undefined
              }
            />
          )}
          {entry.openable && !entry.badge && (
            <ChevronRightRounded
              sx={{ fontSize: UI_ICON.sm, color: tokens.text.muted, flexShrink: 0 }}
            />
          )}
        </Box>
        {peekHop && (
          <Tooltip title="Peek read-only (p)">
            <Box component="span" sx={{ flexShrink: 0, mr: uiSize(6) }}>
              <Action
                variant="ghost"
                iconOnly
                ariaLabel="Peek ancestor"
                icon={<VisibilityOutlined />}
                shortcut={selected ? "P" : undefined}
                onClick={() => onPeek(peekHop)}
                sx={{
                  width: uiSize(44),
                  color: selected ? tokens.text.secondary : tokens.text.muted,
                }}
              />
            </Box>
          </Tooltip>
        )}
      </Box>
    </Box>
  );
}

function DesktopBranchTimeline({
  sessionId,
  entries,
  loading,
  activeIndex,
  ...actions
}: DesktopBranchListProps): React.JSX.Element {
  const pointer = useRef<{ x: number; y: number } | null>(null);
  return (
    <Box
      data-lineage-branch-list={sessionId}
      sx={{ flex: 1, minHeight: 0, overflowY: "auto", p: uiSize(10), ...desktopScrollbarSx }}
    >
      {loading && entries.length <= 1 && (
        <LoadingSurface name="branches">
          <LoadingLine
            label="Loading branches…"
            size="xs"
            sx={{ justifyContent: "center", py: uiSize(8) }}
          />
        </LoadingSurface>
      )}
      <Stack component="ul" gap={uiSize(2)} sx={{ listStyle: "none", m: 0, p: 0 }}>
        {entries.map((entry, index) => (
          <DesktopLineageRow
            key={entry.key}
            entry={entry}
            index={index}
            total={entries.length}
            selected={index === activeIndex}
            {...actions}
            onPointerMove={(event, next) => {
              // Scrolling a keyboard-selected row under a stationary pointer
              // must not move the cursor back to the hovered row.
              if (pointer.current?.x === event.clientX && pointer.current.y === event.clientY)
                return;
              pointer.current = { x: event.clientX, y: event.clientY };
              actions.onSelectIndex(next);
            }}
          />
        ))}
      </Stack>
      <ScrollEdges />
    </Box>
  );
}

function DesktopBranchFooter({
  canMove,
  canOpen,
  onNewFork,
}: {
  canMove: boolean;
  canOpen: boolean;
  onNewFork: () => void;
}): React.JSX.Element {
  const tokens = useUiTokens();
  return (
    <Box
      sx={{
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        flexWrap: "wrap",
        gap: uiSize(10),
        px: uiSize(12),
        py: uiSize(8),
        flexShrink: 0,
        borderTop: `1px solid ${tokens.border.subtle}`,
        bgcolor: tokens.surface.subtle,
      }}
    >
      <Box
        data-lineage-shortcut-hints
        sx={{ display: "flex", alignItems: "center", gap: uiSize(10) }}
      >
        {[
          { keys: "J/K", label: "Move", live: canMove },
          { keys: "↵", label: "Open", live: canOpen },
        ].map(({ keys, label, live }) => (
          <Box key={keys} sx={{ display: "inline-flex", alignItems: "center", gap: uiSize(4) }}>
            <Keycap keys={keys} size="xs" state={live ? "available" : "inactive"} />
            <Text role="micro" tone="muted">
              {label}
            </Text>
          </Box>
        ))}
      </Box>
      <Action
        variant="primary"
        icon={<GitForkIcon />}
        shortcut="F"
        onClick={onNewFork}
        sx={{ ml: "auto" }}
      >
        New fork or switch agent…
      </Action>
    </Box>
  );
}

/** Desktop only: the portal host supplies the viewport, ModalLayer owns the
 * scrim and centering, and the existing history preview can stack over it. */
export function DesktopBranchSwitcherView({
  covered = false,
  onClose,
  onNewFork,
  ...list
}: DesktopBranchListProps & {
  covered?: boolean;
  onClose: () => void;
  onNewFork: () => void;
}): React.JSX.Element {
  const tokens = useUiTokens();
  const frame = useRef<HTMLDivElement>(null);
  const go = useRef<number | null>(null);
  const [nativeActionFocused, setNativeActionFocused] = useState(false);
  const margin = `${UI_VIEWPORT_MARGIN_PX * 2}px`;
  useLayoutEffect(() => {
    if (covered) return;
    frame.current
      ?.querySelector(`[data-lineage-row-index="${list.activeIndex}"]`)
      ?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [covered, list.activeIndex, list.entries.length]);

  const actionOwnsEnter = (target: EventTarget | null) =>
    isInteractiveControl(target) &&
    target instanceof Element &&
    !target.closest("[data-lineage-open-index]");
  const handleKey = (event: React.KeyboardEvent<HTMLDivElement>): void => {
    // The v4 layer itself is an exclusive popup. It owns these keys, but
    // a dialog layered above it (e.g. the history preview) must take over.
    if (covered || modalHandlerShouldSkip(event.nativeEvent, frame.current, { allowPopup: true }))
      return;
    const options = frame.current?.querySelector<HTMLElement>("[data-lineage-branch-list]");
    const row = options?.querySelector<HTMLElement>('[data-lineage-row-index]');
    const action = branchModalAction(event.nativeEvent, list.entries, list.activeIndex, go,
      options ? optionHalfPageSize(options, row ?? undefined) : 8);
    if (!action || (action.kind === "open" && actionOwnsEnter(event.target))) return;
    event.preventDefault();
    event.stopPropagation();
    switch (action.kind) {
      case "consume":
        break;
      case "move":
        list.onSelectIndex(action.index);
        frame.current
          ?.querySelector<HTMLElement>(`[data-lineage-open-index="${action.index}"]`)
          ?.focus({ preventScroll: true });
        break;
      case "open":
        list.onOpen(action.entry);
        break;
      case "peek":
        list.onPeek(action.hop);
        break;
      case "fork":
        onNewFork();
        break;
      case "close":
        onClose();
        break;
    }
  };

  return (
    <ModalLayer onDismiss={onClose}>
      <FocusTrap
        open
        isEnabled={() => !covered && isTopmostDialog(frame.current) && !layerAbove(frame.current)}
      >
        <Box
          ref={frame}
          role="dialog"
          aria-modal="true"
          aria-label="Branches & lineage"
          tabIndex={-1}
          data-desktop-lineage-modal
          onKeyDown={handleKey}
          onFocusCapture={(event) => setNativeActionFocused(actionOwnsEnter(event.target))}
          sx={{
            display: "flex",
            flexDirection: "column",
            width: `min(${uiSize(460)}, calc(100vw - ${margin}))`,
            maxWidth: "100%",
            maxHeight: `calc(100vh - ${margin})`,
            minHeight: 0,
            outline: "none",
            bgcolor: tokens.surface.panel,
            border: `1px solid ${tokens.border.subtle}`,
            borderRadius: `${UI_RADIUS.panel}px`,
            boxShadow: tokens.shadow.overlay,
            overflow: "hidden",
          }}
        >
          <KeyLayerGate live={!covered}>
            <Box
              data-desktop-modal-keys="own"
              sx={{
                display: "flex",
                alignItems: "center",
                gap: uiSize(8),
                px: uiSize(12),
                py: uiSize(8),
                borderBottom: `1px solid ${tokens.border.subtle}`,
                flexShrink: 0,
              }}
            >
              <GitForkIcon
                sx={{ color: tokens.accent.main, fontSize: UI_ICON.md, flexShrink: 0 }}
              />
              <Text
                role="body"
                as="h2"
                weight={UI_WEIGHT.heading}
                sx={{ flex: 1, minWidth: 0, m: 0 }}
              >
                Branches & lineage
              </Text>
              <CloseAction subject="branches and lineage" onClick={onClose} />
            </Box>
            <DesktopBranchTimeline {...list} />
            <DesktopBranchFooter
              canMove={list.entries.length > 1}
              canOpen={!nativeActionFocused && canOpenBranch(list.entries[list.activeIndex])}
              onNewFork={onNewFork}
            />
          </KeyLayerGate>
        </Box>
      </FocusTrap>
    </ModalLayer>
  );
}

export function MobileBranchListSection({
  sessionId,
  open,
  onClose,
  onSwitchSession,
}: {
  sessionId: string;
  open: boolean;
  onClose: () => void;
  onSwitchSession?: ((id: string) => void) | undefined;
}): React.JSX.Element {
  const { session, sessions } = useLineageBranchSessions(sessionId);
  const { lineage, loadingLineage } = useSessionLineage(sessionId, open);
  const [activeIndex, setActiveIndex] = useState(0);
  const [peekHop, setPeekHop] = useState<LineageHop | null>(null);
  const entries = useMemo(
    () => buildEntries(sessionId, session?.title ?? sessionId, session?.provider ?? "", lineage?.hops ?? [], lineage?.branches ?? []),
    [lineage, session?.provider, session?.title, sessionId],
  );
  const openEntry = useCallback((entry: SwitcherEntry): void => {
    if (entry.section === "current") { onClose(); return; }
    if (entry.openable) {
      if (onSwitchSession) {
        onSwitchSession(entry.sessionId);
      } else {
        onClose();
        requestPickSession(entry.sessionId, sessions.find((s) => s.id === entry.sessionId));
      }
      return;
    }
    if (isHopPeekable(entry.hop)) setPeekHop(entry.hop);
  }, [onClose, onSwitchSession, sessions]);
  const handleNewFork = useCallback((): void => {
    onClose();
    requestNewFrom(sessionId);
  }, [onClose, sessionId]);
  return (
    <>
      <BranchListBody
        sessionId={sessionId}
        desktop={false}
        entries={entries}
        loading={loadingLineage}
        activeIndex={activeIndex}
        onSelectIndex={setActiveIndex}
        onOpen={openEntry}
        onPeek={setPeekHop}
        onNewFork={handleNewFork}
      />
      {peekHop && (
        <SessionHistoryPeek
          open
          onClose={(): void => setPeekHop(null)}
          link={hopToLink(peekHop)}
          session={sessions.find((s) => s.id === peekHop.session_id)}
          lineage={{ childSessionId: sessionId, hopId: peekHop.session_id, edgeVersion: peekHop.edge_version, beforeSeq: peekHop.before_seq }}
        />
      )}
    </>
  );
}

export function BranchSwitcherModal({
  sessionId,
  open,
  desktop,
  onClose,
}: {
  sessionId: string;
  open: boolean;
  desktop: boolean;
  onClose: () => void;
}): React.JSX.Element {
  const { session, sessions } = useLineageBranchSessions(sessionId);
  const { lineage, loadingLineage } = useSessionLineage(sessionId, open);
  const [activeIndex, setActiveIndex] = useState(0);
  const [peekHop, setPeekHop] = useState<LineageHop | null>(null);

  const entries = useMemo(
    () =>
      buildEntries(
        sessionId,
        session?.title ?? sessionId,
        session?.provider ?? "",
        lineage?.hops ?? [],
        lineage?.branches ?? [],
      ),
    [lineage, session?.provider, session?.title, sessionId],
  );

  useEffect(() => {
    if (!open) return;
    const cur = entries.findIndex((entry) => entry.section === "current");
    setActiveIndex(cur >= 0 ? cur : 0);
  }, [entries.length, open]);

  const openEntry = useCallback(
    (entry: SwitcherEntry): void => {
      if (entry.section === "current") { onClose(); return; }
      if (entry.openable) {
        onClose();
        requestPickSession(entry.sessionId, sessions.find((s) => s.id === entry.sessionId));
        return;
      }
      if (isHopPeekable(entry.hop)) setPeekHop(entry.hop);
    },
    [onClose, sessions],
  );

  const handleNewFork = useCallback((): void => {
    onClose();
    requestNewFrom(sessionId);
  }, [onClose, sessionId]);

  const body = (
    <BranchListBody
      sessionId={sessionId}
      desktop={desktop}
      entries={entries}
      loading={loadingLineage}
      activeIndex={activeIndex}
      onSelectIndex={setActiveIndex}
      onOpen={openEntry}
      onPeek={setPeekHop}
      onNewFork={handleNewFork}
    />
  );

  return (
    <>
      {desktop ? (
        open &&
        createPortal(
          <Box sx={{ position: "fixed", inset: 0, zIndex: (theme) => theme.zIndex.modal }}>
            <DesktopBranchSwitcherView
              sessionId={sessionId}
              entries={entries}
              loading={loadingLineage}
              activeIndex={activeIndex}
              covered={peekHop !== null}
              onSelectIndex={setActiveIndex}
              onOpen={openEntry}
              onPeek={setPeekHop}
              onNewFork={handleNewFork}
              onClose={onClose}
            />
          </Box>,
          document.body,
        )
      ) : (
        <Sheet open={open} onClose={onClose} title="Branches & lineage" forceSheet mobileDismiss="footer" portal>
          <Box sx={{ pt: 0.5, pb: 0.5 }}>{body}</Box>
        </Sheet>
      )}
      {peekHop && (
        <SessionHistoryPeek
          open
          onClose={(): void => setPeekHop(null)}
          link={hopToLink(peekHop)}
          session={sessions.find((s) => s.id === peekHop.session_id)}
          lineage={{ childSessionId: sessionId, hopId: peekHop.session_id, edgeVersion: peekHop.edge_version, beforeSeq: peekHop.before_seq }}
        />
      )}
    </>
  );
}

/** Desktop top-bar branch trigger + `␣SB` command palette registration.
 *  Hidden on ordinary unbranched sessions so the toolbar stays uncluttered. */
export function DesktopBranchSwitcherTrigger({
  sessionId,
}: {
  sessionId: string;
}): React.JSX.Element | null {
  const relationCount = useBranchRelationCount(sessionId);
  const [open, setOpen] = useState(false);

  useDesktopCommand(
    useMemo(
      () => ({
        id: "session.branches",
        title: "Switch Branch or Lineage",
        description: "Jump between ancestor conversations and sibling forks",
        group: "Session",
        sequence: desktopLeaderSequence(DESKTOP_WORKSPACE_KEYS.sessionsBranches),
        surface: "session" as const,
        when: () => Boolean(sessionId),
        run: () => setOpen(true),
      }),
      [sessionId],
    ),
  );

  if (relationCount === 0) {
    return (
      <BranchSwitcherModal
        sessionId={sessionId}
        open={open}
        desktop
        onClose={(): void => setOpen(false)}
      />
    );
  }

  return (
    <>
      <Tooltip title="Switch branch or inspect conversation lineage (␣SB)">
        <span>
          <Button
            data-desktop-item="topbar-branches"
            data-desktop-topbar-action="branches"
            data-desktop-branch-switcher
            size="small"
            color="inherit"
            variant="outlined"
            startIcon={<GitForkIcon sx={{ ...desktopEmbeddedControlIconSx(), color: "primary.main" }} />}
            onClick={(): void => setOpen(true)}
            sx={desktopSessionActionSx({ open, minWidth: 96 })}
          >
            <Stack direction="row" spacing={0.5} alignItems="center">
              <Typography component="span" variant="caption" sx={{ fontWeight: 600, lineHeight: 1 }}>
                Branches
              </Typography>
              <LeaderKeycap leaderKey={DESKTOP_WORKSPACE_KEYS.sessionsBranches} />
            </Stack>
          </Button>
        </span>
      </Tooltip>
      <BranchSwitcherModal
        sessionId={sessionId}
        open={open}
        desktop
        onClose={(): void => setOpen(false)}
      />
    </>
  );
}

/** Mobile bottom-workbench branch trigger (docs/ux-principles.md: operate
 *  below, >= 44px touch target). Opens a portaled bottom Sheet with footer
 *  dismiss while preserving draft/scroll. */
export function MobileBranchSwitcherButton({
  sessionId,
}: {
  sessionId: string;
}): React.JSX.Element | null {
  const relationCount = useBranchRelationCount(sessionId);
  const [open, setOpen] = useState(false);
  if (relationCount === 0) return null;
  return (
    <>
      <Tooltip title="Branches & lineage">
        <IconButton
          aria-label="branches and lineage"
          data-mobile-branch-switcher
          onPointerDown={(event): void => {
            if (event.pointerType === "touch") releaseMobileComposerFocus();
          }}
          onClick={(event): void => {
            releaseMobileComposerFocus();
            setOpen(true);
            event.currentTarget.blur();
          }}
          sx={{ flexShrink: 0, minWidth: 44, minHeight: 44, color: "primary.main" }}
        >
          <GitForkIcon fontSize="small" />
        </IconButton>
      </Tooltip>
      <BranchSwitcherModal
        sessionId={sessionId}
        open={open}
        desktop={false}
        onClose={(): void => setOpen(false)}
      />
    </>
  );
}
