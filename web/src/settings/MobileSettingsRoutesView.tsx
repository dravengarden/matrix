import { ServiceCapacity } from "./ServiceCapacity";
import { heldReason, heldSettings, serviceMark } from "../service/serviceFunctions";
import {CardAccess,resources} from "./ResourceCards";
import {useContext as useAccessContext} from "react";
import { FleetHandoff, UsageQuotas } from "./v4/OperationalSections";
import { MatrixIntegrationSettings } from "../integration/CowboyIntegrationSettings";
import { Check as CheckIcon, ExpandLess, ExpandMore } from "@mui/icons-material";
import {
  Box,
  Button,
  MenuItem,
  Select,
  Stack,
  Switch,
  Typography,
  type SxProps,
  type Theme,
} from "@mui/material";
import { useEffect, useState, type RefObject } from "react";
import { AgentToolsSettings } from "../AgentToolsPanel";
import { ClientUpdateSettings } from "../ClientUpdateSettings";
import { InfoContent } from "../InfoSheet";
import { ExperimentsPanel } from "../ExperimentsPanel";
import { UpgradesDashboard } from "../upgrades/UpgradesDashboard";
import { Action } from "../ui/primitives";
import { ObservabilityDashboard } from "../observability/ObservabilityDashboard";
import { MobileEvalsRoute } from "../evals/EvalsLazy";
import { evalsEntryHidden, probeEvalsAvailability, useEvalsAvailability } from "../evals/route";
import { ProductAccountMenu } from "../auth/ProductAccountMenu";
import { ProductAccountSecurity } from "../auth/ProductAccountSecurity";
import { ProductDevicesPanel } from "../auth/ProductDevicesPanel";
import { ProductSessionCapacityPanel } from "../auth/ProductSessionCapacityPanel";
import { setComposerDebugSetting } from "../composerDebugSetting";
import { FONT_PRESETS, type FontPreset } from "../fonts";
import { ReviewSettingsContent } from "../mobile/review/ReviewSettings";
import { NotificationSettingsContent } from "../NotificationSettings";
import { reportComposerDebugModeChanged } from "../composer/composerInputDebug";
import {
  FONT_SCALE_PRESETS,
  nearestPreset,
  PADDING_PRESETS,
  setFontScale,
  setFontVariant,
  setPadding,
  type ReadingSettings,
} from "../readingSettings";
import type { ProviderSettingsIntent } from "../SettingsShell";
import type { Mode as ThemeMode } from "../theme";
import { THEMES, themeForAppearance } from "../ui/themes/registry";
import { setThemeForAppearance, useThemeSettings } from "../ui/themes/runtime";
import {
  MobileSettingsRoute,
  type MobileSettingsSection,
} from "./DesktopSettingsPrimitives";
import { MachinesContent, ProvidersContent } from "./SettingsMachinesPanel";

function MobileThemePaletteRows(): React.JSX.Element {
  const themeSettings = useThemeSettings();
  const darkThemes = THEMES.filter((t) => t.appearance === "dark");
  const lightThemes = THEMES.filter((t) => t.appearance === "light");
  const selectedDark = themeForAppearance("dark", themeSettings.darkThemeId);
  const selectedLight = themeForAppearance("light", themeSettings.lightThemeId);
  return (
    <>
      {(
        [
          ["dark", "Dark theme", "Palette used in dark appearance", selectedDark.id, darkThemes],
          ["light", "Light theme", "Palette used in light appearance", selectedLight.id, lightThemes],
        ] as const
      ).map(([appearance, label, caption, value, list]) => (
        <Stack
          key={appearance}
          direction="row"
          alignItems="center"
          justifyContent="space-between"
          spacing={2}
        >
          <Stack>
            <Typography variant="body2">{label}</Typography>
            <Typography variant="caption" color="text.secondary">
              {caption}
            </Typography>
          </Stack>
          <Select
            size="small"
            value={value}
            onChange={(event): void => setThemeForAppearance(appearance, event.target.value)}
            sx={{ minWidth: 148 }}
          >
            {list.map((item) => (
              <MenuItem key={item.id} value={item.id}>
                {item.name}
              </MenuItem>
            ))}
          </Select>
        </Stack>
      ))}
    </>
  );
}

function MobileAppearanceRouteContent({
  themeMode,
  onSetThemeMode,
  reading,
  selectedFont,
  fontOpen,
  setFontOpen,
  fontCardSx,
}: {
  themeMode: ThemeMode;
  onSetThemeMode: (mode: ThemeMode) => void;
  reading: ReadingSettings;
  selectedFont: FontPreset;
  fontOpen: boolean;
  setFontOpen: (open: boolean) => void;
  fontCardSx: (active: boolean) => SxProps<Theme>;
}): React.JSX.Element {
  return (
    <Stack spacing={2}>
      <ClientUpdateSettings />
      <Stack
        direction="row"
        alignItems="center"
        justifyContent="space-between"
        spacing={2}
      >
        <Stack>
          <Typography variant="body2">Mode</Typography>
          <Typography variant="caption" color="text.secondary">
            Follow the system or pin dark or light
          </Typography>
        </Stack>
        <Select
          size="small"
          value={themeMode}
          onChange={(event): void =>
            onSetThemeMode(event.target.value as ThemeMode)}
          sx={{ minWidth: 104 }}
        >
          {(["system", "light", "dark"] as const).map((mode) => (
            <MenuItem key={mode} value={mode}>
              {mode.charAt(0).toUpperCase() + mode.slice(1)}
            </MenuItem>
          ))}
        </Select>
      </Stack>
      <MobileThemePaletteRows />

      {/* Reading comfort — scales only the transcript message content
          and its side gutter (chrome stays put). Dropdowns, not a
          slider: they tap cleanly on touch (see readingSettings). */}
      {/* Font family — collapsible. Collapsed shows the current
          face previewed in itself (so the selection is always
          visible without the 7-card list filling the screen);
          expanding drops the full picker, and choosing a face
          auto-collapses. Each card previews its own @fontsource
          woff2 (loaded lazily once selected). */}
      {fontOpen ? (
        <Stack spacing={0.75}>
          {/* Collapse header */}
          <Box
            onClick={(): void => setFontOpen(false)}
            sx={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              cursor: "pointer",
              px: 0.5,
            }}
          >
            <Typography variant="body2">
              Reading font
            </Typography>
            <ExpandLess sx={{ color: "text.secondary" }} />
          </Box>
          {FONT_PRESETS.map((preset) => {
            const selected = reading.fontVariant === preset.id;
            return (
              <Box
                key={preset.id}
                onClick={(): void => {
                  setFontVariant(preset.id);
                  setFontOpen(false);
                }}
                sx={fontCardSx(selected)}
              >
                <Box sx={{ minWidth: 0 }}>
                  <Typography
                    sx={{
                      fontFamily: preset.stack,
                      fontSize: "1.05rem",
                      lineHeight: 1.3,
                    }}
                    noWrap
                  >
                    {preset.label} · 阅读 Aa
                  </Typography>
                  <Typography
                    variant="caption"
                    color="text.secondary"
                    noWrap
                  >
                    {preset.note}
                  </Typography>
                </Box>
                {selected && (
                  <CheckIcon
                    fontSize="medium"
                    color="primary"
                  />
                )}
              </Box>
            );
          })}
        </Stack>
      ) : (
        // Collapsed summary — the current face, tap to change.
        <Box
          onClick={(): void => setFontOpen(true)}
          aria-label="Change reading font"
          sx={fontCardSx(false)}
        >
          <Box sx={{ minWidth: 0 }}>
            <Typography
              variant="caption"
              color="text.secondary"
            >
              Reading font
            </Typography>
            <Typography
              sx={{
                fontFamily: selectedFont.stack,
                fontSize: "1.05rem",
                lineHeight: 1.3,
              }}
              noWrap
            >
              {selectedFont.label} · 阅读 Aa
            </Typography>
          </Box>
          <ExpandMore sx={{ color: "text.secondary" }} />
        </Box>
      )}
    </Stack>
  );
}

function MobileReadingRouteContent({
  reading,
}: {
  reading: ReadingSettings;
}): React.JSX.Element {
  return (
    <Stack spacing={2}>
      <Stack
        direction="row"
        alignItems="center"
        justifyContent="space-between"
        spacing={2}
      >
        <Stack>
          <Typography variant="body2">Font size</Typography>
          <Typography variant="caption" color="text.secondary">
            Scales all app text
          </Typography>
        </Stack>
        <Select
          size="small"
          value={nearestPreset(reading.fontScale, FONT_SCALE_PRESETS)}
          onChange={(e): void => setFontScale(Number(e.target.value))}
          sx={{ minWidth: 104 }}
        >
          {FONT_SCALE_PRESETS.map((v) => (
            <MenuItem key={v} value={v}>
              {Math.round(v * 100)}%
            </MenuItem>
          ))}
        </Select>
      </Stack>
      <Stack
        direction="row"
        alignItems="center"
        justifyContent="space-between"
        spacing={2}
      >
        <Stack>
          <Typography variant="body2">Padding</Typography>
          <Typography variant="caption" color="text.secondary">
            Side gutter of the transcript + composer
          </Typography>
        </Stack>
        <Select
          size="small"
          value={nearestPreset(reading.padding, PADDING_PRESETS)}
          onChange={(e): void => setPadding(Number(e.target.value))}
          sx={{ minWidth: 104 }}
        >
          {PADDING_PRESETS.map((v) => (
            <MenuItem key={v} value={v}>
              {`${v}px`}
            </MenuItem>
          ))}
        </Select>
      </Stack>
    </Stack>
  );
}

function MobileUpgradesFleetRoute(): React.JSX.Element {
  const [surface, setSurface] = useState<"upgrades" | "fleet-ops">("upgrades");
  return (
    <Stack spacing={1.5}>
      <Box
        role="group"
        aria-label="Operational fleet surface"
        data-mobile-fleet-switcher
        sx={{ display: "flex", flexWrap: "wrap", gap: 1 }}
      >
        <Action
          variant="subtle"
          density="touch"
          active={surface === "upgrades"}
          onClick={() => setSurface("upgrades")}
        >
          Upgrades &amp; Rollouts
        </Action>
        <Action
          variant="subtle"
          density="touch"
          active={surface === "fleet-ops"}
          onClick={() => setSurface("fleet-ops")}
        >
          Fleet CI/CD Ops
        </Action>
      </Box>
      {surface === "fleet-ops" ? <FleetHandoff /> : <UpgradesDashboard compact />}
    </Stack>
  );
}

/** The panels of the present sign-in keep their place without being mounted:
 * each of them asks its server as soon as it appears. */
function HeldAccountRows(): React.JSX.Element {
  return (
    <Stack>
      {["Session capacity", "Passkeys & verification", "Connected devices"].map((label) => (
        label === "Session capacity" && !heldReason("settings.capacity") ? (
          <Stack key={label} spacing={1}><Typography variant="subtitle2">{label}</Typography><ServiceCapacity /></Stack>
        ) :
        <Button
          key={label}
          color="inherit"
          {...serviceMark("settings.security")}
          sx={{ minHeight: 44, justifyContent: "flex-start", textTransform: "none" }}
        >
          {label}
        </Button>
      ))}
    </Stack>
  );
}

function MobileSettingsSecondaryRoutes({
  mobileSettingsSection,
  changeMobileSettingsSection,
  initialProviderIntent,
}: {
  mobileSettingsSection: MobileSettingsSection | null;
  changeMobileSettingsSection: (next: MobileSettingsSection | null) => void;
  initialProviderIntent?: ProviderSettingsIntent | null | undefined;
}): React.JSX.Element {
  const evalsHidden = evalsEntryHidden(useEvalsAvailability());
  // One health read per page decides whether the Evals route is offered.
  useEffect(() => { if (!heldSettings("evals")) probeEvalsAvailability(); }, []);
  return (
    <>
      <MobileSettingsRoute id="integration" title="Matrix Integration" description="Matrix MCP skills and default policies" activeSection={mobileSettingsSection} onChange={changeMobileSettingsSection}>
        <MatrixIntegrationSettings />
      </MobileSettingsRoute>
      <MobileSettingsRoute
        id="code"
        title="Code & diff"
        description="Code display and review preferences"
        activeSection={mobileSettingsSection}
        onChange={changeMobileSettingsSection}
      >
        <Box data-settings-section="code" sx={{ scrollMarginTop: 16 }}>
          <ReviewSettingsContent />
        </Box>
      </MobileSettingsRoute>

      <MobileSettingsRoute
        id="notifications"
        title="Notifications"
        description="Apple alerts, privacy, sound, and vibration"
        activeSection={mobileSettingsSection}
        onChange={changeMobileSettingsSection}
      >
        <NotificationSettingsContent embedded />
      </MobileSettingsRoute>

      <MobileSettingsRoute
        id="providers"
        title="Accounts & sign-in"
        description="Provider authentication and accounts"
        activeSection={mobileSettingsSection}
        onChange={changeMobileSettingsSection}
      >
        <ProvidersContent
          embedded
          providerIntent={initialProviderIntent ?? undefined}
        />
      </MobileSettingsRoute>

      <MobileSettingsRoute
        id="machines"
        title="Machines"
        description="Connected runtimes, projects and versions"
        activeSection={mobileSettingsSection}
        onChange={changeMobileSettingsSection}
      >
        <MachinesContent embedded onInspectUpgrades={() => changeMobileSettingsSection("upgrades")} />
      </MobileSettingsRoute>

      <MobileSettingsRoute
        id="info"
        title="About"
        description="Matrix information and diagnostics"
        activeSection={mobileSettingsSection}
        onChange={changeMobileSettingsSection}
      >
        <InfoContent />
      </MobileSettingsRoute>

      <MobileSettingsRoute
        id="observability"
        title="Observability & Performance"
        description="Read-only performance, bugs, logs, and storage health"
        activeSection={mobileSettingsSection}
        onChange={changeMobileSettingsSection}
      >
        <ObservabilityDashboard compact />
      </MobileSettingsRoute>

      {(!evalsHidden || mobileSettingsSection === "evals") && (
        <MobileSettingsRoute
          id="evals"
          title="Evals"
          description="Read-only metric scorecard, explorer and data health"
          activeSection={mobileSettingsSection}
          onChange={changeMobileSettingsSection}
        >
          <MobileEvalsRoute />
        </MobileSettingsRoute>
      )}

      <MobileSettingsRoute
        id="upgrades"
        title="Upgrades & Rollouts"
        description="Read-only fleet drift, Plugins, runtimes, receipts, and CI/CD Ops"
        activeSection={mobileSettingsSection}
        onChange={changeMobileSettingsSection}
      >
        <MobileUpgradesFleetRoute />
      </MobileSettingsRoute>

      {/* Keep legacy deep links without a second Logs entry in the index. */}
      {mobileSettingsSection === "logs" && (
        <MobileSettingsRoute
          id="logs"
          title="Logs"
          description="Usage and diagnostic history"
          activeSection={mobileSettingsSection}
          onChange={changeMobileSettingsSection}
        >
          <ObservabilityDashboard compact initialTab="logs" />
        </MobileSettingsRoute>
      )}

      <MobileSettingsRoute
        id="account"
        title="Account"
        description="Product login, Passkeys, clients, and sign out"
        activeSection={mobileSettingsSection}
        onChange={changeMobileSettingsSection}
      >
        <Stack data-mobile-account-sections spacing={2}>
          {heldReason("settings.security") ? <HeldAccountRows /> : <>
            <ProductSessionCapacityPanel />
            <ProductAccountSecurity />
            <ProductDevicesPanel hideWhenEmpty />
            <ProductAccountMenu />
          </>}
        </Stack>
      </MobileSettingsRoute>

      <MobileSettingsRoute
        id="experiments"
        title="Experiments"
        description="A/B rollouts, approval queue, and telemetry verdicts"
        activeSection={mobileSettingsSection}
        onChange={changeMobileSettingsSection}
      >
        <ExperimentsPanel compact />
      </MobileSettingsRoute>
    </>
  );
}

export function MobileSettingsRoutesView({
  settingsListRef,
  mobileSettingsSection,
  changeMobileSettingsSection,
  themeMode,
  onSetThemeMode,
  reading,
  selectedFont,
  fontOpen,
  setFontOpen,
  fontCardSx,
  composerDebug,
  initialProviderIntent,
}: {
  settingsListRef: RefObject<HTMLDivElement | null>;
  mobileSettingsSection: MobileSettingsSection | null;
  changeMobileSettingsSection: (next: MobileSettingsSection | null) => void;
  themeMode: ThemeMode;
  onSetThemeMode: (mode: ThemeMode) => void;
  reading: ReadingSettings;
  selectedFont: FontPreset;
  fontOpen: boolean;
  setFontOpen: (open: boolean) => void;
  fontCardSx: (active: boolean) => SxProps<Theme>;
  composerDebug: boolean;
  initialProviderIntent?: ProviderSettingsIntent | null | undefined;
}): React.JSX.Element {
  const access=useAccessContext(CardAccess);
  return (
    <Stack
      key={mobileSettingsSection ?? "index"}
      ref={settingsListRef}
      data-settings-list="true"
      data-mobile-settings-level={mobileSettingsSection === null ? "index" : "detail"}
      spacing={0}
      sx={{
        animation: "mobile-settings-route-enter 140ms cubic-bezier(0.2, 0.8, 0.2, 1) both",
        willChange: "transform, opacity",
        "@keyframes mobile-settings-route-enter": {
          from: {
            opacity: 0,
            transform: mobileSettingsSection === null
              ? "translate3d(-8px, 0, 0)"
              : "translate3d(8px, 0, 0)",
          },
          to: { opacity: 1, transform: "translate3d(0, 0, 0)" },
        },
        "@media (prefers-reduced-motion: reduce)": {
          animation: "none",
        },
      }}
    >
      {access?.mode==="ready"&&resources.map(r=>mobileSettingsSection===null||r.id==="usage"||r.id==="automations"?<MobileSettingsRoute key={r.id} id={r.id} title={r.label} description={r.description} activeSection={mobileSettingsSection} onChange={changeMobileSettingsSection}>{r.id==="usage"?<UsageQuotas/>:null}</MobileSettingsRoute>:null)}
      <MobileSettingsRoute
        id="appearance"
        title="Appearance"
        description="Theme, app icon, and reading font"
        activeSection={mobileSettingsSection}
        onChange={changeMobileSettingsSection}
      >
        <MobileAppearanceRouteContent
          themeMode={themeMode}
          onSetThemeMode={onSetThemeMode}
          reading={reading}
          selectedFont={selectedFont}
          fontOpen={fontOpen}
          setFontOpen={setFontOpen}
          fontCardSx={fontCardSx}
        />
      </MobileSettingsRoute>

      <MobileSettingsRoute
        id="reading"
        title="Reading layout"
        description="Text size, padding, and line spacing"
        activeSection={mobileSettingsSection}
        onChange={changeMobileSettingsSection}
      >
        <MobileReadingRouteContent reading={reading} />
      </MobileSettingsRoute>

      <MobileSettingsRoute
        id="agent"
        title="Agent behavior"
        description="Agent tools and composer diagnostics"
        activeSection={mobileSettingsSection}
        onChange={changeMobileSettingsSection}
      >
        <Stack spacing={2}>
          <AgentToolsSettings />
          <Stack
            direction="row"
            alignItems="center"
            justifyContent="space-between"
            spacing={2}
          >
            <Stack>
              <Typography variant="body2">
                Debug mode
              </Typography>
              <Typography variant="caption" color="text.secondary">
                Send verbose composer input logs so an agent can
                diagnose caret, IME, and Return on this device
              </Typography>
            </Stack>
            <Switch
              checked={composerDebug}
              onChange={(e): void => {
                setComposerDebugSetting(e.target.checked);
                reportComposerDebugModeChanged(e.target.checked);
              }}
              inputProps={{ "aria-label": "Composer debug mode" }}
            />
          </Stack>
        </Stack>
      </MobileSettingsRoute>

      <MobileSettingsSecondaryRoutes
        mobileSettingsSection={mobileSettingsSection}
        changeMobileSettingsSection={changeMobileSettingsSection}
        initialProviderIntent={initialProviderIntent}
      />
    </Stack>
  );
}
