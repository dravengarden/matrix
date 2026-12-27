import type { ServiceFunction } from "../service/serviceFunctions";
import { type ReactNode, type RefObject } from "react";
import { Box, Button, Divider, ListItemIcon, ListItemText, Menu, MenuItem } from "@mui/material";
import {
  AlternateEmail,
  AttachFile,
  CodeOutlined,
  MoreHoriz,
  NotesOutlined,
  RawOn,
} from "@mui/icons-material";
import { COMPOSER_COMMANDS, COMPOSER_COMMANDS_BY_ID } from "../composerCommands";
import { EditorPluginToolbar } from "../editorPlugins/EditorPluginToolbar";
import { HintTooltip } from "../HintTooltip";
import { DesktopShortcut, LeaderKeycap } from "./commands/DesktopKeycap";
import { shortcutAvailability } from "./commands/shortcutAvailability";
import {
  DESKTOP_COMPOSER_FORMAT_CHORDS,
  DESKTOP_WORKSPACE_KEYS,
  desktopWorkspaceSequence,
} from "./commands/workspaceShortcuts";
import { desktopToolbarActionSx } from "./desktopToolbarAction";
import { guardToolbarClick, PromptChip } from "./prompt/PromptChip";
import { UI_ICON, uiSize, useUiTokens } from "../ui";
import { isMac } from "../platform";

export const DESKTOP_QUICK_FORMATS = ["bold", "italic", "code", "link", "bulletList"] as const;
const SESSION_QUICK_FORMATS = [...DESKTOP_QUICK_FORMATS, "codeBlock", "quote", "heading"];

export const DESKTOP_FORMAT_COMMANDS = COMPOSER_COMMANDS.filter(
  (command) => !["slash", "mention", "attach", "sourceMode"].includes(command.id),
);

export interface DesktopToolbarButtonSpec {
  id: string;
  icon: ReactNode;
  label: string;
  title?: string;
  key?: string;
  shortcut?: string;
  disabled?: boolean;
  reason?: string;
  onClick: () => void;
  formatTier?: "primary" | "secondary" | "extra";
  pressed?: boolean;
  anywhere?: boolean;
  tone?: "error";
  held?: boolean;
  /** Rich text tools retain their original icon-only appearance (L63). */
  hideKeycap?: boolean;
}

export function DesktopToolbarActionButton({
  spec,
  scoped,
  sourceScope,
  prefixAvailable,
  overlayOwnsKeys,
}: {
  spec: DesktopToolbarButtonSpec;
  scoped: boolean;
  sourceScope: boolean;
  prefixAvailable: boolean;
  overlayOwnsKeys: boolean;
}): React.JSX.Element {
  const {
    id,
    icon,
    label,
    title = label,
    key,
    shortcut,
    disabled = false,
    reason,
    onClick,
    formatTier,
    pressed,
    anywhere = false,
    tone,
    held = false,
    hideKeycap = false,
  } = spec;
  return (
    <HintTooltip
      title={title}
      shortcut={key ? desktopWorkspaceSequence(key) : shortcut}
      detail={disabled ? reason : undefined}
    >
      <Box
        component="span"
        data-format-tier={formatTier}
        aria-hidden={held || undefined}
        sx={{
          display: "inline-flex",
          flexShrink: 0,
          ...(held && { visibility: "hidden" }),
        }}
      >
        <Button
          data-composer-action={id}
          aria-label={title}
          aria-keyshortcuts={
            hideKeycap && shortcut
              ? shortcut.replace(/\bMod\b/g, isMac ? "Meta" : "Control")
              : undefined
          }
          aria-pressed={pressed}
          disabled={disabled || held}
          tabIndex={held ? -1 : undefined}
          onPointerDown={(event) => {
            if (event.button === 0) event.preventDefault();
          }}
          onClick={onClick}
          color={
            id === "force"
              ? "warning"
              : tone === "error"
                ? "error"
                : pressed
                  ? "primary"
                  : "inherit"
          }
          size="small"
          sx={{
            ...desktopToolbarActionSx,
            ...(hideKeycap && {
              px: uiSize(4),
              py: 0,
              height: uiSize(24),
              color: "text.secondary",
            }),
            bgcolor: pressed ? "action.selected" : "transparent",
          }}
        >
          {icon}
          {!hideKeycap && (
            <Box component="span" data-composer-action-label>
              {label}
            </Box>
          )}
          {!hideKeycap &&
            (key ? (
              <LeaderKeycap
                leaderKey={key}
                scopeAvailable={
                  (id === "source" ? sourceScope : anywhere ? prefixAvailable : scoped) && !disabled
                }
              />
            ) : (
              shortcut && (
                <DesktopShortcut
                  shortcut={shortcut}
                  compact
                  quiet
                  availability={shortcutAvailability(
                    (anywhere ? !overlayOwnsKeys : scoped) && !disabled,
                  )}
                />
              )
            ))}
        </Button>
      </Box>
    </HintTooltip>
  );
}

function DesktopEditorInsertCluster({
  kind,
  canInsert,
  canAttach,
  writable,
  onSlash,
  onReference,
  onAttach,
  gate = (_fn, control) => control,
  renderAction,
}: {
  kind: DesktopEditorFormatRowProps["kind"];
  canInsert: boolean;
  canAttach: boolean;
  writable: boolean;
  onSlash?: (() => void) | undefined;
  onReference?: (() => void) | undefined;
  onAttach: () => void;
  gate?: DesktopEditorFormatRowProps["gate"];
  renderAction: (spec: DesktopToolbarButtonSpec) => ReactNode;
}): React.JSX.Element {
  return (
    <Box data-composer-insert sx={{ display: "flex", gap: uiSize(1), flexShrink: 0 }}>
      {onSlash &&
        gate("composer.slash", renderAction({
          id: "slash",
          icon: (
            <Box
              component="svg"
              viewBox="0 0 24 24"
              aria-hidden
              sx={{
                display: "block",
                flexShrink: 0,
                fontSize: UI_ICON.sm,
                width: UI_ICON.sm,
                height: UI_ICON.sm,
              }}
            >
              <path
                d="M14.75 5.5 9.25 18.5"
                fill="none"
                stroke="currentColor"
                strokeWidth="2.1"
                strokeLinecap="round"
              />
            </Box>
          ),
          label: "Commands",
          title: "Slash command / skill",
          key: DESKTOP_WORKSPACE_KEYS.composerSlash,
          disabled: !canInsert,
          reason: "Resume this session to use completions",
          hideKeycap: kind === "session",
          onClick: onSlash,
        }))}
      {onReference &&
        gate("composer.mention", renderAction({
          id: "reference",
          icon: <AlternateEmail />,
          label: "Files",
          title: "Reference a file",
          key: DESKTOP_WORKSPACE_KEYS.composerReference,
          disabled: !canInsert,
          reason: "Resume this session to use completions",
          hideKeycap: kind === "session",
          onClick: onReference,
        }))}
      {gate("composer.attach", renderAction({
        id: "attach",
        icon: <AttachFile sx={{ transform: "scale(0.86)" }} />,
        label: "Attach",
        title: "Attach image or file",
        key: DESKTOP_WORKSPACE_KEYS.composerAttach,
        disabled: !canAttach || !writable,
        reason: !writable ? "This draft cannot be edited" : "Resume this session to attach files",
        hideKeycap: kind === "session",
        onClick: onAttach,
      }))}
    </Box>
  );
}

function DesktopEditorMoreMenu({
  kind,
  menuId,
  anchorEl,
  writable,
  onClose,
  onFormat,
  extraMenuItems,
}: {
  kind: "session" | "document";
  menuId: string;
  anchorEl: HTMLElement | null;
  writable: boolean;
  onClose: () => void;
  onFormat: (id: string) => void;
  extraMenuItems?: ReactNode;
}): React.JSX.Element | null {
  if (anchorEl === null) return null;
  return (
    <Menu
      id={menuId}
      anchorEl={anchorEl}
      open
      slotProps={{
        list: { onClickCapture: guardToolbarClick },
        ...(kind === "document" && { transition: { timeout: 0 } }),
      }}
      onClose={onClose}
      anchorOrigin={{ vertical: "top", horizontal: "left" }}
      transformOrigin={{ vertical: "bottom", horizontal: "left" }}
    >
      {extraMenuItems}
      {DESKTOP_FORMAT_COMMANDS.map((command) => (
        <MenuItem
          key={command.id}
          disabled={!writable}
          onClick={() => {
            onClose();
            onFormat(command.id);
          }}
        >
          <ListItemIcon>{command.icon}</ListItemIcon>
          <ListItemText>{command.label}</ListItemText>
          {DESKTOP_COMPOSER_FORMAT_CHORDS[command.id] && (
            <Box sx={{ ml: 2 }} data-shortcut-reference>
              <DesktopShortcut
                shortcut={DESKTOP_COMPOSER_FORMAT_CHORDS[command.id]!}
                quiet
                compact
                availability="inactive"
              />
            </Box>
          )}
        </MenuItem>
      ))}
    </Menu>
  );
}

export interface DesktopEditorFormatRowProps {
  kind: "session" | "document";
  ariaLabel: string;
  menuId: string;
  formatIds?: readonly string[] | undefined;
  canInsert: boolean;
  canAttach: boolean;
  writable?: boolean;
  sourceMode: boolean;
  scoped: boolean;
  sourceScope: boolean;
  prefixAvailable: boolean;
  overlayOwnsKeys: boolean;
  moreRef: RefObject<HTMLButtonElement | null>;
  moreAnchor: HTMLElement | null;
  onMoreOpen: (el: HTMLElement) => void;
  onMoreClose: () => void;
  onSlash?: (() => void) | undefined;
  onReference?: (() => void) | undefined;
  onAttach: () => void;
  gate?: ((fn: ServiceFunction, control: ReactNode) => ReactNode) | undefined;
  filePicker?: (() => void) | undefined;
  onFormat: (id: string) => void;
  onToggleSourceMode: () => void;
  extraMenuItems?: ReactNode;
  trailing?: ReactNode;
}

function editorActionRenderer({
  kind,
  scoped,
  sourceScope,
  prefixAvailable,
  overlayOwnsKeys,
  moreRef,
  moreAnchor,
  menuId,
}: DesktopEditorFormatRowProps) {
  return (spec: DesktopToolbarButtonSpec): ReactNode =>
    kind === "session" && !spec.formatTier && !spec.hideKeycap ? (
      <PromptChip
        ref={spec.id === "source" ? moreRef : undefined}
        aria-controls={spec.id === "source" && moreAnchor ? menuId : undefined}
        spec={{
          id: spec.id,
          label: spec.title ?? spec.label,
          icon: spec.icon,
          shortcut: spec.shortcut,
          path: spec.key,
          text: spec.id === "source" ? spec.label : undefined,
          dropdown: spec.id === "source" ? (moreAnchor ? "open" : true) : undefined,
          disabled: spec.disabled,
          active: spec.pressed,
          onClick: spec.onClick,
        }}
        inScope={spec.id === "source" ? sourceScope : scoped}
      />
    ) : (
      <DesktopToolbarActionButton
        key={spec.id}
        spec={spec}
        scoped={scoped}
        sourceScope={sourceScope}
        prefixAvailable={prefixAvailable}
        overlayOwnsKeys={overlayOwnsKeys}
      />
    );
}
function FormattingCommands({
  props,
  renderAction,
}: {
  props: DesktopEditorFormatRowProps;
  renderAction: (spec: DesktopToolbarButtonSpec) => ReactNode;
}) {
  const {
    kind,
    writable = true,
    formatIds = kind === "session" ? SESSION_QUICK_FORMATS : DESKTOP_QUICK_FORMATS,
    onFormat,
  } = props;
  return (
    <>
      {formatIds.map((id) => {
        const command = COMPOSER_COMMANDS_BY_ID[id];
        if (!command) return null;
        const chord = DESKTOP_COMPOSER_FORMAT_CHORDS[id];
        const tier = ["bold", "italic", "code"].includes(id)
          ? "primary"
          : ["undo", "redo", "link", "bulletList"].includes(id)
            ? "secondary"
            : "extra";
        return renderAction({
          id,
          icon: command.icon,
          label: command.label,
          ...(chord ? { shortcut: chord } : {}),
          disabled: !writable,
          reason: "This draft cannot be edited",
          formatTier: tier,
          hideKeycap: kind === "session",
          onClick: () => onFormat(id),
        });
      })}
    </>
  );
}
function extraFormatItems({
  kind,
  canInsert,
  sourceMode,
  onSlash,
  onMoreClose,
  onToggleSourceMode,
  extraMenuItems,
}: DesktopEditorFormatRowProps) {
  return kind === "session" ? (
    <>
      {onSlash && (
        <MenuItem
          disabled={!canInsert}
          onClick={() => {
            onMoreClose();
            onSlash();
          }}
        >
          <ListItemText>Slash commands / skills</ListItemText>
          <LeaderKeycap leaderKey="/" scopeAvailable={false} />
        </MenuItem>
      )}
      <MenuItem
        onClick={() => {
          onMoreClose();
          onToggleSourceMode();
        }}
      >
        <ListItemIcon>
          <RawOn />
        </ListItemIcon>
        <ListItemText>{sourceMode ? "Live preview" : "Source mode"}</ListItemText>
        <LeaderKeycap leaderKey="UE" scopeAvailable={false} />
      </MenuItem>
      {extraMenuItems}
    </>
  ) : (
    extraMenuItems
  );
}

function EditorFormatMenuTrigger({
  menuId,
  moreRef,
  moreAnchor,
  onMoreOpen,
  scoped,
}: DesktopEditorFormatRowProps) {
  return (
    <HintTooltip
      title="More formatting"
      shortcut={desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.composerMore)}
    >
      <Button
        ref={moreRef}
        aria-label="More formatting"
        aria-keyshortcuts={desktopWorkspaceSequence("M")}
        aria-haspopup="menu"
        aria-controls={moreAnchor ? menuId : undefined}
        aria-expanded={moreAnchor ? "true" : undefined}
        data-composer-action="more"
        size="small"
        color="inherit"
        onPointerDown={(event) => {
          if (event.button === 0) event.preventDefault();
        }}
        onClick={(event) => onMoreOpen(event.currentTarget)}
        sx={desktopToolbarActionSx}
      >
        <MoreHoriz />
        <LeaderKeycap
          leaderKey={DESKTOP_WORKSPACE_KEYS.composerMore}
          scopeAvailable={scoped}
          {...(moreAnchor ? { availability: "active" as const } : {})}
        />
      </Button>
    </HintTooltip>
  );
}

const sessionFormatSx = {
  overflowX: "auto",
  overflowY: "hidden",
  scrollbarWidth: "none",
  flexShrink: 0,
  minWidth: 0,
  "& [data-format-tier]": { display: "none" },
  // These budgets follow the pane's own width and font scale, not viewport
  // width. The More formatting menu exposes every shed command and its chord.
  "@container prompt-format (min-width: 21rem)": {
    "& [data-format-tier='primary']": { display: "inline-flex" },
  },
  "@container prompt-format (min-width: 25rem)": {
    "& [data-format-tier='secondary']": { display: "inline-flex" },
  },
  "@container prompt-format (min-width: 32rem)": {
    "& [data-format-tier='extra']": { display: "inline-flex" },
  },
  // The framed mode/menu trigger is also the home of formatting commands
  // at narrow widths; never hide it when the quick tools fold.
  "@container prompt-format (max-width: 12rem)": {
    "& [data-composer-action='slash']": { display: "none" },
  },
};

/** Shared Desktop editing row used by New Prompt, Session Drafts, Queue item
 *  editing, and independent Draft documents so every writing surface exposes
 *  the same formatting controls, plugins, attachments, and Source toggle. */
export function DesktopEditorFormatRow(props: DesktopEditorFormatRowProps): React.JSX.Element {
  const {
    kind,
    ariaLabel,
    menuId,
    canInsert,
    canAttach,
    writable = true,
    sourceMode,
    moreAnchor,
    onMoreClose,
    onSlash,
    onReference,
    onAttach,
    filePicker,
    onFormat,
    onToggleSourceMode,
    trailing,
  } = props;
  const renderAction = editorActionRenderer(props);
  const tokens = useUiTokens();
  const session = kind === "session";
  const formats = <FormattingCommands props={props} renderAction={renderAction} />;
  const insert = (
    <DesktopEditorInsertCluster
      kind={kind}
      canInsert={canInsert}
      canAttach={canAttach}
      writable={writable}
      onSlash={onSlash}
      onReference={filePicker ? undefined : onReference}
      onAttach={filePicker ?? onAttach}
      gate={props.gate}
      renderAction={renderAction}
    />
  );
  const source = renderAction({
    id: "source",
    icon: session ? sourceMode ? <CodeOutlined /> : <NotesOutlined /> : <RawOn />,
    label: session ? (sourceMode ? "Raw" : "Rich") : "Source",
    title: session
      ? "Editor mode and formatting"
      : sourceMode
        ? "Switch to live preview"
        : "Switch to Source mode",
    key: DESKTOP_WORKSPACE_KEYS.toggleSourceMode,
    pressed: sourceMode,
    onClick: session
      ? () => {
          if (props.moreRef.current) props.onMoreOpen(props.moreRef.current);
        }
      : onToggleSourceMode,
  });
  return (
    <>
      <Box
        role="group"
        aria-label={ariaLabel}
        data-spatial-hint="ignore"
        onClickCapture={guardToolbarClick}
        sx={{
          display: "flex",
          alignItems: "center",
          flexWrap: session ? "nowrap" : "wrap",
          ...(session
            ? {
                ...sessionFormatSx,
                minHeight: uiSize(32),
                borderBottom: `1px solid ${tokens.border.subtle}`,
                gap: uiSize(1),
                px: uiSize(6),
              }
            : { gap: 0.25, px: 1, pt: 0.5, pb: 0.25 }),
        }}
      >
        {session ? formats : insert}
        <Divider orientation="vertical" flexItem sx={{ my: uiSize(8), mx: uiSize(3) }} />
        {session ? insert : formats}
        {!session && <EditorFormatMenuTrigger {...props} />}
        {session ? (
          <Box
            sx={{
              display: "flex",
              flex: "0 1 auto",
              minWidth: 0,
              maxWidth: uiSize(180),
              overflowX: "auto",
            }}
          >
            <EditorPluginToolbar kind={kind} disabled={!writable} />
          </Box>
        ) : (
          <EditorPluginToolbar kind={kind} disabled={!writable} />
        )}
        <Box sx={{ flex: 1 }} />
        {trailing}
        {session ? (
          <Box
            // The mode chip also owns More formatting. Keep the existing
            // action anchor without drawing a second caret/button after UE.
            data-composer-action="more"
            sx={{ display: "inline-flex", flexShrink: 0 }}
            onClick={(event) => {
              if (event.target === event.currentTarget && props.moreRef.current)
                props.onMoreOpen(props.moreRef.current);
            }}
          >
            {source}
          </Box>
        ) : (
          source
        )}
      </Box>
      <DesktopEditorMoreMenu
        kind={kind}
        menuId={menuId}
        anchorEl={moreAnchor}
        writable={writable}
        onClose={onMoreClose}
        onFormat={onFormat}
        extraMenuItems={extraFormatItems(props)}
      />
    </>
  );
}
