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
import { machineName, type MachineNames, pinnedLabel } from "./destination";

export function BrowserProvider({ provider }: { provider: string }) {
  return (
    <Box
      component="span"
      sx={{ display: "inline-flex", "& > svg:not(:only-child):last-child": { display: "none" } }}
    >
      <ProviderIcon provider={provider} fontSize="small" />
      <PersonOutline fontSize="small" />
    </Box>
  );
}

export function BrowserIcon({ browser }: { browser: SidebarBrowser }) {
  return (
    <Box
      component="span"
      sx={{ position: "relative", display: "inline-flex", color: "text.secondary" }}
    >
      {browser.origin === "general" ? (
        <PublicOutlined fontSize="small" />
      ) : browser.origin === "shared" ? (
        <GroupsOutlined fontSize="small" />
      ) : (
        <BrowserProvider provider={browser.accounts[0]?.provider ?? ""} />
      )}
      {browser.running && (
        <Box
          component="span"
          sx={{
            position: "absolute",
            right: -2,
            bottom: -1,
            width: 9,
            height: 9,
            bgcolor: "success.main",
            borderRadius: "50%",
            border: 1,
            borderColor: "background.paper",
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
  const subtitle = [
    status,
    machines.join(", "),
    row.origin === "shared" ? members || "No linked accounts" : "",
  ]
    .filter(Boolean)
    .join(" · ");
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
  return { subtitle, pin, guarded: guarded.size > 0, details };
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
  const iconSx = { fontSize: iconOnly ? "1rem" : "0.8125rem" };
  const sx = {
    display: "inline-flex",
    alignItems: "center",
    gap: 0.25,
    color: "text.secondary",
    fontSize: "0.6875rem",
    whiteSpace: "nowrap",
    ...(!iconOnly && { px: 0.5, bgcolor: "action.hover", borderRadius: 1 }),
    "@container (max-width: 205px)": { "& span": { display: "none" } },
  };
  return (
    <>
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
    </>
  );
}
