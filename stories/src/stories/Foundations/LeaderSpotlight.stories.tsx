import React, { useEffect, useRef, useState } from "react";
import { Box } from "@mui/material";
import {
  ArticleOutlined,
  AutoAwesomeOutlined,
  DataUsageOutlined,
  FullscreenOutlined,
  HubOutlined,
  RefreshOutlined,
  SettingsOutlined,
  TuneOutlined,
} from "@mui/icons-material";
import preview from "../../../.construct/preview";
import {
  Action,
  ChromeAction,
  ChromeGroup,
  Keycap,
  LeaderSpotlightProvider,
  type LeaderSpotlightState,
  Text,
  UI_FONT_FAMILY,
  UI_RADIUS,
  UI_TYPE,
  uiSize,
  useUiTokens,
} from "@cowboy/web/ui";

/**
 * Leader spotlight (L67) design board: one realistic slice of the cockpit —
 * work-pane tabs, header actions, the run-config / usage chips, a content
 * paragraph, the approval dock and a Settings list with bare mnemonics —
 * shown at rest, armed (␣), narrowed (␣T, ␣A) and at the hit frame, plus a
 * live panel driven by real keys.
 */

function Tab({
  icon,
  label,
  slot,
  selected,
}: {
  icon: React.ReactNode;
  label: string;
  slot: string;
  selected?: boolean;
}): React.JSX.Element {
  const tokens = useUiTokens();
  return (
    <Box
      role="tab"
      aria-selected={selected}
      sx={{
        display: "inline-flex",
        alignItems: "center",
        gap: uiSize(6),
        height: uiSize(26),
        px: uiSize(8),
        borderRadius: `${String(UI_RADIUS.control)}px`,
        bgcolor: selected ? tokens.surface.panel : "transparent",
        border: `1px solid ${selected ? tokens.border.subtle : "transparent"}`,
        color: selected ? tokens.text.primary : tokens.text.secondary,
        fontFamily: UI_FONT_FAMILY.ui,
        fontSize: UI_TYPE.md,
        fontWeight: selected ? 640 : 520,
        "& svg": { fontSize: uiSize(13.5) },
      }}
    >
      {icon}
      {label}
      <Keycap keys={slot} size="xs" />
    </Box>
  );
}

function SettingRow({
  title,
  value,
  mnemonic,
}: {
  title: string;
  value: string;
  mnemonic: string;
}): React.JSX.Element {
  const tokens = useUiTokens();
  return (
    <Box
      data-ui-slot-target=""
      sx={{
        display: "grid",
        gridTemplateColumns: "minmax(0, 1fr) auto auto",
        alignItems: "center",
        columnGap: uiSize(10),
        px: uiSize(10),
        height: uiSize(30),
        borderRadius: `${String(UI_RADIUS.inset)}px`,
        borderBottom: `1px solid ${tokens.border.subtle}`,
      }}
    >
      <Text role="caption" weight={540}>
        {title}
      </Text>
      <Text role="caption" tone="muted">
        {value}
      </Text>
      <Keycap keys={mnemonic} size="xs" />
    </Box>
  );
}

function CockpitSlice(): React.JSX.Element {
  const tokens = useUiTokens();
  const noop = () => undefined;
  return (
    <Box
      sx={{
        display: "flex",
        flexDirection: "column",
        border: `1px solid ${tokens.border.subtle}`,
        borderRadius: `${String(UI_RADIUS.panel)}px`,
        bgcolor: tokens.surface.canvas,
        overflow: "hidden",
        minWidth: 0,
      }}
    >
      {/* Work-pane strip + header actions */}
      <Box
        sx={{
          display: "flex",
          alignItems: "center",
          gap: uiSize(4),
          px: uiSize(8),
          height: uiSize(36),
          bgcolor: tokens.surface.subtle,
          borderBottom: `1px solid ${tokens.border.subtle}`,
        }}
      >
        <Tab icon={<AutoAwesomeOutlined />} label="Main" slot="␣C" selected />
        <Tab icon={<HubOutlined />} label="Agents 7" slot="␣G" />
        <Tab icon={<ArticleOutlined />} label="Plan" slot="␣WP" />
        <Box sx={{ flex: 1 }} />
        <ChromeGroup label="Pane actions">
          <ChromeAction
            label="Reload runtime"
            icon={<RefreshOutlined fontSize="inherit" />}
            shortcut="␣TL"
            onClick={noop}
          />
          <ChromeAction
            label="Zoom pane"
            icon={<FullscreenOutlined fontSize="inherit" />}
            shortcut="␣WZ"
            onClick={noop}
          />
        </ChromeGroup>
      </Box>
      {/* Run config strip */}
      <Box
        sx={{ display: "flex", alignItems: "center", gap: uiSize(6), px: uiSize(8), py: uiSize(6) }}
      >
        <ChromeAction
          label="Run configuration"
          text="Full access · Neon 4 · High"
          icon={<TuneOutlined fontSize="inherit" />}
          shortcut="␣TR"
          onClick={noop}
        />
        <ChromeAction
          label="Usage"
          icon={<DataUsageOutlined fontSize="inherit" />}
          shortcut="␣TU"
          onClick={noop}
        />
        <ChromeAction
          label="Settings"
          icon={<SettingsOutlined fontSize="inherit" />}
          shortcut="␣,"
          onClick={noop}
        />
      </Box>
      {/* Content (never dims) */}
      <Box data-ui-content="" sx={{ px: uiSize(12), py: uiSize(8) }}>
        <Text role="body" tone="secondary">
          The codec change is scoped to the strict-policy branch. Legacy clients are unchanged when
          strict mode is off; the outbox suite is green apart from the 410 regression.
        </Text>
      </Box>
      {/* Approval dock */}
      <Box
        sx={{
          m: uiSize(8),
          p: uiSize(10),
          borderRadius: `${String(UI_RADIUS.panel)}px`,
          bgcolor: tokens.surface.elevated,
          border: `1px solid ${tokens.accent.softBorder}`,
          display: "flex",
          flexDirection: "column",
          gap: uiSize(8),
        }}
      >
        <Text role="caption" weight={640}>
          Main wants to run: nix develop -c cargo test -p cardea-worker
        </Text>
        <Box sx={{ display: "flex", gap: uiSize(6), flexWrap: "wrap" }}>
          <Action variant="primary" shortcut="␣AY" onClick={noop}>
            Allow once
          </Action>
          <Action variant="secondary" shortcut="␣AA" onClick={noop}>
            Allow for this session
          </Action>
          <Action variant="secondary" shortcut="␣AN" onClick={noop}>
            Decline
          </Action>
        </Box>
      </Box>
      {/* Settings rows with bare mnemonics */}
      <Box sx={{ px: uiSize(6), pb: uiSize(8) }}>
        <SettingRow title="Font size" value="65%" mnemonic="Z" />
        <SettingRow title="Reading font" value="Source Serif 4" mnemonic="F" />
      </Box>
    </Box>
  );
}

function Panel({
  title,
  caption,
  state,
  freezeHit,
}: {
  title: string;
  caption: string;
  state: LeaderSpotlightState;
  freezeHit?: boolean;
}): React.JSX.Element {
  return (
    <Box sx={{ display: "flex", flexDirection: "column", gap: uiSize(6), minWidth: 0 }}>
      <Box sx={{ display: "flex", alignItems: "baseline", gap: uiSize(8) }}>
        <Text role="section">{title}</Text>
        <Text role="caption" tone="muted">
          {caption}
        </Text>
      </Box>
      <Box
        sx={
          freezeHit
            ? // Hold the hit flash at its brightest frame for review.
              {
                "& *": {
                  animationPlayState: "paused !important",
                  animationDelay: "-30ms !important",
                },
              }
            : undefined
        }
      >
        <LeaderSpotlightProvider state={state}>
          <CockpitSlice />
        </LeaderSpotlightProvider>
      </Box>
    </Box>
  );
}

function LivePanel(): React.JSX.Element {
  const [state, setState] = useState<LeaderSpotlightState>({ armed: false, typed: "", hit: null });
  const ref = useRef<HTMLDivElement | null>(null);
  const slots = ["␣C", "␣G", "␣WP", "␣TL", "␣WZ", "␣TR", "␣TU", "␣,", "␣AY", "␣AA", "␣AN"];
  useEffect(() => {
    const el = ref.current;
    if (!el) return undefined;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") return setState({ armed: false, typed: "", hit: null });
      if (e.key === " ") {
        e.preventDefault();
        return setState({ armed: true, typed: "", hit: null });
      }
      setState((s) => {
        if (!s.armed || e.key.length !== 1) return s;
        const typed = s.typed + e.key.toUpperCase();
        const exact = slots.find((slot) => slot.slice(1).toUpperCase() === typed);
        if (exact) {
          window.setTimeout(
            () => setState((cur) => (cur.hit === exact ? { ...cur, hit: null } : cur)),
            260,
          );
          return { armed: false, typed: "", hit: exact };
        }
        return slots.some((slot) => slot.slice(1).toUpperCase().startsWith(typed))
          ? { armed: true, typed, hit: null }
          : { armed: false, typed: "", hit: null };
      });
    };
    el.addEventListener("keydown", onKey);
    return () => el.removeEventListener("keydown", onKey);
  }, []);
  return (
    <Box
      ref={ref}
      tabIndex={0}
      sx={{ outline: "none", display: "flex", flexDirection: "column", gap: uiSize(6) }}
    >
      <Box sx={{ display: "flex", alignItems: "baseline", gap: uiSize(8) }}>
        <Text role="section">Live</Text>
        <Text role="caption" tone="muted">
          Click here, then press Space, a group letter (T, W, A) and a key; Esc resets
        </Text>
      </Box>
      <LeaderSpotlightProvider state={state}>
        <CockpitSlice />
      </LeaderSpotlightProvider>
    </Box>
  );
}

function LeaderSpotlightBoard(): React.JSX.Element {
  const tokens = useUiTokens();
  return (
    <Box
      sx={{
        p: uiSize(20),
        display: "grid",
        gridTemplateColumns: "repeat(auto-fill, minmax(420px, 1fr))",
        gap: uiSize(20),
        bgcolor: tokens.surface.canvas,
        minHeight: "100vh",
        boxSizing: "border-box",
      }}
    >
      <Panel
        title="Rest"
        caption="keycaps at rest"
        state={{ armed: false, typed: "", hit: null }}
      />
      <Panel
        title="Armed"
        caption="␣ — every reachable control lights"
        state={{ armed: true, typed: "", hit: null }}
      />
      <Panel
        title="Narrowed"
        caption="␣T — only the T group stays lit"
        state={{ armed: true, typed: "T", hit: null }}
      />
      <Panel
        title="Answer"
        caption="␣A — the dock's choices light"
        state={{ armed: true, typed: "A", hit: null }}
      />
      <Panel
        title="Hit"
        caption="␣TR ran — brightest frame of the flash"
        state={{ armed: false, typed: "", hit: "␣TR" }}
        freezeHit
      />
      <LivePanel />
    </Box>
  );
}

const meta = preview.meta({
  title: "Foundations/Leader Spotlight",
  component: LeaderSpotlightBoard,
});

export default meta;

export const Overview = meta.story({ name: "Overview" });
