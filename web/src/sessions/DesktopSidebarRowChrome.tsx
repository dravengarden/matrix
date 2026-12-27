import { heldRow } from "../service/serviceFunctions";
import { RenameLabel, sidebarRenameSlot, renameSlotSx } from "../rename/renameSlots";
import {
  DeleteOutlineOutlined,
  DriveFileMoveOutlined,
  EditNoteOutlined,
  ForkRightOutlined,
  MoreVert,
  TuneOutlined,
} from "@mui/icons-material";
import { Box, Typography } from "@mui/material";
import { createContext, type ReactNode, useContext, useMemo } from "react";
import { HintTooltip, type HintTooltipProps } from "../HintTooltip";
import { isManagedChild } from "../managedCalls";
import type { SessionMeta } from "../protocol";
import { ProviderIcon } from "../ProviderIcon";
import { ChromeGroup } from "../ui";
import type { ContextDockAction } from "../ui/primitives/ContextDock";
import { UI_ICON, UI_TYPE, UI_WEIGHT, uiSize } from "../ui/tokens/designTokens";
import { tokenVar } from "../ui/themes/variables";
import type { SessionRowCommand } from "./useSessionListCommands";
import { SidebarPeek } from "./SidebarPeekHost";

/** Status and grip occupy exactly the same slot, even when Order mode
 * replaces the status glyph. The provider logo never moves. */
export function DesktopRowLeading({ glyph, grip }: { glyph: ReactNode; grip: ReactNode }) {
  return (
    <Box
      component="span"
      data-desktop-row-leading
      sx={{
        position: "relative",
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
        width: uiSize(15),
        height: uiSize(18),
        flexShrink: 0,
      }}
    >
      <Box component="span" data-desktop-row-status sx={{ display: "inline-flex" }}>
        {glyph}
      </Box>
      {grip}
    </Box>
  );
}

/** Reserve the logo's slot even before the installed Provider catalog loads. */
export function DesktopRowProviderIcon({
  session: s,
  size = 15,
}: {
  session: SessionMeta;
  size?: number;
}) {
  const scaled = uiSize(size);
  return (
    <Box
      component="span"
      data-desktop-provider-icon={s.provider}
      sx={{
        display: "inline-flex",
        width: scaled,
        height: scaled,
        flexShrink: 0,
        alignItems: "center",
        justifyContent: "center",
      }}
    >
      <ProviderIcon
        provider={s.provider}
        providerVersion={s.provider_version}
        providerDigest={s.provider_generation_digest}
        sx={{ fontSize: scaled, width: scaled, height: scaled, flexShrink: 0 }}
      />
    </Box>
  );
}

// The Draft row still uses the joined legacy group; session/folder actions
// have no inline reservation at all.
const ROW_CHIP_WIDTH = 28;
const ROW_MENU_EXTRA = 14;
export const sidebarActionGroupWidth = (count: number) =>
  `calc(${uiSize(ROW_CHIP_WIDTH * count)} + 2px)`;

export function SidebarChromeGroup({ label, children }: { label: string; children: ReactNode }) {
  return (
    <ChromeGroup
      label={label}
      sx={{
        "& > [data-ui-chrome-action]": {
          width: uiSize(ROW_CHIP_WIDTH),
          height: uiSize(20),
          px: uiSize(1),
          gap: uiSize(1),
          "& > span:first-of-type": { fontSize: UI_ICON.sm },
          "& kbd": { minWidth: uiSize(12), px: uiSize(1) },
        },
        "& > [data-ui-chrome-action]:has([data-ui-dropdown-caret])": {
          width: uiSize(ROW_CHIP_WIDTH + ROW_MENU_EXTRA),
          "& [data-ui-dropdown-caret]": {
            ml: 0,
            "& svg": { fontSize: UI_ICON.sm, width: UI_ICON.sm, height: UI_ICON.sm },
          },
        },
      }}
    >
      {children}
    </ChromeGroup>
  );
}

/** A popup outlives the ephemeral dock. Anchor to the persistent row,
 * retaining the attached-child row's own stable trailing menu trigger. */
export function desktopSessionMenuAnchor(el: HTMLElement): HTMLElement {
  const row = el.closest<HTMLElement>("[data-desktop-item]") ?? el;
  const trigger = row.querySelector<HTMLElement>("[data-desktop-session-more]");
  return trigger?.getClientRects().length ? trigger : row;
}

export function DesktopSidebarRowText({
  title,
  renameKey,
  titleHint,
  titleDetail,
  titleWidget,
  active,
  subtitle,
  subtitleDetail,
  subtitleColor = tokenVar("text.muted"),
  actions,
}: {
  title: string;
  renameKey?: string;
  titleHint?: string | undefined;
  titleDetail?: string | undefined;
  titleWidget?: HintTooltipProps["widget"];
  active: boolean;
  subtitle?: string | undefined;
  subtitleDetail?: string | undefined;
  subtitleColor?: string | undefined;
  actions?: ReactNode;
}) {
  return (
    <Box
      sx={{
        flex: 1,
        minWidth: 0,
        containerType: "inline-size",
        containerName: "sidebar-row-text",
        fontSize: UI_TYPE.base,
      }}
    >
      <Box
        sx={{
          display: "flex",
          alignItems: "center",
          gap: uiSize(4),
          minWidth: 0,
          height: uiSize(22),
        }}
      >
        <HintTooltip
          title={titleHint ?? title}
          detail={titleDetail}
          widget={titleWidget}
          placement="right"
          enterDelay={500}
        >
          <Typography
            data-desktop-row-title
            {...(renameKey ? sidebarRenameSlot(renameKey) : {})}
            noWrap
            sx={{
              ...renameSlotSx,
              flex: "0 1 auto",
              minWidth: subtitle ? "40%" : 0,
              ...(subtitle
                ? { "@container sidebar-row-text (max-width: calc(5em + 8px))": { minWidth: 0 } }
                : {}),
              fontSize: UI_TYPE.md,
              lineHeight: 1.25,
              fontWeight: active ? UI_WEIGHT.strong : UI_WEIGHT.medium,
              color: tokenVar("text.primary"),
            }}
          >
            <RenameLabel>{title}</RenameLabel>
          </Typography>
        </HintTooltip>
        {subtitle ? (
          <Box
            data-rename-yield=""
            sx={{
              flex: "1 1 0",
              minWidth: `min(${sidebarActionGroupWidth(1)}, 100%)`,
              position: "relative",
              display: "flex",
              alignItems: "center",
              justifyContent: "flex-end",
              height: uiSize(22),
            }}
          >
            <HintTooltip
              title={subtitle}
              detail={subtitleDetail}
              placement="right"
              enterDelay={500}
            >
              <Typography
                data-desktop-session-subtitle
                noWrap
                sx={{
                  flex: "1 1 0",
                  minWidth: 0,
                  textAlign: "right",
                  fontSize: UI_TYPE.xs,
                  color: subtitleColor,
                  lineHeight: 1.25,
                  visibility: actions ? "hidden" : "visible",
                }}
              >
                {subtitle}
              </Typography>
            </HintTooltip>
            {actions && (
              <Box
                data-desktop-row-actions
                data-desktop-claims="Enter"
                sx={{
                  position: "absolute",
                  inset: 0,
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "flex-end",
                }}
              >
                {actions}
              </Box>
            )}
          </Box>
        ) : (
          actions && (
            <Box
              data-desktop-row-actions
              data-rename-yield=""
              data-desktop-claims="Enter"
              sx={{
                ml: "auto",
                flex: "0 0 auto",
                display: "flex",
                alignItems: "center",
                justifyContent: "flex-end",
              }}
            >
              {actions}
            </Box>
          )
        )}
      </Box>
    </Box>
  );
}

export function desktopSessionDockActions(
  runCommand: (command: SessionRowCommand, el: HTMLElement) => void,
  options?: { canFork?: boolean; session?: string },
): readonly ContextDockAction[] {
  const run = (command: SessionRowCommand) => (row: HTMLElement) => {
    // Modal/menu restoration belongs to the durable row, not a transient
    // button that is gone by the time the popup acquires focus.
    row.focus({ preventScroll: true });
    runCommand(command, row);
  };
  // Read when shown: what the service offers is known only once connected.
  const held = (command: SessionRowCommand) => ({
    get held() {
      return options?.session === undefined ? undefined : heldRow(command, options.session);
    },
  });
  return [
    {
      key: "R",
      label: "Rename",
      icon: <EditNoteOutlined />,
      ...held("rename"),
      onInvoke: run("rename"),
    },
    {
      key: "M",
      label: "Move to folder",
      caption: "Move",
      icon: <DriveFileMoveOutlined />,
      ...held("move"),
      onInvoke: run("move"),
    },
    {
      key: ",",
      label: "Session settings",
      caption: "Settings",
      icon: <TuneOutlined />,
      ...held("preferences"),
      onInvoke: run("preferences"),
    },
    ...(options?.canFork !== false
      ? [
          {
            key: "F",
            label: "Replace or fork",
            caption: "Fork",
            icon: <ForkRightOutlined />,
            ...held("replaceOrFork"),
            onInvoke: run("replaceOrFork"),
          },
        ]
      : []),
    {
      key: "X",
      label: "Move to Trash",
      caption: "Trash",
      icon: <DeleteOutlineOutlined />,
      ...held("trash"),
      onInvoke: run("trash"),
    },
    {
      key: "S",
      label: "More actions",
      icon: <MoreVert />,
      dropdown: true,
      onInvoke: run("settings"),
    },
  ];
}

/** Only the small dock hosts subscribe to transient list modes. Row identity,
 * status glyphs and facts remain memoized. */
export const SidebarActionsSuppressed = createContext(false);

export function DesktopSessionRowActions({
  session,
  handedOff = false,
  current = false,
  runCommand,
  tooltipContent,
}: {
  session: SessionMeta;
  handedOff?: boolean | undefined;
  current?: boolean | undefined;
  runCommand: (command: SessionRowCommand, el: HTMLElement) => void;
  tooltipContent: () => ReactNode;
}) {
  const suppressed = useContext(SidebarActionsSuppressed);
  const canFork = !session.system && !isManagedChild(session) && !handedOff;
  const actions = useMemo(
    () => desktopSessionDockActions(runCommand, { canFork, session: session.id }),
    [runCommand, canFork, session.id],
  );
  return (
    <SidebarPeek
      enabled={!suppressed}
      label={`${session.title} details and actions`}
      current={current}
      actions={actions}
      details={tooltipContent}
    />
  );
}
