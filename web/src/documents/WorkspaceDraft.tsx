import { RenameLabel, renameSlot, renameSlotSx } from "../rename/renameSlots";
import { requestDraftRename } from "../rename/renameTargets";
import { Box, IconButton, List, ListItemButton, ListItemText, Stack } from "@mui/material";
import { DescriptionOutlined, DragIndicator, MoreVert } from "@mui/icons-material";
import { lazy, type MutableRefObject, Suspense, useLayoutEffect, useState } from "react";
import { flushSync } from "react-dom";
import type { SxProps, Theme } from "@mui/material";
import type { Sortable } from "../useSortable";
import { ReliableListItemButton } from "../ReliableListItemButton";
import { FolderPickerShell } from "../SessionFolderUi";
import { useSurfaceProfile } from "../surface/SurfaceProfile";
import { Sheet } from "../Sheet";
import { DraftTrashConfirmation } from "./DraftTrashConfirmation";
import {
  draftRepository,
  useDraftLibrary,
  useWorkspaceDraftFolders,
} from "./useWorkspaceDraftStore";
import { DraftEditor, type DraftFlush, type DraftMobileChrome } from "./DraftEditor";
import { DRAFT_DRAG_TYPE, type DraftChange, type DraftMetadata } from "./model";
import { documentNotice } from "./DocumentNotifications";
import { recordUndo } from "../undoActions";
import {
  DesktopRowLeading,
  DesktopSidebarRowText,
  SidebarChromeGroup,
} from "../sessions/DesktopSidebarRowChrome";
import { useDesktopRowChrome } from "../sessions/useDesktopRowChrome";
import { ChromeAction } from "../ui/workbench/ChromeAction";
import { UI_ICON, uiSize } from "../ui/tokens/designTokens";
import { tokenVar } from "../ui/themes/variables";

const DesktopStatusLine = lazy(async () => {
  const module = await import("../desktop/DesktopStatusLine");
  return { default: module.DesktopStatusLine };
});

export type WorkspaceDraftAction = {
  draft: DraftMetadata;
  action: "menu" | "rename" | "move" | "trash";
};

interface WorkspaceDraftRowProps {
  draft: DraftMetadata;
  selected: boolean;
  sortable: Sortable;
  sx: SxProps<Theme>;
  onPick: () => void;
  onAction: (action: WorkspaceDraftAction) => void;
  desktop: boolean;
}

function DesktopWorkspaceDraftRow({
  draft,
  selected,
  sortable,
  sx,
  onPick,
  onAction,
}: WorkspaceDraftRowProps): React.JSX.Element {
  const key = `draft:${draft.id}`;
  const chrome = useDesktopRowChrome();
  return (
    <ReliableListItemButton
      disableRipple
      data-desktop-item={key}
      data-workspace-kind="draft"
      data-desktop-current={selected ? "true" : undefined}
      selected={selected}
      {...chrome.handlers}
      ref={sortable.registerItem(key)}
      style={sortable.itemStyle(key)}
      onActivate={onPick}
      sx={[
        ...(Array.isArray(sx) ? sx : [sx]),
        { minHeight: uiSize(30), py: uiSize(4), gap: uiSize(4) },
      ]}
      draggable
      onDragStart={(event) => {
        event.dataTransfer.setData(DRAFT_DRAG_TYPE, draft.id);
        event.dataTransfer.effectAllowed = "move";
      }}
    >
      <DesktopRowLeading
        glyph={<DescriptionOutlined sx={{ fontSize: UI_ICON.sm, color: tokenVar("text.muted") }} />}
        grip={
          <IconButton
            disableRipple
            className="matrix-session-grip"
            aria-label={`Drag ${draft.title}`}
            {...sortable.handleProps(key)}
            sx={{ width: uiSize(15), height: uiSize(18), p: 0, color: tokenVar("text.muted") }}
          >
            <DragIndicator sx={{ fontSize: UI_ICON.sm }} />
          </IconButton>
        }
      />
      <DesktopSidebarRowText
        title={draft.title}
        renameKey={key}
        active={selected}
        subtitle="Draft"
        actions={
          chrome.revealed ? (
            <Box
              onPointerDown={(event) => event.stopPropagation()}
              onClickCapture={(event) => {
                event.currentTarget
                  .closest<HTMLElement>("[data-desktop-item]")
                  ?.focus({ preventScroll: true });
              }}
              sx={{ display: "inline-flex" }}
            >
              <SidebarChromeGroup label={`${draft.title} actions`}>
                <ChromeAction
                  label={`Actions for ${draft.title}`}
                  shortcut="S"
                  icon={<MoreVert />}
                  inScope={chrome.focused}
                  onClick={() => onAction({ draft, action: "menu" })}
                />
              </SidebarChromeGroup>
            </Box>
          ) : null
        }
      />
    </ReliableListItemButton>
  );
}

export function WorkspaceDraftRow(props: WorkspaceDraftRowProps): React.JSX.Element {
  if (props.desktop) return <DesktopWorkspaceDraftRow {...props} />;
  return <MobileWorkspaceDraftRow {...props} />;
}

function MobileWorkspaceDraftRow({
  draft,
  selected,
  sortable,
  sx,
  onPick,
  onAction,
  desktop,
}: WorkspaceDraftRowProps): React.JSX.Element {
  const key = `draft:${draft.id}`;
  return (
    <ReliableListItemButton
      data-desktop-item={key}
      data-workspace-kind="draft"
      data-desktop-current={selected ? "true" : undefined}
      selected={selected}
      ref={sortable.registerItem(key)}
      style={sortable.itemStyle(key)}
      onActivate={onPick}
      sx={sx}
      draggable={desktop}
      onDragStart={(event) => {
        event.dataTransfer.setData(DRAFT_DRAG_TYPE, draft.id);
        event.dataTransfer.effectAllowed = "move";
      }}
    >
      <IconButton
        className="matrix-session-grip"
        aria-label={`Drag ${draft.title}`}
        {...sortable.handleProps(key)}
        sx={{
          minWidth: "2.75rem",
          minHeight: "2.75rem",
          fontSize: "inherit",
          color: "text.disabled",
        }}
      >
        <DragIndicator sx={{ fontSize: "1.125rem" }} />
      </IconButton>
      <DescriptionOutlined
        sx={{
          fontSize: "1.25rem",
          mx: 1,
          color: "text.secondary",
          flexShrink: 0,
        }}
      />
      <ListItemText
        primary={<RenameLabel>{draft.title}</RenameLabel>}
        secondary="Draft"
        slotProps={{
          primary: { noWrap: true, ...renameSlot(key, "sidebar"), sx: renameSlotSx },
          secondary: { fontSize: "0.75rem" },
        }}
      />
      <IconButton
        className="matrix-session-actions"
        aria-label={`Actions for ${draft.title}`}
        onClick={(event) => {
          event.stopPropagation();
          onAction({ draft, action: "menu" });
        }}
        sx={{ minWidth: "2.75rem", minHeight: "2.75rem" }}
      >
        <MoreVert sx={{ fontSize: "1.125rem" }} />
      </IconButton>
    </ReliableListItemButton>
  );
}

export function WorkspaceDraftPane(
  { id, beforeLeave, onAction, mobileNavigation }: {
    id: string;
    beforeLeave: MutableRefObject<DraftFlush>;
    onAction: (action: WorkspaceDraftAction) => void;
    /** Mobile only: the page owns its navigation (no session bottom nav). */
    mobileNavigation?:
      | Pick<DraftMobileChrome, "onOpenSessions">
      | undefined;
  },
): React.JSX.Element {
  const library = useDraftLibrary();
  const desktop = useSurfaceProfile().kind === "desktop";
  const draft = library.entries.find((entry) => entry.id === id);
  return (
    <Stack
      data-workspace-document={id}
      sx={{ flex: 1, height: "100%", minHeight: 0, minWidth: 0 }}
    >
      <DraftEditor
        key={id}
        id={id}
        beforeLeave={beforeLeave}
        mobileChrome={mobileNavigation && {
          ...mobileNavigation,
          onMenu: () => draft && onAction({ draft, action: "menu" }),
        }}
      />
      {desktop && (
        <Suspense fallback={null}>
          <DesktopStatusLine documentMode />
        </Suspense>
      )}
    </Stack>
  );
}

export function WorkspaceDraftActions(
  { request, onClose, beforeLeave, activeId, onRemoved }: {
    request: WorkspaceDraftAction;
    onClose: () => void;
    beforeLeave: MutableRefObject<DraftFlush>;
    activeId: string | null;
    onRemoved: () => void;
  },
): React.JSX.Element | null {
  const folders = useWorkspaceDraftFolders();
  const [action, setAction] = useState(request.action);
  const [busy, setBusy] = useState(false);
  useLayoutEffect(() => {
    if (action !== "rename") return;
    requestDraftRename(request.draft, "sidebar", async () => {
      if (activeId === request.draft.id) await beforeLeave.current();
    });
    onClose();
  }, [action]);
  const run = (operation: () => Promise<void>): void => {
    if (busy) return;
    setBusy(true);
    void (async () => {
      if (activeId === request.draft.id) await beforeLeave.current();
      await operation();
      onClose();
    })().catch((error: Error) => documentNotice(error.message)).finally(() =>
      setBusy(false)
    );
  };
  const change = (change: DraftChange) =>
    run(async () => {
      const owner = draftRepository().document(request.draft.id);
      await owner.hydrate();
      await owner.change(change);
      if (change.type === "trash") {
        if (activeId === request.draft.id) onRemoved();
        recordUndo(`"${request.draft.title || "Draft"}" moved to Trash`, [
          { kind: "restore_draft", id: request.draft.id },
        ]);
      }
    });
  if (action === "rename") return null;
  if (action === "menu") {
    return (
      <Sheet open onClose={onClose} title={request.draft.title}>
        <List>
          {(["rename", "move", "trash"] as const).map((
            item,
          ) => (
            <ListItemButton
              key={item}
              onClick={() => flushSync(() => {
                if (item === "rename") {
                  onClose();
                  requestDraftRename(request.draft, "sidebar", async () => {
                    if (activeId === request.draft.id) await beforeLeave.current();
                  });
                } else setAction(item);
              })}
            >
              <ListItemText
                primary={{
                  rename: "Rename",
                  move: "Move to…",
                  trash: "Move to Trash",
                }[item]}
              />
            </ListItemButton>
          ))}
        </List>
      </Sheet>
    );
  }
  if (action === "move") {
    return (
      <FolderPickerShell
        title={`Move ${request.draft.title}`}
        rootLabel="Top level"
        value={folders}
        current={request.draft.parent_id}
        exclude={null}
        onClose={onClose}
        onPick={(parent_id) => change({ type: "move", parent_id })}
      />
    );
  }
  return (
    <DraftTrashConfirmation
      busy={busy}
      onClose={busy ? () => {} : onClose}
      title={request.draft.title}
      onConfirm={() => change({ type: "trash" })}
    >
      The document can be restored from Trash.
    </DraftTrashConfirmation>
  );
}
