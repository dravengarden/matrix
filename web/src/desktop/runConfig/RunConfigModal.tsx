import { BoltRounded, ForkRightOutlined } from "@mui/icons-material";
import { Box, Dialog, Typography } from "@mui/material";
import { type ReactNode, type RefObject, useId } from "react";
import { MOD_LABEL, ENTER_LABEL } from "../../platform";
import {
  ChromeAction,
  CloseAction,
  UI_ICON,
  UI_RADIUS,
  UI_TYPE,
  UI_WEIGHT,
  uiSize,
} from "../../ui";
import { ServiceGate } from "../../service/ServiceGate";
import { tokenVar } from "../../ui/themes/variables";
import { desktopImeOwnsKey, shortcutKey } from "../commands/imeShortcut";
import { popupOwnsKeys } from "../commands/hintTargets";
import { isModalEditableTarget, isTopmostDialog, owningDialog } from "../commands/modalGuard";
import {
  desktopDialogSlotProps,
  DesktopDialogFocusLayer,
  InstantModalTransition,
  desktopModalMayDismiss,
} from "../DesktopModal";
import { desktopItemFocusBoxShadow } from "../DesktopEmbeddedControl";
import type { DesktopShortcutGroup } from "../DesktopShortcutBar";
import { modalShortcutHints } from "../DesktopModalKeyHint";
import type { ModalCockpitFocus } from "../../ui/workbench/Overlay";
import { RunConfigFooter, type RunConfigApplyState } from "./RunConfigFooter";

interface RunConfigHeaderProps {
  sessionTitle?: string | undefined;
  providerLabel?: string | undefined;
  accountLabel?: string | undefined;
  asleep?: boolean | undefined;
  cacheSummary?: string | undefined;
  cacheOpen?: boolean | undefined;
  onToggleCache?: (() => void) | undefined;
  replaceOpen?: boolean | undefined;
  onReplace?: (() => void) | undefined;
  replaceDisabled?: boolean | undefined;
  replaceShortcutActive?: boolean | undefined;
  forkOnly?: boolean | undefined;
  /** The session whose service decides about the cache and the fork. */
  serviceSession?: string | undefined;
  onClose: () => void;
}

const smallIcon = { fontSize: UI_ICON.sm, width: UI_ICON.sm, height: UI_ICON.sm };

export function RunConfigHeader({
  titleId,
  subject,
  sessionTitle,
  providerLabel,
  accountLabel,
  asleep,
  cacheSummary,
  cacheOpen,
  onToggleCache,
  onReplace,
  replaceOpen,
  replaceDisabled,
  replaceShortcutActive = true,
  forkOnly,
  serviceSession,
  onClose,
}: RunConfigHeaderProps & { titleId: string; subject: string }) {
  const title = ["Run Configuration", sessionTitle].filter(Boolean).join(" · ");
  const subtitle = [
    providerLabel,
    accountLabel,
    `agent edits stage until Apply (${MOD_LABEL}${ENTER_LABEL})`,
    asleep ? "session stays asleep" : undefined,
  ]
    .filter(Boolean)
    .join(" · ");
  return (
    <Box
      data-run-config-header
      sx={{
        display: "flex",
        alignItems: "center",
        flexWrap: "wrap",
        flexShrink: 0,
        gap: uiSize(8),
        px: uiSize(12),
        py: uiSize(8),
        borderBottom: `1px solid ${tokenVar("border.subtle")}`,
      }}
    >
      <Box sx={{ flex: `1 1 ${uiSize(220)}`, minWidth: 0 }}>
        <Typography
          id={titleId}
          noWrap
          title={title}
          sx={{
            fontSize: UI_TYPE.md,
            fontWeight: UI_WEIGHT.strong,
            color: tokenVar("text.primary"),
          }}
        >
          {title}
        </Typography>
        <Typography
          noWrap
          title={subtitle}
          sx={{ fontSize: UI_TYPE.xs, color: tokenVar("text.secondary") }}
        >
          {subtitle}
        </Typography>
      </Box>
      <Box
        sx={{
          display: "flex",
          gap: uiSize(6),
          alignItems: "center",
          flexWrap: "wrap",
          minWidth: 0,
        }}
      >
        {onToggleCache && (
          <ServiceGate fn={serviceSession ? "session.context" : undefined} session={serviceSession}><ChromeAction label={cacheSummary ? `Prompt cache · ${cacheSummary}` : "Prompt cache"}
            icon={<BoltRounded sx={{ ...smallIcon, color: tokenVar("status.warning.fg") }} />}
            text={cacheSummary ?? "Prompt cache"} active={cacheOpen} dropdown={cacheOpen ? "open" : true}
            popup={{ id: "run-config-cache-details", open: !!cacheOpen }} onClick={onToggleCache} /></ServiceGate>
        )}
        {onReplace && (
          <ServiceGate fn={serviceSession ? "session.fork" : undefined} session={serviceSession}><ChromeAction
            label={forkOnly ? "Fork" : "Replace or Fork"}
            icon={<ForkRightOutlined sx={smallIcon} />}
            text={forkOnly ? "Fork" : "Replace / Fork"}
            shortcut="R"
            active={replaceOpen}
            dropdown={replaceOpen ? "open" : true}
            popup={{ id: "run-config-replace-editor", open: !!replaceOpen }}
            disabled={replaceDisabled}
            inScope={replaceShortcutActive}
            onClick={onReplace}
          /></ServiceGate>
        )}
        <CloseAction subject={subject} onClick={onClose} />
      </Box>
    </Box>
  );
}

/** Keep MUI's focus trap/portal and the existing pane/label grammar. The
 * workbench's header adds only normal-mode actions not claimed by a field,
 * question, tree or popup. In particular a child's local R answer wins. */
function handleHeaderKey(
  event: React.KeyboardEvent<HTMLDivElement>,
  onReplace: (() => void) | undefined,
): void {
  if (
    event.defaultPrevented ||
    event.repeat ||
    event.ctrlKey ||
    event.metaKey ||
    event.altKey ||
    desktopImeOwnsKey(event.nativeEvent) ||
    popupOwnsKeys() ||
    isModalEditableTarget(event.target)
  )
    return;
  const target = event.target instanceof HTMLElement ? event.target : null;
  const panel = event.currentTarget.querySelector("[data-run-config-panel]");
  if (!target || !panel || owningDialog(target) !== owningDialog(panel) || !isTopmostDialog(panel))
    return;
  const key = shortcutKey(event.nativeEvent);
  if (target.closest("[data-run-config-questions]")) return;
  if (key === "/" && target.closest("[data-config-pane='context']")) {
    const search = panel.querySelector<HTMLInputElement>(
      'input[aria-label="Search context sessions"]',
    );
    if (search) {
      event.preventDefault();
      event.stopPropagation();
      search.focus();
      search.select();
    }
  } else if (key?.toLowerCase() === "r" && onReplace) {
    event.preventDefault();
    event.stopPropagation();
    onReplace();
  }
}

/** Pane-local shortcuts stay local; the linked-session picker signals its
 * own Control motions through its existing input-picker claims. */
export function runConfigStatusHints(
  focus: ModalCockpitFocus,
  groups: readonly DesktopShortcutGroup[],
) {
  const slots = modalShortcutHints(groups);
  const global = slots.filter((slot) => slot.label === "Apply");
  if (focus.mode === "INPUT") return [{ keys: "Esc", label: "Normal" }, ...global];
  if (focus.mode === "PICKER")
    return [
      { keys: "⌃J/K", label: "Move" },
      { keys: "⌃H/L", label: "Fold/Open" },
      { keys: "⌃D/U", label: "Half page" },
      { keys: "[/]", label: "Pane" },
      ...(focus.escapeClaim ? [{ keys: "Esc", label: "Leave search" }] : []),
      ...global,
    ];
  return slots.filter(
    (slot) =>
      slot.state !== "inactive" &&
      (focus.pane === "agent" || (slot.label !== "Preset" && slot.label !== "Direct")),
  );
}

/** A full-window v4 shell, retaining exactly one guarded close path. */
export function RunConfigModal({
  open,
  title,
  fill,
  shortcutGroups,
  apply,
  panelRef,
  onFocusTarget,
  children,
  ...header
}: RunConfigHeaderProps & {
  open: boolean;
  title: string;
  fill: boolean;
  shortcutGroups: readonly DesktopShortcutGroup[];
  apply?: RunConfigApplyState | undefined;
  panelRef?: RefObject<HTMLDivElement | null> | undefined;
  onFocusTarget?: ((target: EventTarget) => void) | undefined;
  children: ReactNode;
}) {
  const titleId = useId();
  const slots = desktopDialogSlotProps({
    onClose: header.onClose,
    layerId: titleId,
    root: {
      onKeyDown: (event) =>
        handleHeaderKey(event, header.replaceDisabled ? undefined : header.onReplace),
    },
    paperSx: {
      ...(fill
        ? {
            width: "min(1760px, calc(100vw - 48px))",
            height: "calc(100vh - 48px)",
            maxWidth: "none",
            maxHeight: "none",
            m: "24px",
          }
        : {}),
      border: `1px solid ${tokenVar("border.subtle")}`,
      borderRadius: `${UI_RADIUS.panel}px`,
      bgcolor: tokenVar("surface.panel"),
      backgroundImage: "none",
      boxShadow: tokenVar("shadow.overlay"),
      backdropFilter: "none",
    },
  });
  return (
    <Dialog
      open={open}
      aria-labelledby={titleId}
      fullWidth
      maxWidth={false}
      disableScrollLock
      onClose={(event, reason) => {
        if (desktopModalMayDismiss(event, reason, titleId)) header.onClose();
      }}
      slots={{ transition: InstantModalTransition }}
      slotProps={{
        ...slots,
        backdrop: {
          ...slots.backdrop,
          sx: { bgcolor: tokenVar("surface.scrim"), backdropFilter: "none" },
        },
      }}
    >
      <DesktopDialogFocusLayer
        id={titleId}
        label="Run config"
        hints={(focus) => runConfigStatusHints(focus, shortcutGroups)}
      >
        <Box
          ref={panelRef}
          data-desktop-shortcut-scope="exclusive"
          data-run-config-panel
          data-modal-pane-count="3"
          onFocusCapture={(event) => {
            if (event.target instanceof Node && event.currentTarget.contains(event.target))
              onFocusTarget?.(event.target);
          }}
          sx={{
            display: "flex",
            flexDirection: "column",
            flex: 1,
            minWidth: 0,
            minHeight: 0,
            "& [data-run-config-header] .MuiButtonBase-root:focus-visible, & [data-config-apply-bar] .MuiButtonBase-root:focus-visible":
              {
                boxShadow: desktopItemFocusBoxShadow,
              },
          }}
        >
          <RunConfigHeader {...header} titleId={titleId} subject={title} />
          {children}
          <RunConfigFooter apply={apply} />
        </Box>
      </DesktopDialogFocusLayer>
    </Dialog>
  );
}
