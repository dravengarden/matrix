import { heldMark, heldSection } from "../../service/serviceFunctions";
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
  SmartToyOutlined,
  SystemUpdateAlt,
} from "@mui/icons-material";
import { Box, ButtonBase } from "@mui/material";
import FocusTrap from "@mui/material/Unstable_TrapFocus";
import { useContext, useId, type RefObject } from "react";
import { CardAccess, resources } from "../ResourceCards";
import {
  SETTINGS_V4_SECTIONS,
  settingsV4SectionShortcutLabel,
} from "../../desktop/controlCenterTabs";
import { desktopScrollbarSx } from "../../desktop/desktopScrollbar";
import { ModalPane } from "../../desktop/modalCockpitViews";
import { freshModalEscape, modalLayerOwnsKeys } from "../../desktop/modalCockpit";
import { shortcutKey } from "../../desktop/commands/imeShortcut";
import { CloseAction } from "../../ui/workbench/CloseAction";
import { Keycap, KeyLayerGate, Text, useUiTokens } from "../../ui/primitives";
import { useDesktopFocusLayer } from "../../desktop/desktopLayerFocusStore";
import {
  UI_FONT_FAMILY,
  UI_ICON,
  UI_RADIUS,
  UI_TYPE,
  UI_WEIGHT,
  uiSize,
} from "../../ui/tokens/designTokens";
import { matchingSettingsRows, settingsOrder } from "./settingsSearch";

export function useSettingsSections() {
  const access = useContext(CardAccess);
  const order = settingsOrder(access?.mode === "ready");
  const label = (i: number) =>
    (access?.mode === "ready" ? resources.find((r) => r.index === i)?.label : undefined) ??
    SETTINGS_V4_SECTIONS[i] ??
    "Settings";
  return { order, label };
}

export const SETTINGS_SECTION_META = [
  { icon: PaletteOutlined, description: "Mode, themes, reading type, density and web updates" },
  { icon: KeyboardOutlined, description: "Vim, composer behavior and code review" },
  { icon: NotificationsOutlined, description: "System alerts, categories and in-app delivery" },
  { icon: SmartToyOutlined, description: "Agents, routes, tools, context and review routing" },
  { icon: ExtensionOutlined, description: "Accounts, sign-in, model supply and releases" },
  { icon: ComputerOutlined, description: "Inventory, workspaces, rollout and placement" },
  { icon: DataUsageOutlined, description: "Provider usage, quota windows, Status Bar and cache" },
  { icon: MonitorHeartOutlined, description: "Read-only performance, bugs, logs and storage health" },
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

export function SettingsHeader({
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
        py: uiSize(9),
        borderBottom: `1px solid ${tokens.border.subtle}`,
        flexShrink: 0,
      }}
    >
      <Box sx={{ display: "flex", alignItems: "baseline", gap: uiSize(10), minWidth: 0 }}>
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
            width: uiSize(320),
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

export function SectionNavigation({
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
  const sections = useSettingsSections();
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
        width: uiSize(244),
        flexShrink: 0,
        p: uiSize(6),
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
        const Icon = SETTINGS_SECTION_META[index]!.icon;
        return (
          <ButtonBase
            key={label}
            aria-label={label}
            title={heldSection(index) ? undefined : label}
            aria-current={active ? "page" : undefined}
            data-settings-section={index + 1}
            data-modal-item
            {...heldMark(heldSection(index))}
            onClick={() => setSection(index)}
            sx={{
              display: "flex",
              alignItems: "center",
              gap: uiSize(6),
              minHeight: uiSize(32),
              px: uiSize(7),
              py: uiSize(2),
              textAlign: "left",
              borderRadius: `${UI_RADIUS.inset}px`,
              justifyContent: "flex-start",
              bgcolor: active ? tokens.accent.softBg : "transparent",
              boxShadow: active ? `inset 0 0 0 1px ${tokens.accent.softBorder}` : "none",
              color: active ? tokens.accent.fg : tokens.text.secondary,
              "&:hover": { bgcolor: active ? tokens.accent.softBg : tokens.surface.hover },
            }}
          >
            <Icon sx={{ fontSize: UI_ICON.sm, flexShrink: 0 }} />
            <Text
              role="caption"
              truncate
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
        <Text role="caption" tone="muted" sx={{ px: uiSize(8), py: uiSize(6) }}>
          No matching sections
        </Text>
      )}
    </ModalPane>
  );
}

export function SectionHeader({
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
  const sections = useSettingsSections();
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
          : SETTINGS_SECTION_META[section]?.description}
      </Text>
    </Box>
  );
}

export function SettingsHelp({ onClose }: { onClose: () => void }) {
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
