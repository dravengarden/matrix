import { ScrollEdges } from "@cowboy/app-shell";
import { DragIndicator } from "@mui/icons-material";
import { Box, Collapse, IconButton, Stack, Typography } from "@mui/material";
import { Suspense } from "react";
import {
  COMPOSER_STACK_DISCLOSURE_TIMEOUT,
  composerStackDisclosureSx,
} from "../composerStackDisclosure";
import { HintTooltip } from "../HintTooltip";
import { NativeDeliveryRow } from "../NativeDeliveryRow";
import { type PendingArrival, pendingRowMatchesArrival } from "../pendingPanelState";
import type { AvailableCommand, Status } from "../protocol";
import type { SessionContext } from "../sessionContext";
import type { QueuedMessage } from "../store/types";
import type { useSortable } from "../useSortable";
import { OptimisticDraftRow } from "./OptimisticDraftRow";
import { DesktopContextShortcut, TOOLBAR_ICON_BTN } from "./PendingComposeBar";
import { PendingPanelRow } from "./PendingRow";
import {
  desktopPendingRowSx,
  type PendingEditController,
  ROW_ACTIONS_INLINE,
} from "./pendingRowHelpers";

type SortableHandle = ReturnType<typeof useSortable>;

export interface PendingPanelListContentProps {
  desktop: boolean;
  keyboardOpen: boolean;
  kind: "queued" | "draft";
  sessionId: string;
  status: Status;
  nextAgentContext?: SessionContext | undefined;
  count: number;
  nativeItems: QueuedMessage[];
  byId: Map<string, QueuedMessage>;
  sortable: SortableHandle;
  scrollRef: React.RefObject<HTMLDivElement | null>;
  visuallyCollapsed: boolean;
  mobileFloatingEdit: boolean;
  editingId: string | null;
  reordering: boolean;
  arrivalFlash: PendingArrival | null;
  desktopActiveEditId?: string | null | undefined;
  desktopPreferredFocusId?: string | null | undefined;
  onRevealArrivalRow: () => void;
  rowCommands: () => AvailableCommand[];
  hasResumeKeyboardSurface: boolean;
  resumeRowKeyboardSurface: () => void;
  editRow: (id: string) => void;
  finishRowEdit: (id: string) => void;
  registerEditController: (controller: PendingEditController | null) => void;
}

export function PendingPanelListContent(props: PendingPanelListContentProps): React.JSX.Element {
  const {
    desktop,
    kind,
    sessionId,
    count,
    editingId,
    visuallyCollapsed,
    mobileFloatingEdit,
    sortable,
    onRevealArrivalRow: revealArrivalRow,
  } = props;
  return (
    <Collapse
      in={!visuallyCollapsed}
      timeout={COMPOSER_STACK_DISCLOSURE_TIMEOUT}
      onEntered={revealArrivalRow}
      sx={{
        ...composerStackDisclosureSx(!visuallyCollapsed),
        ...(desktop && { "& .MuiCollapse-wrapperInner": { contain: "layout paint" } }),
      }}
    >
      <Stack
        spacing={desktop ? 0 : 0.5}
        ref={props.scrollRef}
        data-mobile-pending-scrollport={!desktop && !visuallyCollapsed ? "true" : undefined}
        data-desktop-pending-list={desktop ? "true" : undefined}
        data-desktop-aux-list={desktop ? "true" : undefined}
        sx={{
          px: mobileFloatingEdit ? 0 : 0.5,
          pt: mobileFloatingEdit ? 0 : 0.5,
          pb: mobileFloatingEdit ? 0 : 0.5,
          ...(!desktop &&
            !mobileFloatingEdit && {
              maxHeight: "30vh",
              overflowY: visuallyCollapsed ? "hidden" : "auto",
              overscrollBehavior: visuallyCollapsed ? "auto" : "contain",
              WebkitOverflowScrolling: visuallyCollapsed ? "auto" : "touch",
            }),
          ...(desktop && {
            // Allocate the focused scrollport in one layout. The disclosure
            // fades its contents, not the workbench geometry or editor.
            maxHeight: 176,
            overflowY: "auto",
            overscrollBehavior: "contain",
            "[data-desktop-focused='true'] &": { maxHeight: "min(52vh, 640px)" },
          }),
        }}
      >
        <PendingPanelNativeSection
          sessionId={sessionId}
          nativeItems={props.nativeItems}
          hasNextTurn={sortable.order.length > 0}
        />
        {sortable.order.map((id) => {
          const index = sortable.order.indexOf(id);
          const m = props.byId.get(id);
          if (!m) return null;
          // Saving an open edit gives its own row a delivery status. Keep that
          // row's editor mounted: swapping it out remounts it on the echo, which
          // starts a fresh autosave and flickers forever.
          const optimistic = m.status !== undefined && (desktop || editingId !== m.id);
          const leadingHandle = editingId !== m.id && !optimistic && !m.schedule && count > 1;
          const arrivalFlashActive = pendingRowMatchesArrival(m, props.arrivalFlash);
          const isCurrentDesktopRow = desktop
            ? props.desktopActiveEditId === m.id
            : editingId === m.id;
          return (
            <Stack
              key={m.id}
              data-mobile-pending-row={!desktop ? "true" : undefined}
              data-mobile-pending-row-editing={!desktop && editingId === m.id ? "true" : undefined}
              data-pending-row-flash={arrivalFlashActive ? "true" : undefined}
              {...(desktop
                ? {
                    "data-desktop-item": m.id,
                    "data-desktop-current": isCurrentDesktopRow ? "true" : undefined,
                    "data-desktop-preferred":
                      props.desktopPreferredFocusId === m.id ? "true" : undefined,
                    tabIndex: -1,
                  }
                : {})}
              ref={sortable.registerItem(m.id)}
              style={sortable.itemStyle(m.id)}
              direction="row"
              alignItems="center"
              spacing={0.5}
              sx={desktop ? desktopPendingRowSx(index, leadingHandle) : undefined}
            >
              {leadingHandle && desktop && (
                <DesktopReorderGrip
                  reordering={props.reordering}
                  handleProps={sortable.handleProps(m.id)}
                />
              )}
              {leadingHandle && !desktop && (
                <MobileReorderGrip
                  reordering={props.reordering}
                  handleProps={sortable.handleProps(m.id)}
                />
              )}
              <Box
                sx={{
                  flex: 1,
                  minWidth: 0,
                  borderRadius: 1,
                  outline: "2px solid",
                  outlineColor: arrivalFlashActive ? "primary.main" : "transparent",
                  transition: (theme) =>
                    theme.transitions.create("outline-color", { duration: 400 }),
                  "@media (prefers-reduced-motion: reduce)": { transition: "none" },
                }}
              >
                {optimistic ? (
                  <OptimisticDraftRow sessionId={sessionId} kind={kind} message={m} />
                ) : (
                  <PendingPanelRow
                    desktop={desktop}
                    kind={kind}
                    sessionId={sessionId}
                    message={m}
                    status={props.status}
                    nextAgentContext={props.nextAgentContext}
                    onlyQueuedMessage={count === 1}
                    commands={props.rowCommands}
                    editing={!desktop && editingId === m.id}
                    desktopEditing={desktop && props.desktopActiveEditId === m.id}
                    keyboardOpen={props.keyboardOpen}
                    onResumeKeyboardSurface={
                      props.hasResumeKeyboardSurface ? props.resumeRowKeyboardSurface : undefined
                    }
                    onEditRow={props.editRow}
                    onEditRowDone={props.finishRowEdit}
                    onEditController={props.registerEditController}
                  />
                )}
              </Box>
            </Stack>
          );
        })}
        <ScrollEdges />
      </Stack>
    </Collapse>
  );
}

function DesktopReorderGrip({
  reordering,
  handleProps,
}: {
  reordering: boolean;
  handleProps: ReturnType<SortableHandle["handleProps"]>;
}): React.JSX.Element {
  return (
    <Box
      className="cowboy-pending-grip"
      sx={{
        position: "absolute",
        left: 0,
        top: 0,
        bottom: 0,
        width: "1.25rem",
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        opacity: reordering ? 1 : 0,
        transition: "opacity 120ms ease",
      }}
    >
      <Suspense fallback={null}>
        <DesktopContextShortcut badge="O" itemScoped placement="corner">
          <HintTooltip
            title="Drag to reorder"
            shortcut="O"
            detail="J/K move · Shift+J/K moves directly · Esc done"
          >
            <IconButton
              {...handleProps}
              aria-label="Drag to reorder"
              sx={{
                width: "1.25rem",
                height: "2rem",
                p: 0,
                borderRadius: 1,
                color: "text.disabled",
                cursor: "grab",
                "& .MuiSvgIcon-root": { fontSize: "1rem" },
              }}
            >
              <DragIndicator />
            </IconButton>
          </HintTooltip>
        </DesktopContextShortcut>
      </Suspense>
    </Box>
  );
}

function MobileReorderGrip({
  reordering,
  handleProps,
}: {
  reordering: boolean;
  handleProps: ReturnType<SortableHandle["handleProps"]>;
}): React.JSX.Element {
  const gripSize = 44;
  return (
    <Box
      sx={{
        position: "relative",
        width: gripSize,
        height: gripSize,
        flexShrink: 0,
        display: reordering ? "inline-flex" : "none",
        [ROW_ACTIONS_INLINE]: { display: "inline-flex", width: gripSize },
      }}
    >
      <IconButton
        {...handleProps}
        aria-label="Drag to reorder"
        sx={{
          ...TOOLBAR_ICON_BTN,
          position: "absolute",
          inset: 0,
          width: gripSize,
          height: gripSize,
          color: "text.disabled",
          display: reordering ? "inline-flex" : "none",
          [ROW_ACTIONS_INLINE]: { display: "inline-flex" },
        }}
      >
        <DragIndicator fontSize="small" />
      </IconButton>
    </Box>
  );
}

function PendingPanelNativeSection({
  sessionId,
  nativeItems,
  hasNextTurn,
}: {
  sessionId: string;
  nativeItems: QueuedMessage[];
  hasNextTurn: boolean;
}): React.JSX.Element | null {
  if (nativeItems.length === 0) return null;
  return (
    <Box sx={{ px: 1, pb: 1 }}>
      <Typography variant="caption" color="text.secondary">
        Current turn
      </Typography>
      {nativeItems.map((item) => (
        <NativeDeliveryRow key={item.id} sessionId={sessionId} row={item} />
      ))}
      {hasNextTurn && (
        <Typography variant="caption" color="text.secondary">
          Next turn
        </Typography>
      )}
    </Box>
  );
}
