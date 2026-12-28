import { Notice } from "../../ui/primitives";
import { ServiceAccounts } from "../ServiceAccounts";
import { newServiceOnly, heldSection } from "../../service/serviceFunctions";
import { Box } from "@mui/material";
import { useContext, useEffect, useId, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { CardAccess, ResourceCards, resources } from "../ResourceCards";
import { useSettingsCardAccess } from "../../useCardAccess";
import {
  SETTINGS_V4_INDEX,
  settingsV4Section,
  type ControlCenterTab,
} from "../../desktop/controlCenterTabs";
import { useProductAuth } from "../../auth/ProductAuthGate";
import { desktopScrollbarSx } from "../../desktop/desktopScrollbar";
import { ModalPane } from "../../desktop/modalCockpitViews";
import {
  ModalCockpitScope,
  ModalStatusStrip,
  type ModalCockpitFocus,
} from "../../ui/workbench/Overlay";
import { KeyLayerGate, Text, useUiTokens } from "../../ui/primitives";
import { DesktopModalHostContext } from "../../desktop/desktopLayerFocusStore";
import { uiSize } from "../../ui/tokens/designTokens";
import type { SettingsProductFocus } from "../../appSettings";
import type { Mode } from "../../theme";
import type { ThemeAppearance } from "../../ui/themes/types";
import type { ProviderSettingsIntent } from "../../SettingsShell";
import { SettingsSearchScope } from "../DesktopSettingsPrimitives";
import { useSettingsSearch } from "./settingsSearch";
import { useSettingsKeys } from "./useSettingsKeys";
import { Appearance } from "./Appearance";
import { EditorKeys } from "./EditorKeys";
import {
  AccountDiagnostics,
  AgentsSkills,
  MachinesPlacement,
  Notifications,
  ObservabilityPerformance,
  UsageQuotas,
  UpgradesRollouts,
} from "./OperationalSections";
import { Section5ProvidersAccounts } from "./Section5ProvidersAccounts";
import {
  SectionHeader,
  SectionNavigation,
  SettingsHeader,
  SettingsHelp,
  useSettingsSections,
} from "./SettingsCenterChrome";

type CenterProps = {
  initialTab: ControlCenterTab;
  initialSection: SettingsProductFocus;
  themeMode: Mode;
  onSetThemeMode: (m: Mode) => void;
  onOpenThemePicker: (appearance: ThemeAppearance) => void;
  providerIntent?: ProviderSettingsIntent | undefined;
  onClose: () => void;
};

/** Preference-row sections keep a comfortable single-column measure so Vim
 * j/k vertical order and label-to-control eye scan stay crisp. Inventory,
 * directory, usage and dashboard sections use the full fluid canvas width. */
function isPreferenceMeasureSection(section: number): boolean {
  return (
    section === SETTINGS_V4_INDEX.appearance ||
    section === SETTINGS_V4_INDEX.editor ||
    section === SETTINGS_V4_INDEX.notifications
  );
}

/** Operational sections put live quotas, accounts and machine inventory above
 * the authorized resource directory. Agents, Skills & MCP and Automations keep
 * the directory first as their primary surface. */
function isPrimaryPanelFirstSection(section: number): boolean {
  return (
    section === SETTINGS_V4_INDEX.providers ||
    section === SETTINGS_V4_INDEX.machines ||
    section === SETTINGS_V4_INDEX.usage
  );
}

function SettingsPanel(props: CenterProps & { section: number; onInspectUpgrades: () => void }) {
  const { section, themeMode, onSetThemeMode, providerIntent, initialTab, onOpenThemePicker } =
    props;
  const access = useContext(CardAccess);
  switch (section) {
    case SETTINGS_V4_INDEX.appearance:
      return (
        <Appearance
          themeMode={themeMode}
          onSetThemeMode={onSetThemeMode}
          onOpenThemePicker={onOpenThemePicker}
        />
      );
    case SETTINGS_V4_INDEX.editor:
      return <EditorKeys />;
    case SETTINGS_V4_INDEX.notifications:
      return <Notifications />;
    case 10:
    case SETTINGS_V4_INDEX.agents:
      return (
        <AgentsSkills
          section={access?.mode === "ready" ? (section === 10 ? "skills" : "agents") : undefined}
        />
      );
    case SETTINGS_V4_INDEX.providers:
      if (newServiceOnly()) return <ServiceAccounts />;
      return (
        <Section5ProvidersAccounts
          providerIntent={providerIntent}
          onInspectUpgrades={props.onInspectUpgrades}
        />
      );
    case SETTINGS_V4_INDEX.machines:
      return <MachinesPlacement onInspectUpgrades={props.onInspectUpgrades} />;
    case SETTINGS_V4_INDEX.usage:
      return <UsageQuotas />;
    case SETTINGS_V4_INDEX.observability:
      return (
        <ObservabilityPerformance initialTab={initialTab === "logs" ? "logs" : "performance"} />
      );
    case SETTINGS_V4_INDEX.upgrades:
      return <UpgradesRollouts />;
    case SETTINGS_V4_INDEX.account:
      return <AccountDiagnostics experiments={initialTab === "experiments"} />;
    default:
      return null;
  }
}

function SettingsSectionContent({
  props,
  section,
  breadcrumb,
  query,
  localOwner,
  matches,
  onInspectUpgrades,
}: {
  props: CenterProps;
  section: number;
  breadcrumb: string;
  query: string;
  localOwner: boolean;
  matches: boolean;
  onInspectUpgrades: () => void;
}) {
  const access = useContext(CardAccess);
  const held = heldSection(section);
  if (held)
    return (
      <>
        <SectionHeader section={section} breadcrumb="" query="" localOwner={localOwner} />
        <Notice tone="neutral" sx={{ mt: uiSize(8) }}>
          {held}
        </Notice>
      </>
    );
  if (!access && resources.some((r) => r.index === section))
    return <span role="status">Loading Settings…</span>;
  if (access?.mode === "denied" && resources.some((r) => r.index === section))
    return <span role="alert">Resource access unavailable</span>;
  if (!matches) {
    return (
      <Box sx={{ py: uiSize(40), textAlign: "center" }}>
        <Text role="body" tone="muted">
          No settings match “{query}”.
        </Text>
      </Box>
    );
  }
  const primaryFirst = isPrimaryPanelFirstSection(section);
  return (
    <>
      <SectionHeader
        section={section}
        breadcrumb={breadcrumb}
        query={query}
        localOwner={localOwner}
      />
      <SettingsSearchScope.Provider
        value={{ section, query, localOwner, ready: access?.mode === "ready" }}
      >
        <Box
          key={section}
          sx={{
            pt: uiSize(8),
            minWidth: 0,
            display: "flex",
            flexDirection: "column",
            gap: uiSize(8),
          }}
        >
          {!primaryFirst && <ResourceCards index={section} />}
          <SettingsPanel {...props} section={section} onInspectUpgrades={onInspectUpgrades} />
          {primaryFirst && <ResourceCards index={section} />}
        </Box>
      </SettingsSearchScope.Provider>
    </>
  );
}

function settingsStatusHints(focus: ModalCockpitFocus, query: string, breadcrumb: string) {
  if (focus.mode === "INPUT")
    return [
      ...(focus.pane === "search" ? [{ keys: "↵", label: "Results" }] : []),
      { keys: "Esc", label: focus.pane === "search" ? "Clear search" : "Normal" },
    ];
  if (focus.mode === "PICKER")
    return [
      { keys: "⌃J/K", label: "Move" },
      { keys: "⌃H/L", label: "Fold/Open" },
    ];
  return [
    ...(focus.pane === "navigation"
      ? [
          { keys: "1–9, 0", label: "Section" },
          { keys: "j/k", label: "Move" },
          { keys: "↵", label: "Open" },
        ]
      : [
          { keys: "j/k", label: "Row" },
          { keys: "←/→", label: "Change" },
          { keys: "A–Z", label: "Jump" },
        ]),
    { keys: "h/l", label: "Pane" },
    { keys: "[/]", label: "Section" },
    { keys: "/", label: "Search" },
    { keys: "?", label: "Keys" },
    ...(query || breadcrumb ? [{ keys: "Esc", label: query ? "Clear search" : "Back" }] : []),
  ];
}

function SettingsContentPane({
  props,
  section,
  breadcrumb,
  query,
  localOwner,
  sectionMatches,
  scroll,
  onInspectUpgrades,
}: {
  props: CenterProps;
  section: number;
  breadcrumb: string;
  query: string;
  localOwner: boolean;
  sectionMatches: boolean;
  scroll: RefObject<HTMLDivElement | null>;
  onInspectUpgrades: () => void;
}) {
  const sections = useSettingsSections();
  const tokens = useUiTokens();
  const preferenceMeasure = isPreferenceMeasureSection(section);
  return (
    <ModalPane
      pane="content"
      label={sections.label(section)!}
      entry="[data-settings-row]"
      frameOverlay
      sx={{
        flex: 1,
        minWidth: 0,
        minHeight: 0,
        display: "flex",
        flexDirection: "column",
        overflow: "hidden",
        bgcolor: tokens.surface.canvas,
      }}
    >
      <Box
        ref={scroll}
        role="region"
        aria-label={sections.label(section)}
        data-settings-scroll
        sx={{
          flex: 1,
          minWidth: 0,
          minHeight: 0,
          overflowY: "auto",
          scrollPaddingTop: 85,
          scrollPaddingBlockStart: `max(85px, calc(42px + ${uiSize(44)}))`,
          ...desktopScrollbarSx,
        }}
      >
        <Box
          sx={{
            width: "100%",
            maxWidth: uiSize(preferenceMeasure ? 960 : 1280),
            mx: preferenceMeasure ? 0 : "auto",
            px: uiSize(20),
            pb: uiSize(24),
            containerType: "inline-size",
            containerName: "settings-canvas",
          }}
        >
          <SettingsSectionContent
            props={props}
            section={section}
            breadcrumb={breadcrumb}
            query={query}
            localOwner={localOwner}
            matches={sectionMatches}
            onInspectUpgrades={onInspectUpgrades}
          />
        </Box>
      </Box>
    </ModalPane>
  );
}

export function DesktopSettingsCenter(props: CenterProps) {
  const { me } = useProductAuth();
  const access = useSettingsCardAccess(true, me.user_id ?? me.account);
  return (
    <CardAccess.Provider value={access}>
      <Center key={me.user_id ?? me.account} {...props} />
    </CardAccess.Provider>
  );
}

function Center(props: CenterProps) {
  const access = useContext(CardAccess);
  const ready = access?.mode === "ready";
  const { initialTab, initialSection, providerIntent, onClose } = props;
  const { me } = useProductAuth();
  const localOwner = me.auth_enabled === false;
  const [section, setSection] = useState(settingsV4Section(initialTab, initialSection));
  const { query, setQuery, matches, sectionMatches, changeQuery } = useSettingsSearch(
    section,
    setSection,
    localOwner,
    ready,
  );
  const [help, setHelp] = useState(false);
  const [breadcrumb, setBreadcrumb] = useState("");
  const hostId = useContext(DesktopModalHostContext);
  const ownId = useId();
  const layerId = hostId ?? ownId;
  const root = useRef<HTMLDivElement>(null);
  const scroll = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  useEffect(() => {
    setSection(
      ready && initialTab === "integration" ? 10 : settingsV4Section(initialTab, initialSection),
    );
    setQuery("");
  }, [initialTab, initialSection, providerIntent?.requestId]);
  useEffect(() => {
    if (ready && initialTab === "integration")
      setSection((previous) => (previous === SETTINGS_V4_INDEX.agents ? 10 : previous));
  }, [ready, initialTab]);
  useLayoutEffect(() => {
    scroll.current?.scrollTo(0, 0);
    setBreadcrumb("");
  }, [section]);
  useSettingsKeys({
    order: useSettingsSections().order.filter((index) => !heldSection(index)),
    matches,
    root,
    scroll,
    search,
    help,
    setHelp,
    query,
    setQuery,
    section,
    setSection,
    localOwner,
    onClose,
  });

  return (
    <DesktopModalHostContext.Provider value={null}>
      <KeyLayerGate layerId={layerId} live>
        <ModalCockpitScope
          id={layerId}
          label="Settings"
          hasClose
          claimEscape={Boolean(query || breadcrumb)}
          hints={(focus) => settingsStatusHints(focus, query, breadcrumb)}
        >
          <Box
            ref={root}
            data-desktop-focus-layer={layerId}
            tabIndex={-1}
            data-desktop-modal-keys="own"
            data-desktop-keys="own"
            data-desktop-settings-workbench
            onFocusCapture={(event) => {
              const target = event.target as HTMLElement;
              if (
                !root.current?.contains(target) ||
                target.closest("[data-desktop-focus-layer]") !== root.current
              )
                return;
              const row = target.closest<HTMLElement>("[data-settings-row]");
              const card = target.closest<HTMLElement>("[data-settings-card]");
              scroll.current
                ?.querySelector("[data-settings-cursor]")
                ?.removeAttribute("data-settings-cursor");
              row?.setAttribute("data-settings-cursor", "true");
              setBreadcrumb(
                card?.querySelector("[aria-expanded='true']")
                  ? (card.dataset.settingsCard ?? "")
                  : "",
              );
            }}
            sx={{
              display: "flex",
              flexDirection: "column",
              flex: 1,
              minHeight: 0,
              outline: "none",
              position: "relative",
              overflow: "hidden",
            }}
          >
            <SettingsHeader
              search={search}
              query={query}
              setQuery={changeQuery}
              onClose={onClose}
            />
            <Box
              sx={{
                display: "flex",
                flex: 1,
                minWidth: 0,
                minHeight: 0,
                gap: uiSize(6),
                p: uiSize(6),
              }}
            >
              <SectionNavigation
                matches={matches}
                query={query}
                section={section}
                setSection={setSection}
                localOwner={localOwner}
              />
              <SettingsContentPane
                props={props}
                section={section}
                breadcrumb={breadcrumb}
                query={query}
                localOwner={localOwner}
                sectionMatches={sectionMatches}
                onInspectUpgrades={() => {
                  setQuery("");
                  setSection(SETTINGS_V4_INDEX.upgrades);
                }}
                scroll={scroll}
              />
            </Box>
            <ModalStatusStrip />
            {help && <SettingsHelp onClose={() => setHelp(false)} />}
          </Box>
        </ModalCockpitScope>
      </KeyLayerGate>
    </DesktopModalHostContext.Provider>
  );
}
