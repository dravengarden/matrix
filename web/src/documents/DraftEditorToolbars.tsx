import { cssTint, shadeVar } from "../ui/themes/variables";
import { AttachFile } from "@mui/icons-material";
import { Box, Button, IconButton, Stack, Tooltip, Typography } from "@mui/material";
import { type Theme } from "@mui/material/styles";
import type { MutableRefObject } from "react";
import type { ComposerEditorHandle } from "../composer/PlatformComposerEditor";
import { COMPOSER_COMMANDS_BY_ID } from "../composerCommands";
import { DraftFormatStrip } from "./DraftFormatStrip";
import { DraftKeyboardToggle } from "./DraftKeyboardToggle";

const DRAFT_MOBILE_BAR_CLEARANCE =
  "calc(var(--matrix-keyboard-inset, 0px) + max(10px, env(safe-area-inset-bottom)))";

export function toolbarGroup(id: string): string {
  if (["undo", "redo"].includes(id)) return "history";
  if (["sourceMode", "extensions"].includes(id)) return "editor";
  if (
    [
      "heading",
      "bulletList",
      "numberedList",
      "checklist",
      "quote",
      "codeBlock",
      "indent",
      "outdent",
    ].includes(id) ||
    id.startsWith("heading")
  )
    return "blocks";
  return "inline";
}

export const desktopDraftActionSx = {
  flexShrink: 0,
  width: "2.25rem",
  height: "2.25rem",
  padding: "0.375rem",
  "& .MuiSvgIcon-root": { fontSize: "1.5rem" },
};

// Obsidian's floating controls: opaque capsules lifted by a soft, wide
// shadow rather than outlined, with full-strength line icons, so the
// writing surface itself carries no bars. Dark mode keeps a hairline
// because a shadow cannot separate paper from a dark canvas.
export const floatingMaterialSx = {
  bgcolor: (_t: Theme) => ("var(--cb-surface-panel)"),
  borderRadius: 999,
  border: (t: Theme) => (t.palette.mode === "dark" ? `1px solid ${t.palette.divider}` : "none"),
  boxShadow: (t: Theme) =>
    `0 1px 2px ${cssTint(
      shadeVar(t.palette.mode),
      t.palette.mode === "dark" ? 0.5 : 0.06,
    )}, 0 4px 18px ${cssTint(shadeVar(t.palette.mode), t.palette.mode === "dark" ? 0.45 : 0.07)}`,
  "& .MuiIconButton-root": { color: "text.primary" },
  "& .MuiSvgIcon-root": { fontSize: "1.375rem" },
} as const;

const keepEditorFocus = {
  onPointerDown: (e: { preventDefault: () => void }) => e.preventDefault(),
  onMouseDown: (e: { preventDefault: () => void }) => e.preventDefault(),
};

export function DraftFocusToolbar({
  toolbar,
  deleted,
  editor,
  filePicker,
}: {
  toolbar: readonly string[];
  deleted: boolean;
  editor: MutableRefObject<ComposerEditorHandle | null>;
  filePicker: MutableRefObject<HTMLInputElement | null>;
}): React.JSX.Element {
  const current = { deleted };
  const formatCommands = toolbar
    .filter((id) => !["mention", "slash", "attach"].includes(id))
    .flatMap((id) => {
      const command = COMPOSER_COMMANDS_BY_ID[id];
      return command ? [{ id, command }] : [];
    });
  return (
    <Stack
      data-draft-mobile-toolbar
      direction="row"
      alignItems="center"
      spacing={1}
      sx={{
        position: "relative",
        zIndex: 1,
        px: 1,
        py: 0.75,
        flexShrink: 0,
        mb: DRAFT_MOBILE_BAR_CLEARANCE,
      }}
    >
      <DraftFormatStrip sx={floatingMaterialSx}>
        {formatCommands.map(({ id, command }) => (
          <IconButton
            key={id}
            data-draft-tool
            aria-label={command.label}
            disabled={current.deleted && id !== "sourceMode"}
            {...keepEditorFocus}
            onClick={() => {
              if (editor.current && (!current.deleted || id === "sourceMode")) {
                command.run({
                  editor: editor.current,
                  attach: () => filePicker.current?.click(),
                });
              }
            }}
            sx={{ flexShrink: 0, width: 44, height: 44 }}
          >
            {command.icon}
          </IconButton>
        ))}
        <IconButton
          aria-label="Attach file"
          disabled={current.deleted}
          {...keepEditorFocus}
          onClick={() => filePicker.current?.click()}
          sx={{ flexShrink: 0, width: 44, height: 44 }}
        >
          <AttachFile />
        </IconButton>
      </DraftFormatStrip>
      <DraftKeyboardToggle
        editor={editor}
        disabled={current.deleted}
        sx={{
          ...floatingMaterialSx,
          color: "text.primary",
          width: 48,
          height: 48,
          flexShrink: 0,
        }}
      />
    </Stack>
  );
}

function DraftFormatGroups({
  desktop,
  toolbar,
  deleted,
  editor,
  filePicker,
}: {
  desktop: boolean;
  toolbar: readonly string[];
  deleted: boolean;
  editor: MutableRefObject<ComposerEditorHandle | null>;
  filePicker: MutableRefObject<HTMLInputElement | null>;
}): React.JSX.Element {
  const visible = toolbar.filter((id) => !["mention", "slash", "attach"].includes(id));
  const groups: string[][] = [];
  for (const id of visible) {
    const previous = groups.at(-1);
    if (!desktop || (previous && toolbarGroup(previous[0]!) === toolbarGroup(id))) {
      if (previous) previous.push(id);
      else groups.push([id]);
    } else groups.push([id]);
  }
  return (
    <Box
      data-draft-format-toolbar
      sx={{
        display: desktop ? "flex" : "contents",
        alignItems: "center",
        flexWrap: desktop ? "wrap" : "nowrap",
        gap: desktop ? "0.125rem" : 0,
        minWidth: 0,
        maxWidth: "100%",
      }}
    >
      {groups.map((ids, index) => (
        <Box key={ids.join(":")} data-draft-tool-group sx={{ display: "contents" }}>
          {ids.map((id, commandIndex) => {
            const command = COMPOSER_COMMANDS_BY_ID[id];
            return command ? (
              <Tooltip key={id} title={command.label}>
                <IconButton
                  data-draft-tool
                  aria-label={command.label}
                  disabled={deleted && id !== "sourceMode"}
                  onPointerDown={(e) => e.preventDefault()}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => {
                    if (editor.current && (!deleted || id === "sourceMode")) {
                      command.run({
                        editor: editor.current,
                        attach: () => filePicker.current?.click(),
                      });
                    }
                  }}
                  sx={{
                    flexShrink: 0,
                    ...(desktop ? desktopDraftActionSx : { width: 44, height: 44 }),
                    ...(desktop && index > 0 && commandIndex === 0
                      ? {
                          ml: "0.5rem",
                          "&::before": {
                            content: '""',
                            position: "absolute",
                            left: "-0.25rem",
                            top: "0.5rem",
                            bottom: "0.5rem",
                            width: "1px",
                            bgcolor: "divider",
                            pointerEvents: "none",
                          },
                        }
                      : {}),
                  }}
                >
                  {command.icon}
                </IconButton>
              </Tooltip>
            ) : null;
          })}
        </Box>
      ))}
      <Tooltip title="Attach file">
        <IconButton
          aria-label="Attach file"
          disabled={deleted}
          sx={desktop ? desktopDraftActionSx : undefined}
          {...keepEditorFocus}
          onClick={() => filePicker.current?.click()}
        >
          <AttachFile />
        </IconButton>
      </Tooltip>
    </Box>
  );
}

export function DraftStandardToolbar({
  desktop,
  toolbar,
  deleted,
  readableWidth,
  dirty,
  phase,
  editor,
  filePicker,
  onToggleReadableWidth,
}: {
  desktop: boolean;
  toolbar: readonly string[];
  deleted: boolean;
  readableWidth: boolean;
  dirty: boolean;
  phase: string;
  editor: MutableRefObject<ComposerEditorHandle | null>;
  filePicker: MutableRefObject<HTMLInputElement | null>;
  onToggleReadableWidth: () => void;
}): React.JSX.Element {
  const current = { deleted };
  const setReadableWidth = () => onToggleReadableWidth();
  return (
    <Stack
      direction="row"
      alignItems="center"
      sx={{
        borderTop: 1,
        borderColor: "divider",
        px: desktop ? "0.75rem" : 0.5,
        py: desktop ? "0.5rem" : 0.5,
        gap: desktop ? "0.5rem" : 0,
        flexWrap: desktop ? "wrap" : "nowrap",
        overflowX: desktop ? "visible" : "auto",
        flexShrink: 0,
        pb: desktop ? "0.5rem" : "max(4px, env(safe-area-inset-bottom))",
      }}
    >
      <DraftFormatGroups
        desktop={desktop}
        toolbar={toolbar}
        deleted={current.deleted}
        editor={editor}
        filePicker={filePicker}
      />

      <Box
        sx={{
          display: desktop ? "flex" : "contents",
          alignItems: "center",
          gap: "0.75rem",
          ml: "auto",
          flexShrink: 0,
          ...(desktop
            ? {
                flexWrap: "wrap",
                justifyContent: "flex-end",
                maxWidth: "100%",
              }
            : {}),
        }}
      >
        {desktop && (
          <Button
            size="small"
            color="inherit"
            sx={{
              textTransform: "none",
              fontSize: "0.8125rem",
              minHeight: "2.25rem",
              px: "0.75rem",
              bgcolor: readableWidth ? "action.selected" : undefined,
            }}
            aria-pressed={readableWidth}
            {...keepEditorFocus}
            onClick={() => setReadableWidth()}
          >
            Readable width
          </Button>
        )}
        <Typography
          variant="caption"
          color="text.secondary"
          sx={{
            ml: desktop ? 0 : "auto",
            px: desktop ? "0.25rem" : 1,
            whiteSpace: "nowrap",
          }}
          role="status"
        >
          {dirty
            ? "Saving…"
            : phase === "saved"
              ? "Synced"
              : phase === "conflict"
                ? "Conflict · local copy kept"
                : phase === "error"
                  ? "Needs attention"
                  : "Saved on this device"}
        </Typography>
      </Box>
    </Stack>
  );
}
