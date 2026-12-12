import { HistoryOutlined, SaveAlt } from "@mui/icons-material";
import { Alert, Box, Button, IconButton, Stack, TextField, Tooltip, Typography } from "@mui/material";
import type { MutableRefObject, ReactNode } from "react";
import type { ComposerEditorHandle } from "../composer/PlatformComposerEditor";
import { isInputVimNormal } from "../desktop/vim/inputVim";
import { imeOwnsEditable, isImeKeyEvent } from "../imeKey";
import { LeaderKeycap } from "../desktop/commands/DesktopKeycap";
import {
  DESKTOP_DOCUMENT_KEYS,
  desktopWorkspaceSequence,
} from "../desktop/commands/workspaceShortcuts";
import { HintTooltip } from "../HintTooltip";
import { Kbd } from "../Kbd";
import { DownloadIcon, EllipsisIcon, HistoryIcon, PanelLeftIcon } from "./draftChromeIcons";
import { desktopDraftActionSx, floatingMaterialSx } from "./DraftEditorToolbars";

function DraftFocusTopBar({
  historyLoading,
  onOpenSessions,
  onOpenHistory,
  onExport,
  onMenu,
}: {
  historyLoading: boolean;
  onOpenSessions: () => void;
  onOpenHistory: () => void;
  onExport: () => void;
  onMenu: () => void;
}): React.JSX.Element {
  const mobileChrome = { onOpenSessions, onMenu };
  return (
    <Box
      data-draft-floating-navigation
      sx={{
        position: "absolute",
        top: 0,
        left: 0,
        right: 0,
        px: "18px",
        pt: 1,
        zIndex: 1,
        pointerEvents: "none",
        "& button": { pointerEvents: "auto" },
      }}
    >
      <Stack direction="row" alignItems="center" justifyContent="space-between" sx={{ mx: "-8px" }}>
        <IconButton
          aria-label="Open sessions"
          onClick={mobileChrome.onOpenSessions}
          sx={{
            ...floatingMaterialSx,
            color: "text.primary",
            width: 48,
            height: 48,
          }}
        >
          <PanelLeftIcon />
        </IconButton>
        <Stack
          direction="row"
          alignItems="center"
          sx={{ ...floatingMaterialSx, height: 48, px: 0.5 }}
        >
          <IconButton
            disabled={historyLoading}
            aria-label="Recovery history"
            onClick={onOpenHistory}
          >
            <HistoryIcon />
          </IconButton>
          <IconButton aria-label="Export Markdown" onClick={onExport}>
            <DownloadIcon />
          </IconButton>
          <IconButton aria-label="Draft actions" onClick={mobileChrome.onMenu}>
            <EllipsisIcon />
          </IconButton>
        </Stack>
      </Stack>
    </Box>
  );
}

function DraftStandardTitleBar({
  desktop,
  titleField,
  titleMode,
  historyLoading,
  onOpenHistory,
  onExport,
}: {
  desktop: boolean;
  titleField: ReactNode;
  titleMode: string | null;
  historyLoading: boolean;
  onOpenHistory: () => void;
  onExport: () => void;
}): React.JSX.Element {
  return (
    <Stack
      direction="row"
      alignItems="center"
      spacing={desktop ? "0.25rem" : 1}
      sx={{
        ...(desktop
          ? {
              "& .MuiIconButton-root": desktopDraftActionSx,
              "@container draft-editor (max-width: 20rem)": {
                "& .MuiIconButton-root": { display: "none" },
              },
            }
          : {}),
        px: desktop ? "1rem" : 1,
        py: desktop ? "0.375rem" : 0.5,
        borderBottom: 1,
        borderColor: "divider",
      }}
    >
      {titleField}
      {desktop && titleMode !== null && (
        // While the title owns focus it names the way back to the body
        // and the keys of its current mode (FOCUS.md "Draft document").
        <Box
          component="span"
          role="note"
          data-draft-title-hint={titleMode}
          sx={{
            display: "inline-flex",
            alignItems: "center",
            flexShrink: 0,
            gap: "0.25rem",
            mr: "0.5rem",
            color: "text.secondary",
            typography: "caption",
            whiteSpace: "nowrap",
            "@container draft-editor (max-width: 28rem)": {
              display: "none",
            },
          }}
        >
          {(titleMode === "normal"
            ? [
                ["J", "body"],
                ["I", "edit"],
                ["Esc", "back"],
              ]
            : titleMode === "insert"
              ? [
                  ["Esc", "normal"],
                  ["↵", "body"],
                ]
              : [
                  ["↵", "body"],
                  ["Esc", "back"],
                ]
          ).map(([key, label]) => (
            <Box
              key={key}
              component="span"
              sx={{
                display: "inline-flex",
                alignItems: "center",
                mr: "0.375rem",
              }}
            >
              <Kbd keys={key!} variant="context" />
              <Box component="span" sx={{ ml: "0.25rem" }}>
                {label}
              </Box>
            </Box>
          ))}
        </Box>
      )}
      {desktop && (
        <HintTooltip
          title="Go to the title"
          shortcut={desktopWorkspaceSequence(DESKTOP_DOCUMENT_KEYS.title)}
          detail="Or k / ↑ on the first line"
        >
          <Box
            component="span"
            data-draft-title-shortcut
            sx={{ display: "inline-flex", flexShrink: 0 }}
          >
            <LeaderKeycap leaderKey={DESKTOP_DOCUMENT_KEYS.title} />
          </Box>
        </HintTooltip>
      )}
      {/* Desktop shows these actions once, in the bottom document bar
                with their leader slots; Mobile keeps them beside the title. */}
      {!desktop && (
        <>
          <Tooltip title="Recovery history">
            <IconButton
              disabled={historyLoading}
              aria-label="Recovery history"
              onClick={onOpenHistory}
            >
              <HistoryOutlined />
            </IconButton>
          </Tooltip>
          <Tooltip title="Export Markdown">
            <IconButton aria-label="Export Markdown" onClick={onExport}>
              <SaveAlt />
            </IconButton>
          </Tooltip>
        </>
      )}
    </Stack>
  );
}

function DraftEditorStatusBanners({
  focusLayout,
  deleted,
  error,
  syncError,
  phase,
  onRestore,
  onRecoverCopy,
  onRetry,
}: {
  focusLayout: boolean;
  deleted: boolean;
  error: string | null;
  syncError: string | null;
  phase: string;
  onRestore: () => void;
  onRecoverCopy: () => void;
  onRetry: () => void;
}): React.JSX.Element {
  const current = { deleted };
  return (
    <>
      {current.deleted && (
        <Alert
          sx={focusLayout ? { mt: "56px" } : undefined}
          severity="warning"
          action={
            <Button color="inherit" onClick={onRestore}>
              Restore draft
            </Button>
          }
        >
          This draft is in Trash. Restore it to keep editing.
        </Alert>
      )}
      {(error || syncError) && (
        <Alert
          sx={focusLayout && !current.deleted ? { mt: "56px" } : undefined}
          // Waiting for the server is not a failure: the text is saved here.
          severity={
            phase === "conflict" ? "warning" : !error && phase === "local" ? "info" : "error"
          }
          action={
            phase === "conflict" ? (
              <Button color="inherit" onClick={onRecoverCopy}>
                Keep mine as copy
              </Button>
            ) : (
              <Button color="inherit" onClick={onRetry}>
                Retry
              </Button>
            )
          }
        >
          {error ??
            (phase === "local"
              ? "Saved on this device. It will sync when the server is reachable."
              : syncError)}
        </Alert>
      )}
    </>
  );
}

export function DraftEditorHeader({
  focusLayout,
  desktop,
  mobileChrome,
  titleField,
  titleMode,
  historyLoading,
  deleted,
  error,
  syncError,
  phase,
  onOpenHistory,
  onExport,
  onMenu,
  onRestore,
  onRecoverCopy,
  onRetry,
}: {
  focusLayout: boolean;
  desktop: boolean;
  mobileChrome?: { onOpenSessions: () => void; onMenu: () => void } | undefined;
  titleField: ReactNode;
  titleMode: string | null;
  historyLoading: boolean;
  deleted: boolean;
  error: string | null;
  syncError: string | null;
  phase: string;
  onOpenHistory: () => void;
  onExport: () => void;
  onMenu: () => void;
  onRestore: () => void;
  onRecoverCopy: () => void;
  onRetry: () => void;
}): React.JSX.Element {
  return (
    <>
      {focusLayout && mobileChrome ? (
        <DraftFocusTopBar
          historyLoading={historyLoading}
          onOpenSessions={mobileChrome.onOpenSessions}
          onOpenHistory={onOpenHistory}
          onExport={onExport}
          onMenu={onMenu}
        />
      ) : (
        desktop ? (
          <Box>
            <Stack direction="row" alignItems="center" justifyContent="space-between" sx={{ px: 1, borderBottom: 1, borderColor: "divider" }}>
              <Typography variant="caption" color="text.secondary">Drafts / Document</Typography>
              <Box data-desktop-draft-header-actions />
            </Stack>
            <DraftStandardTitleBar desktop titleField={titleField} titleMode={titleMode}
              historyLoading={historyLoading} onOpenHistory={onOpenHistory} onExport={onExport} />
            <Box sx={{ px: 2, py: 0.5 }}>
              <Typography variant="caption" color="text.secondary">Properties · Status: {phase}</Typography>
            </Box>
          </Box>
        ) : <DraftStandardTitleBar
          desktop={desktop}
          titleField={titleField}
          titleMode={titleMode}
          historyLoading={historyLoading}
          onOpenHistory={onOpenHistory}
          onExport={onExport}
        />
      )}
      <DraftEditorStatusBanners
        focusLayout={focusLayout}
        deleted={deleted}
        error={error}
        syncError={syncError}
        phase={phase}
        onRestore={onRestore}
        onRecoverCopy={onRecoverCopy}
        onRetry={onRetry}
      />
    </>
  );
}

export function DraftTitleField({
  title,
  focusLayout,
  desktop,
  deleted,
  titleInput,
  composing,
  compositionEndedAt,
  editor,
  onChange,
  onBlur,
}: {
  title: string;
  focusLayout: boolean;
  desktop: boolean;
  deleted: boolean;
  titleInput: MutableRefObject<HTMLInputElement | null>;
  composing: MutableRefObject<boolean>;
  compositionEndedAt: MutableRefObject<number>;
  editor: MutableRefObject<Pick<ComposerEditorHandle, "focus" | "focusSelection"> | null>;
  onChange: (value: string) => void;
  onBlur: () => void;
}): React.JSX.Element {
  return (
    <TextField
      variant="standard"
      value={title}
      placeholder="Untitled"
      fullWidth
      sx={{
        flex: 1,
        minWidth: 0,
        ...(focusLayout && {
          "& .MuiInputBase-input": {
            fontSize: "inherit",
            fontWeight: "inherit",
            lineHeight: "inherit",
          },
        }),
      }}
      inputRef={titleInput}
      disabled={deleted}
      inputProps={{
        "aria-label": "Draft title",
        maxLength: 160,
        enterKeyHint: desktop ? undefined : "next",
      }}
      onKeyDown={(e) => {
        if (isImeKeyEvent(e.nativeEvent) || imeOwnsEditable(composing.current, compositionEndedAt.current, Date.now())) return;
        if (e.metaKey || e.ctrlKey || e.altKey) return;
        if (!desktop) {
          if (e.key === "Enter" && !e.shiftKey) {
            e.preventDefault();
            editor.current?.focusSelection({ anchor: 0, head: 0 });
          }
          return;
        }
        const toStart =
          e.key === "Enter" ||
          e.key === "ArrowDown" ||
          (e.key === "Tab" && !e.shiftKey) ||
          (e.code === "KeyJ" && !e.shiftKey && isInputVimNormal(e.target));
        if (toStart) {
          e.preventDefault();
          editor.current?.focusSelection({ anchor: 0, head: 0 });
        } else if (e.key === "Escape") {
          // Leave the field for the body; never close a surrounding layer.
          e.preventDefault();
          e.stopPropagation();
          editor.current?.focus();
        }
      }}
      onChange={(e) => onChange(e.target.value)}
      onBlur={onBlur}
      slotProps={{
        input: {
          disableUnderline: true,
          sx: focusLayout
            ? {
                // The root rem already includes the reading preference. A second
                // multiplication made titles smaller than body text at 50%.
                fontSize: "1.75rem",
                fontWeight: 700,
                lineHeight: 1.25,
                letterSpacing: "-0.01em",
              }
            : { fontSize: "1.4rem", fontWeight: 600 },
        },
      }}
    />
  );
}
