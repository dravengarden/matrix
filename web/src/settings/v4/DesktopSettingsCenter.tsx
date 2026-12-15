import { CardAccess, ResourceCards, resources } from "../ResourceCards";
import { useCardAccess } from "../../useCardAccess";
import {
  ComputerOutlined,
  DataUsageOutlined,
  ExtensionOutlined,
  KeyboardOutlined,
  MonitorHeartOutlined,
  NotificationsOutlined,
  PaletteOutlined,
  SearchRounded,
  SecurityOutlined,
  SystemUpdateAlt,
  SmartToyOutlined,
} from "@mui/icons-material";
import { Box, ButtonBase } from "@mui/material";
import FocusTrap from "@mui/material/Unstable_TrapFocus";
import {
  useContext,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type RefObject,
} from "react";
import {
  SETTINGS_V4_INDEX,
  SETTINGS_V4_SECTIONS,
  settingsV4SectionShortcutLabel,
  settingsV4Section,
  type ControlCenterTab,
} from "../../desktop/controlCenterTabs";
import { useProductAuth } from "../../auth/ProductAuthGate";
import { desktopScrollbarSx } from "../../desktop/desktopScrollbar";
import { ModalPane } from "../../desktop/modalCockpitViews";
import { freshModalEscape, modalLayerOwnsKeys } from "../../desktop/modalCockpit";
import { shortcutKey } from "../../desktop/commands/imeShortcut";
import {
  ModalCockpitScope,
  ModalStatusStrip,
  type ModalCockpitFocus,
} from "../../ui/workbench/Overlay";
import { CloseAction } from "../../ui/workbench/CloseAction";
import { Keycap, KeyLayerGate, Text, useUiTokens } from "../../ui/primitives";
import {
  DesktopModalHostContext,
  useDesktopFocusLayer,
} from "../../desktop/desktopLayerFocusStore";
import {
  UI_FONT_FAMILY,
  UI_ICON,
  UI_RADIUS,
  UI_TYPE,
  UI_WEIGHT,
  uiSize,
} from "../../ui/tokens/designTokens";
import type { SettingsProductFocus } from "../../appSettings";
import type { Mode } from "../../theme";
import type { ThemeAppearance } from "../../ui/themes/types";
import type { ProviderSettingsIntent } from "../../SettingsShell";
import { SettingsSearchScope } from "../DesktopSettingsPrimitives";
import { matchingSettingsRows, settingsOrder, useSettingsSearch } from "./settingsSearch";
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

function useSections() {
  const access = useContext(CardAccess);
  const order = settingsOrder(access?.mode === "ready");
  const label = (i: number) =>
    (access?.mode === "ready" ? resources.find((r) => r.index === i)?.label : undefined) ??
    SETTINGS_V4_SECTIONS[i] ??
    "Settings";
  return { order, label };
}
const sectionMeta = [
  { icon: PaletteOutlined, description: "Mode, themes, reading type, density and web updates" },
  { icon: KeyboardOutlined, description: "Vim, composer behavior and code review" },
  { icon: NotificationsOutlined, description: "System alerts, categories and in-app delivery" },
  { icon: SmartToyOutlined, description: "Skills, agent tools, context and review routing" },
  { icon: ExtensionOutlined, description: "Provider sign-in, releases and installations" },
  { icon: ComputerOutlined, description: "Inventory, rollout and default placement" },
  { icon: DataUsageOutlined, description: "Provider usage, quota windows and cache" },
  { icon: MonitorHeartOutlined, description: "Read-only performance, bugs, logs and Clio health" },
  {
    icon: SystemUpdateAlt,
    description: "Read-only fleet drift, Plugins, runtimes and rollout receipts",
  },
  {
    icon: SecurityOutlined,
    description: "Identity, session protection, devices and Service diagnostics",
  },
  {
    icon: ExtensionOutlined,
    description: "Skills, MCP Servers, Policy Profiles and Agent bindings",
  },
  { icon: SmartToyOutlined, description: "Definitions, revisions and approval state" },
] as const;

type CenterProps = {
  initialTab: ControlCenterTab;
  initialSection: SettingsProductFocus;
  themeMode: Mode;
  onSetThemeMode: (m: Mode) => void;
  onOpenThemePicker: (appearance: ThemeAppearance) => void;
  providerIntent?: ProviderSettingsIntent | undefined;
  onClose: () => void;
};

function SettingsHeader({
  search,
  query,
  setQuery,
  onClose,
}: {
  search: RefObject<HTMLInputElement | null>;
  query: string;
  setQuery: (value: string) => void;
  onClose: () => void;
}) {
  const tokens = useUiTokens();
  return (
    <Box
      sx={{
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: uiSize(12),
        px: uiSize(16),
        py: uiSize(10),
        borderBottom: `1px solid ${tokens.border.subtle}`,
        flexShrink: 0,
      }}
    >
      <Box sx={{ display: "flex", flexDirection: "column", minWidth: 0 }}>
        <Text role="title" as="h1" sx={{ m: 0 }}>
          Settings
        </Text>
        <Text role="micro" tone="muted" truncate>
          Changes apply immediately
        </Text>
      </Box>
      <Box sx={{ display: "flex", alignItems: "center", gap: uiSize(10), minWidth: 0 }}>
        <ModalPane
          pane="search"
          label="Search"
          entry="input"
          entryMode="input"
          onClick={() => search.current?.focus()}
          sx={{
            display: "flex",
            alignItems: "center",
            gap: uiSize(6),
            height: uiSize(26),
            width: uiSize(300),
            maxWidth: "40vw",
            minWidth: 0,
            px: uiSize(8),
            borderRadius: `${UI_RADIUS.control}px`,
            bgcolor: tokens.surface.subtle,
          }}
        >
          <SearchRounded sx={{ fontSize: UI_ICON.sm, color: tokens.text.muted, flexShrink: 0 }} />
          <Box
            component="input"
            ref={search}
            value={query}
            placeholder="Search settings"
            {...{ "aria-label": "Search settings" }}
            data-desktop-vim="off"
            onChange={(event: React.ChangeEvent<HTMLInputElement>) => setQuery(event.target.value)}
            sx={{
              flex: 1,
              minWidth: 0,
              border: 0,
              outline: "none",
              p: 0,
              bgcolor: "transparent",
              color: tokens.text.primary,
              fontFamily: UI_FONT_FAMILY.ui,
              fontSize: UI_TYPE.base,
              "&::placeholder": { color: tokens.text.muted, opacity: 1 },
            }}
          />
        </ModalPane>
        <CloseAction subject="settings" onClick={onClose} />
      </Box>
    </Box>
  );
}

function SectionNavigation({
  matches,
  query,
  section,
  setSection,
  localOwner,
}: {
  matches: number[];
  query: string;
  section: number;
  localOwner: boolean;
  setSection: (value: number) => void;
}) {
  const sections = useSections();
  const tokens = useUiTokens();
  return (
    <ModalPane
      pane="navigation"
      label="Navigation"
      initial
      entry="[aria-current='page']"
      component="nav"
      aria-label="Settings sections"
      sx={{
        display: "flex",
        flexDirection: "column",
        gap: "2px",
        width: uiSize(224),
        flexShrink: 0,
        p: uiSize(8),
        minHeight: 0,
        overflowY: "auto",
        bgcolor: tokens.surface.subtle,
        ...desktopScrollbarSx,
      }}
    >
      {sections.order.map((index) => {
        const label = sections.label(index);
        if (!matches.includes(index)) return null;
        const active = section === index;
        const Icon = sectionMeta[index]!.icon;
        return (
          <ButtonBase
            key={label}
            aria-label={label}
            title={label}
            aria-current={active ? "page" : undefined}
            data-settings-section={index + 1}
            data-modal-item
            onClick={() => setSection(index)}
            sx={{
              display: "flex",
              alignItems: "center",
              gap: uiSize(5),
              minHeight: uiSize(36),
              px: uiSize(6),
              py: uiSize(2),
              textAlign: "left",
              borderRadius: `${UI_RADIUS.inset}px`,
              justifyContent: "flex-start",
              bgcolor: active ? tokens.accent.softBg : "transparent",
              color: active ? tokens.accent.fg : tokens.text.secondary,
              "&:hover": { bgcolor: active ? tokens.accent.softBg : tokens.surface.hover },
            }}
          >
            <Icon sx={{ fontSize: UI_ICON.sm, flexShrink: 0 }} />
            <Text
              role="caption"
              weight={active ? UI_WEIGHT.strong : UI_WEIGHT.medium}
              sx={{ flex: 1, minWidth: 0, color: "inherit" }}
            >
              {label}
            </Text>
            <Text role="mono" tone="muted" tabular sx={{ fontSize: UI_TYPE.xs, flexShrink: 0 }}>
              {
                matchingSettingsRows(
                  index,
                  query,
                  localOwner,
                  undefined,
                  sections.order.includes(10),
                ).length
              }
            </Text>
            {index < 10 && <Keycap keys={settingsV4SectionShortcutLabel(index)} size="xs" />}
          </ButtonBase>
        );
      })}
      {matches.length === 0 && (
        <Text role="caption" tone="muted">
          No matching sections
        </Text>
      )}
    </ModalPane>
  );
}

function SectionHeader({
  section,
  breadcrumb,
  query,
  localOwner,
}: {
  section: number;
  breadcrumb: string;
  query: string;
  localOwner: boolean;
}) {
  const sections = useSections();
  const tokens = useUiTokens();
  return (
    <Box
      sx={{
        height: 42,
        position: "sticky",
        top: 0,
        zIndex: 3,
        display: "flex",
        alignItems: "center",
        gap: uiSize(10),
        px: uiSize(10),
        borderBottom: `1px solid ${tokens.border.subtle}`,
        bgcolor: tokens.surface.canvas,
      }}
    >
      <Text role="section" truncate>
        {sections.label(section)}
        {breadcrumb && ` › ${breadcrumb}`}
      </Text>
      <Text role="micro" tone="muted" truncate sx={{ flex: 1 }}>
        {query
          ? `${matchingSettingsRows(section, query, localOwner, undefined, sections.order.includes(10)).length} matches`
          : sectionMeta[section]?.description}
      </Text>
    </Box>
  );
}

function SettingsHelp({ onClose }: { onClose: () => void }) {
  const tokens = useUiTokens();
  const layerId = useId();
  useDesktopFocusLayer(
    {
      id: layerId,
      kind: "popup",
      label: "Settings keys",
      hints: [{ keys: "Esc", label: "Close" }],
    },
    true,
  );
  const rows = [
    ["1–9, 0", "Section"],
    ["[ ]", "Previous / next section"],
    ["/", "Search all settings"],
    ["n N", "Next / previous match"],
    ["J K", "Next / previous row"],
    ["H L", "Switch pane"],
    ["⌃H/J/K/L", "Switch pane"],
    ["← →", "Change value or group"],
    ["A–Z", "Jump to row or toggle group"],
    ["↵", "Activate"],
    ["u", "Reset row to default"],
    ["Esc", "Leave field, back, close"],
  ];
  return (
    <KeyLayerGate layerId={layerId} live>
      <Box
        data-desktop-focus-layer={layerId}
        sx={{
          position: "absolute",
          inset: 0,
          zIndex: 5,
          bgcolor: tokens.surface.scrim,
          display: "grid",
          placeItems: "center",
        }}
        onClick={onClose}
        onKeyDown={(event) => {
          if (!modalLayerOwnsKeys(layerId) || event.defaultPrevented || event.repeat) return;
          if (freshModalEscape(event.nativeEvent) || shortcutKey(event.nativeEvent) === "?") {
            event.preventDefault();
            event.stopPropagation();
            onClose();
          }
        }}
      >
        <FocusTrap open>
          <Box
            role="region"
            aria-label="Settings keys"
            tabIndex={-1}
            onClick={(event) => event.stopPropagation()}
            sx={{
              outline: "none",
              width: "min(100%, 440px)",
              maxHeight: "100%",
              overflow: "auto",
              p: uiSize(16),
              borderRadius: `${UI_RADIUS.panel}px`,
              bgcolor: tokens.surface.elevated,
              boxShadow: tokens.shadow.overlay,
              border: `1px solid ${tokens.border.strong}`,
            }}
          >
            <Box
              sx={{
                display: "flex",
                justifyContent: "space-between",
                alignItems: "center",
                mb: uiSize(10),
              }}
            >
              <Text role="section">Settings keys</Text>
              <CloseAction subject="settings keys" onClick={onClose} />
            </Box>
            {rows.map(([key, title]) => (
              <Box
                key={key}
                sx={{ display: "flex", alignItems: "center", gap: uiSize(8), mb: uiSize(5) }}
              >
                <Box sx={{ width: uiSize(70) }}>
                  <Keycap keys={key!} size="xs" />
                </Box>
                <Text role="caption" tone="secondary">
                  {title}
                </Text>
              </Box>
            ))}
          </Box>
        </FocusTrap>
      </Box>
    </KeyLayerGate>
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
        <Box key={section} sx={{ pt: uiSize(6), minWidth: 0 }}>
          <ResourceCards index={section} />
          <SettingsPanel {...props} section={section} onInspectUpgrades={onInspectUpgrades} />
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
  const sections = useSections();
  const tokens = useUiTokens();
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
            maxWidth: uiSize(
              section === SETTINGS_V4_INDEX.observability || section === SETTINGS_V4_INDEX.upgrades
                ? 1040
                : 760,
            ),
            mx: "auto",
            px: uiSize(18),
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
  const access = useCardAccess(true, me.user_id ?? me.account);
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
    order: useSections().order,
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
