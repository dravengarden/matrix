import {
  GroupsOutlined,
  LockOutlined,
  PersonOutline,
  PublicOutlined,
  ShieldOutlined,
} from "@mui/icons-material";
import { Box, Typography } from "@mui/material";
import type { ReactNode } from "react";
import { ProviderIcon } from "../ProviderIcon";
import type { SidebarBrowser } from "../sessionTree";
import { tokenVar } from "../ui/themes/variables";
import {
  UI_FONT_FAMILY,
  UI_ICON,
  UI_RADIUS,
  UI_TYPE,
  UI_WEIGHT,
  uiSize,
} from "../ui/tokens/designTokens";
import { machineName, type MachineNames, pinnedLabel } from "./destination";

export function BrowserProvider({
  provider,
  compact = false,
}: {
  provider: string;
  compact?: boolean;
}) {
  const iconSx = compact
    ? { fontSize: UI_ICON.sm, width: UI_ICON.sm, height: UI_ICON.sm }
    : undefined;
  return (
    <Box
      component="span"
      sx={{
        display: "inline-flex",
        alignItems: "center",
        flexShrink: 0,
        "& > svg:not(:only-child):last-child": { display: "none" },
      }}
    >
      <ProviderIcon provider={provider} fontSize={compact ? undefined : "small"} sx={iconSx} />
      <PersonOutline fontSize={compact ? undefined : "small"} sx={iconSx} />
    </Box>
  );
}

export function BrowserIcon({
  browser,
  compact = false,
}: {
  browser: SidebarBrowser;
  compact?: boolean;
}) {
  const iconSx = compact
    ? { fontSize: UI_ICON.sm, width: UI_ICON.sm, height: UI_ICON.sm }
    : undefined;
  const dotSize = compact ? uiSize(6) : 9;
  return (
    <Box
      component="span"
      sx={{
        position: "relative",
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
        flexShrink: 0,
        color: browser.running ? tokenVar("text.primary") : tokenVar("text.secondary"),
      }}
    >
      {browser.origin === "general" ? (
        <PublicOutlined fontSize={compact ? undefined : "small"} sx={iconSx} />
      ) : browser.origin === "shared" ? (
        <GroupsOutlined fontSize={compact ? undefined : "small"} sx={iconSx} />
      ) : (
        <BrowserProvider provider={browser.accounts[0]?.provider ?? ""} compact={compact} />
      )}
      {browser.running && (
        <Box
          component="span"
          sx={{
            position: "absolute",
            right: compact ? uiSize(-2) : -2,
            bottom: compact ? uiSize(-1.5) : -1,
            width: dotSize,
            height: dotSize,
            bgcolor: tokenVar("status.success.solid"),
            borderRadius: "50%",
            border: compact ? "1.5px solid" : 1,
            borderColor: tokenVar("surface.subtle"),
          }}
        />
      )}
    </Box>
  );
}

export function browserDetails(row: SidebarBrowser, names: MachineNames) {
  const machines = row.machines.map((m) => machineName(m.machine_id, names));
  const members = row.accounts.map((m) => m.label).join(", ");
  const status = row.deleting
    ? "Deleting…"
    : row.running
      ? "Running"
      : row.state === "stopping"
        ? "Stopping"
        : machines.length
          ? "Idle"
          : "Not started";
  const statusMeta = [status, machines.join(", ")].filter(Boolean).join(" · ");
  const membersSummary = row.origin === "shared" ? members || "No linked accounts" : "";
  const subtitle = [statusMeta, membersSummary].filter(Boolean).join(" · ");
  const tone: "success" | "warning" | "neutral" =
    row.deleting || row.state === "stopping" ? "warning" : row.running ? "success" : "neutral";
  const pin = row.pinned ? pinnedLabel(row.pinned_machine, names) : "";
  const guarded = new Set(
    row.machines.filter((m) => m.guarded).map((m) => machineName(m.machine_id, names)),
  );
  if (row.pinned_guarded && row.pinned_machine) guarded.add(machineName(row.pinned_machine, names));
  const origin = { account: "Account", shared: "Shared", general: "General" }[row.origin];
  const details = [
    `${origin} browser · ${row.label}`,
    [status, ...machines].join(" · "),
    ...row.accounts.map(
      (m) => `${m.label} · ${m.provider}${m.browser_enabled ? "" : " · Browser disabled"}`,
    ),
    pin && `Placement restricted: ${pin}`,
    guarded.size &&
      `Guarded: Claude and Anthropic sites are blocked on ${[...guarded].join(", ")}.`,
  ]
    .filter(Boolean)
    .join("\n");
  return { subtitle, statusMeta, membersSummary, tone, pin, guarded: guarded.size > 0, details };
}

/** Touch row columns: the section chevron's, then the section icon's. */
export function TouchRowLead({ children }: { children: ReactNode }) {
  return (
    <>
      <Box aria-hidden className="matrix-folder-chevron" sx={{ flexShrink: 0 }} />
      <Box
        sx={{
          width: "1.5rem",
          mr: 0.75,
          flexShrink: 0,
          display: "grid",
          placeItems: "center",
        }}
      >
        {children}
      </Box>
    </>
  );
}

/** `iconOnly` fits the touch rows' trailing actions column. */
export function BrowserPolicies({
  pin,
  guarded,
  iconOnly = false,
}: {
  pin: string;
  guarded: boolean;
  iconOnly?: boolean;
}) {
  if (!pin && !guarded) return null;
  const iconSx = iconOnly
    ? { fontSize: "1rem" }
    : { fontSize: UI_ICON.xs, width: UI_ICON.xs, height: UI_ICON.xs, flexShrink: 0 };
  const sx = iconOnly
    ? {
        display: "inline-flex",
        alignItems: "center",
        color: "text.secondary",
      }
    : {
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
        gap: uiSize(2.5),
        height: uiSize(16),
        px: uiSize(4),
        borderRadius: `${UI_RADIUS.tail}px`,
        bgcolor: tokenVar("status.neutral.bg"),
        color: tokenVar("text.muted"),
        fontFamily: UI_FONT_FAMILY.mono,
        fontSize: UI_TYPE.xs,
        fontWeight: UI_WEIGHT.medium,
        lineHeight: 1,
        whiteSpace: "nowrap",
        flexShrink: 0,
        "@container (max-width: 215px)": {
          px: uiSize(3),
          "& span": { display: "none" },
        },
      };
  return (
    <Box
      className={iconOnly ? undefined : "matrix-browser-policies"}
      sx={{
        display: "inline-flex",
        alignItems: "center",
        gap: iconOnly ? 0.5 : uiSize(3),
        flexShrink: 0,
        transition: "opacity 120ms ease",
      }}
    >
      {pin && (
        <Typography component="span" sx={sx} aria-label={pin}>
          <LockOutlined sx={iconSx} />
          {!iconOnly && <span>{pin.length <= 12 ? pin : "Pinned"}</span>}
        </Typography>
      )}
      {guarded && (
        <Typography component="span" sx={sx} aria-label="Guarded">
          <ShieldOutlined sx={iconSx} />
          {!iconOnly && <span>Guarded</span>}
        </Typography>
      )}
    </Box>
  );
}
