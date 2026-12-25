import { cssTint, tokenVar } from "../ui/themes/variables";
import { ExpandMore, Refresh, Schedule, Tune, Upgrade } from "@mui/icons-material";
import { Box, Button, ButtonBase, Stack, Tooltip, Typography } from "@mui/material";
import { setProductSessionAlertHost } from "../auth/productSessionAlertHost";
import { setProductCapacityAlertHost } from "../capacity/productCapacityAlertHost";
import { DesktopBranchSwitcherTrigger } from "../LineageBranchSwitcher";
import { useEffect, useRef, useState } from "react";
import { DEFAULT_ABOUT_VALUES, useAboutPreferences } from "../aboutPreferences";
import type { ConfigOption, SessionMeta, Status } from "../protocol";
import { providerName } from "../providerPresentation";
import {
  providerUpdateScheduleText,
  providerUpdateWaitsForTurn,
  sessionProviderUpdate,
} from "../providerUpdateOffer";
import { desktopSize } from "../surface/desktopSize";
import { LoadingSurface, SkeletonBlock } from "../ui/primitives/Loading";
import { useUiScale } from "../ui/primitives/useUiScale";
import type { UsageAccountCard } from "../usageAccounts";
import { uiSize, UI_RADIUS, UI_DEFAULT_ROOT_PX } from "../ui/tokens/designTokens";
import { LeaderKeycap } from "./commands/DesktopKeycap";
import {
  DESKTOP_INSET_RADIUS,
  DESKTOP_TOPBAR_CONTROL_GAP,
  DESKTOP_TOPBAR_CONTROL_GAP_PX,
  DESKTOP_TOPBAR_CONTROL_SIZE,
  desktopEmbeddedControlSx,
  desktopSessionActionSx,
} from "./DesktopEmbeddedControl";
import { desktopEmbeddedControlIconSx } from "./DesktopEmbeddedIcon";
import {
  SessionActionLabel,
  topBarWidgetProviders,
  UsageProviderSummary,
  usageSegmentWidth,
} from "./DesktopTopBarUsage";
import { compactOptionName, fullOptionSummary } from "./runConfigOptions";
import {
  ACTION_ICON_WIDTH_PX,
  type TopBarDensity,
  topBarDensity,
  topBarWidth,
} from "./topBarDensity";

export function DesktopTopBarAlerts({
  floating = false,
}: {
  floating?: boolean;
} = {}): React.JSX.Element {
  const floatingSurface = floating
    ? {
        alignSelf: "flex-end",
        width: "fit-content",
        maxWidth: "100%",
        p: uiSize(3),
        bgcolor: tokenVar("surface.elevated"),
        border: `1px solid ${tokenVar("border.strong")}`,
        borderRadius: `${UI_RADIUS.control}px`,
        boxShadow: tokenVar("shadow.overlay"),
      }
    : {};
  const floatingAction = floating
    ? {
        minWidth: 0,
        maxWidth: "100%",
        height: uiSize(24),
        border: 0,
        bgcolor: "transparent",
        borderRadius: `${UI_RADIUS.inset}px`,
        "&:hover": { bgcolor: tokenVar("element.hover") },
      }
    : {};
  return (
    <>
      <Box
        data-product-capacity-alert-control
        sx={{
          display: "none",
          alignItems: "center",
          flexShrink: 0,
          ...floatingSurface,
          "&:has([data-desktop-topbar-action='capacity'])": {
            display: "flex",
          },
          "& [data-product-capacity-alert-button]": {
            ...desktopSessionActionSx({ minWidth: 112 }),
            maxWidth: 172,
            color: "text.primary",
            ...floatingAction,
          },
        }}
      >
        <Box
          ref={setProductCapacityAlertHost}
          data-product-capacity-alert-host
          sx={{ display: "contents" }}
        />
      </Box>

      <Box
        data-product-session-alert-control
        sx={{
          display: "none",
          alignItems: "center",
          gap: 0.5,
          flexShrink: 0,
          ...floatingSurface,
          "&:has([data-desktop-topbar-action='reauth'])": {
            display: "flex",
          },
          "& [data-product-session-alert-button]": {
            ...desktopSessionActionSx({ minWidth: 112 }),
            maxWidth: 172,
            color: "text.primary",
            ...floatingAction,
          },
          "& [data-session-alert-tone='warning'] .MuiButton-startIcon": {
            color: "warning.main",
          },
          "& [data-session-alert-tone='urgent'] .MuiButton-startIcon": {
            color: "error.main",
          },
        }}
      >
        <Box
          ref={setProductSessionAlertHost}
          data-product-session-alert-host
          sx={{ display: "contents" }}
        />
        <LeaderKeycap leaderKey="TA" />
      </Box>
    </>
  );
}

export function DesktopTopBarSessionActions({
  sessionId,
  session,
  providerUpdate,
  updateTooltip,
  updateOpen,
  reloadOpen,
  density,
  onOpenUpdate,
  onOpenReload,
  showReload = true,
}: {
  sessionId: string;
  session: { id: string } | undefined;
  providerUpdate: ReturnType<typeof sessionProviderUpdate>;
  updateTooltip: string;
  updateOpen: boolean;
  reloadOpen: boolean;
  density: TopBarDensity;
  onOpenUpdate: () => void;
  onOpenReload: () => void;
  showReload?: boolean;
}): React.JSX.Element {
  return (
    <Stack
      data-desktop-session-actions
      direction="row"
      spacing={DESKTOP_TOPBAR_CONTROL_GAP}
      alignItems="center"
      sx={{ flexShrink: 0 }}
    >
      {providerUpdate && session && (
        <Tooltip title={updateTooltip}>
          <span>
            <Button
              data-desktop-item="topbar-update"
              data-desktop-topbar-action="update"
              data-provider-update-scheduled={providerUpdate.when_idle || undefined}
              size="small"
              color="primary"
              variant="outlined"
              startIcon={
                providerUpdate.when_idle ? (
                  <Schedule sx={{ ...desktopEmbeddedControlIconSx(), color: tokenVar("accent.fg") }} />
                ) : (
                  <Upgrade sx={{ ...desktopEmbeddedControlIconSx(), color: tokenVar("accent.fg") }} />
                )
              }
              aria-label={
                providerUpdate.when_idle
                  ? `Provider update to ${providerUpdate.version} scheduled`
                  : `Update Provider to ${providerUpdate.version}`
              }
              onClick={onOpenUpdate}
              sx={{
                ...desktopSessionActionSx({
                  open: updateOpen,
                  minWidth: density === "full" ? 104 : ACTION_ICON_WIDTH_PX,
                }),
                color: tokenVar("accent.fg"),
                borderColor: cssTint(tokenVar("accent.solid"), 0.45),
                bgcolor: cssTint(tokenVar("accent.solid"), 0.08),
                "&:hover": {
                  borderColor: tokenVar("accent.fg"),
                  bgcolor: cssTint(tokenVar("accent.solid"), 0.14),
                },
              }}
            >
              <SessionActionLabel
                label={providerUpdate.when_idle ? "Queued" : `Update ${providerUpdate.version}`}
                keyLabel="N"
                accent={updateOpen}
                available
                density={density}
              />
            </Button>
          </span>
        </Tooltip>
      )}

      {session !== undefined && <DesktopBranchSwitcherTrigger sessionId={sessionId} />}
      {showReload && (
        <Tooltip title="Reload session runtime · keep history, queue, drafts, and configuration">
          <span>
            <Button
              data-desktop-item="topbar-reload"
              data-desktop-topbar-action="reload"
              data-desktop-reload
              size="small"
              color="inherit"
              variant="outlined"
              startIcon={
                <Refresh sx={{ ...desktopEmbeddedControlIconSx(), color: "text.secondary" }} />
              }
              disabled={session === undefined}
              aria-label="Reload session runtime"
              onClick={onOpenReload}
              sx={desktopSessionActionSx({
                open: reloadOpen,
                minWidth: density === "full" ? 90 : ACTION_ICON_WIDTH_PX,
              })}
            >
              <SessionActionLabel
                label="Reload"
                keyLabel="L"
                accent={reloadOpen}
                available={session !== undefined}
                density={density}
              />
            </Button>
          </span>
        </Tooltip>
      )}
    </Stack>
  );
}

// App.tsx renders only the Top Bar region keycap after this strip.
const TOPBAR_TRAILING_WIDTH_PX = 36;

/** Run configuration budget in 100%-scale px: its floor in the density math,
 *  and the most it may claim from slack before truncating. */
const CONFIG_MIN_WIDTH_PX = 190;
const CONFIG_MAX_WIDTH_PX = 560;

/** The word rides with the keycap at full density and steps aside when the
 *  toolbar is tight. The action keeps its icon, its visible letter, its
 *  tooltip and its Command Palette entry, so nothing becomes unreachable —
 *  unlike the horizontal scroll this replaces, which pushed Clear off-screen. */

function useTopBarStripLayout(
  showTopBarUsage: boolean,
  hasSnapshot: boolean,
  widgetProviders: ReturnType<typeof topBarWidgetProviders>,
  providerUpdate: ReturnType<typeof sessionProviderUpdate>,
) {
  // How much width the toolbar actually has. Measured on the scroller App.tsx
  // owns, because that element is the viewport this strip must fit inside — the
  // strip's own box is `max-content` and would measure its wishes, not its
  // room. Density is derived during render (not stored in state) so a resize
  // repaints once; the ref only carries the previous tier so the hysteresis in
  // topBarDensity() can keep a boundary-width pane from flickering.
  const scale = useUiScale();
  const stripRef = useRef<HTMLDivElement>(null);
  const densityRef = useRef<TopBarDensity>("full");
  const [availableWidth, setAvailableWidth] = useState(0);
  useEffect(() => {
    const scroller = stripRef.current?.closest<HTMLElement>("[data-desktop-topbar-scroller]");
    if (!scroller || typeof ResizeObserver !== "function") return undefined;
    // The width budgets below are in 100%-scale pixels; controls grow with
    // the global font size, so measure the pane in the same unit.
    const measure = (): void => {
      setAvailableWidth((scroller.clientWidth * 16) / (UI_DEFAULT_ROOT_PX * scale));
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(scroller);
    return (): void => observer.disconnect();
  }, [scale]);
  // Lower bound for the complete session-control strip. Provider summaries own
  // their intrinsic compact width, and run configuration / session actions keep
  // their full touch targets. Auto margin restores the spacious, trailing
  // desktop layout whenever the pane can afford it; once the pane is narrower
  // than this strip, the margin collapses and the parent toolbar scrolls instead
  // of compressing controls into one another.
  const usageMinWidth = !showTopBarUsage
    ? 0
    : !hasSnapshot
      ? 132
      : widgetProviders.reduce((width, { provider }) => width + usageSegmentWidth(provider), 0) +
        44;
  // Compact, Clear and Stop live in the Prompt's delivery row.
  const actionCount = 1 + Number(Boolean(providerUpdate));
  const sessionActionsMinWidth =
    90 + (providerUpdate ? 104 : 0) + actionCount * DESKTOP_TOPBAR_CONTROL_GAP_PX;
  // Same cluster with the words in tooltips. Both numbers feed the density
  // decision, so the strip knows what it would cost BEFORE it collapses.
  const compactActionsMinWidth =
    actionCount * (ACTION_ICON_WIDTH_PX + DESKTOP_TOPBAR_CONTROL_GAP_PX);
  const budget = {
    config: CONFIG_MIN_WIDTH_PX,
    usage: usageMinWidth,
    actions: sessionActionsMinWidth,
    compactActions: compactActionsMinWidth,
    trailing: TOPBAR_TRAILING_WIDTH_PX,
  };
  const density = topBarDensity(availableWidth, budget, densityRef.current);
  densityRef.current = density;
  // Spare width is available to the summary, beyond the measured floor.
  const configMaxWidth = Math.min(
    CONFIG_MAX_WIDTH_PX,
    CONFIG_MIN_WIDTH_PX + Math.max(0, availableWidth - topBarWidth(budget, density)),
  );
  const controlsMinWidth =
    CONFIG_MIN_WIDTH_PX +
    usageMinWidth +
    (density === "full" ? sessionActionsMinWidth : compactActionsMinWidth) +
    2 * DESKTOP_TOPBAR_CONTROL_GAP_PX;
  return { stripRef, density, configMaxWidth, controlsMinWidth };
}

function TopBarConfigButton({
  options,
  status,
  dead,
  configSummary,
  fullSummary,
  configDisabled,
  configMaxWidth,
  configOpen,
  openConfig,
}: {
  options: readonly ConfigOption[];
  status: Status;
  dead: boolean;
  configSummary: string;
  fullSummary: string;
  configDisabled: boolean;
  configMaxWidth: number;
  configOpen: boolean;
  openConfig: () => void;
}): React.JSX.Element {
  return options.length === 0 && !dead && (status === "starting" || status === "running") ? (
    <LoadingSurface name="config_bar">
      <SkeletonBlock
        width={300}
        sx={{ height: DESKTOP_TOPBAR_CONTROL_SIZE, maxWidth: desktopSize(configMaxWidth) }}
      />
    </LoadingSurface>
  ) : (
    <Tooltip title={fullSummary || "Run configuration"}>
      <Button
        data-desktop-item="topbar-config"
        data-desktop-focus-default
        data-desktop-topbar-action="config"
        data-desktop-run-config
        size="small"
        color="inherit"
        variant="outlined"
        startIcon={
          <Tune
            sx={{
              ...desktopEmbeddedControlIconSx(),
              color: "text.secondary",
            }}
          />
        }
        endIcon={<ExpandMore fontSize="small" />}
        disabled={configDisabled}
        onClick={openConfig}
        sx={{
          ...desktopEmbeddedControlSx({
            open: configOpen,
          }),
          // Hug the full summary, growing into the pane's slack beyond
          // the strip's budget; truncate only past that.
          width: "auto",
          maxWidth: desktopSize(configMaxWidth),
          flexShrink: 0,
          height: DESKTOP_TOPBAR_CONTROL_SIZE,
          px: 1.15,
          justifyContent: "flex-start",
          textTransform: "none",
          minWidth: desktopSize(170),
          color: "text.primary",
          "& .MuiButton-startIcon": { mr: 0.8 },
          "& .MuiButton-endIcon": { ml: "auto" },
        }}
      >
        <Typography
          variant="caption"
          fontWeight={650}
          noWrap
          sx={{ flex: 1, minWidth: 0, textAlign: "left" }}
        >
          {configSummary || "Run configuration"}
        </Typography>
        <Box component="span" sx={{ display: "inline-flex", flexShrink: 0, ml: 0.75 }}>
          <LeaderKeycap
            leaderKey="TR"
            scopeAvailable={!configDisabled}
            {...(configOpen ? { availability: "active" as const } : {})}
          />
        </Box>
      </Button>
    </Tooltip>
  );
}

function LegacyUsageTrigger({
  widgetProviders,
  openUsage,
  usageOpen,
  clock,
}: {
  widgetProviders: ReturnType<typeof topBarWidgetProviders>;
  openUsage: () => void;
  usageOpen: boolean;
  clock: number;
}) {
  return (
    <ButtonBase
      data-desktop-item="topbar-usage"
      data-desktop-topbar-action="usage"
      data-desktop-quota
      onClick={openUsage}
      sx={{
        ...desktopEmbeddedControlSx({
          open: usageOpen,
        }),
        height: DESKTOP_TOPBAR_CONTROL_SIZE,
        px: 0.75,
        gap: 0.65,
        flexShrink: 0,
      }}
    >
      {widgetProviders.length > 0 ? (
        <Stack
          direction="row"
          alignItems="stretch"
          sx={{
            borderRadius: `${DESKTOP_INSET_RADIUS}px`,
            bgcolor: "action.hover",
            overflow: "hidden",
          }}
        >
          {widgetProviders.map(({ account, provider }, index) => (
            <UsageProviderSummary
              key={account.id}
              account={account}
              provider={provider}
              refreshing={account.native?.refreshing ?? false}
              first={index === 0}
              now={clock}
            />
          ))}
        </Stack>
      ) : (
        <Typography variant="caption" color="text.secondary">
          Loading usage…
        </Typography>
      )}
      <Box component="span" sx={{ display: "inline-flex", flexShrink: 0 }}>
        <LeaderKeycap leaderKey="TU" {...(usageOpen ? { availability: "active" as const } : {})} />
      </Box>
    </ButtonBase>
  );
}

/** Non-cockpit callers retain their visual strip. Only this component observes
 * the strip's width and loads the About layout, not the headless dialog owner. */
export function LegacyDesktopTopBarStrip({
  sessionId,
  session,
  status,
  dead,
  options,
  connected,
  clock,
  usageAccounts,
  hasSnapshot,
  showTopBarUsage,
  configOpen,
  usageOpen,
  updateOpen,
  reloadOpen,
  openConfig,
  openUsage,
  openUpdate,
  openReload,
}: {
  sessionId: string;
  session: SessionMeta | undefined;
  status: Status;
  dead: boolean;
  options: readonly ConfigOption[];
  connected: boolean;
  clock: number;
  usageAccounts: readonly UsageAccountCard[];
  hasSnapshot: boolean;
  showTopBarUsage: boolean;
  configOpen: boolean;
  usageOpen: boolean;
  updateOpen: boolean;
  reloadOpen: boolean;
  openConfig: () => void;
  openUsage: () => void;
  openUpdate: () => void;
  openReload: () => void;
}) {
  const providerUpdate = sessionProviderUpdate(session);
  // Missing Provider options never disable Matrix's own settings entry point.
  const configDisabled = session === undefined;
  const configSummary = options.map(compactOptionName).join(" · ");
  // The strip follows the About layout (Settings → Info → Customize layout).
  const layout = useAboutPreferences(connected);
  const layoutValues = layout.data?.preferences.values ?? DEFAULT_ABOUT_VALUES;
  const widgetProviders = topBarWidgetProviders(usageAccounts, layoutValues,session?.provider_account_id);
  const { stripRef, density, configMaxWidth, controlsMinWidth } = useTopBarStripLayout(
    showTopBarUsage,
    hasSnapshot,
    widgetProviders,
    providerUpdate,
  );
  const updateSchedule =
    providerUpdate && session
      ? providerUpdateScheduleText(providerUpdate, providerUpdateWaitsForTurn(session), clock)
      : null;
  const updateTooltip =
    providerUpdate && session
      ? `${providerName(
          session.provider,
          session.provider_version,
          session.provider_generation_digest,
        )} ${session.provider_version ?? ""} → ${providerUpdate.version}${
          updateSchedule ? ` · ${updateSchedule}` : ""
        }`
      : "";

  return (
    <Stack
      ref={stripRef}
      data-desktop-topbar-controls
      data-desktop-topbar-density={density}
      direction="row"
      alignItems="center"
      // Segments that hug their text leave part of the reserved minimum
      // unused; keep that slack on the title side, not inside the cluster.
      justifyContent="flex-end"
      spacing={DESKTOP_TOPBAR_CONTROL_GAP}
      sx={{
        flex: "0 0 auto",
        // Budgets are 100%-scale px, like availableWidth; scale them back.
        minWidth: desktopSize(controlsMinWidth),
        ml: "auto",
        overflow: "visible",
      }}
    >
      <TopBarConfigButton
        options={options}
        status={status}
        dead={dead}
        configSummary={configSummary}
        fullSummary={fullOptionSummary(options)}
        configDisabled={configDisabled}
        configMaxWidth={configMaxWidth}
        configOpen={configOpen}
        openConfig={openConfig}
      />
      {showTopBarUsage && (!hasSnapshot || widgetProviders.length > 0) && (
        <LegacyUsageTrigger
          widgetProviders={widgetProviders}
          openUsage={openUsage}
          usageOpen={usageOpen}
          clock={clock}
        />
      )}
      <DesktopTopBarAlerts />

      <DesktopTopBarSessionActions
        sessionId={sessionId}
        session={session}
        providerUpdate={providerUpdate}
        updateTooltip={updateTooltip}
        updateOpen={updateOpen}
        reloadOpen={reloadOpen}
        showReload={showTopBarUsage}
        density={density}
        onOpenUpdate={openUpdate}
        onOpenReload={openReload}
      />
    </Stack>
  );
}
