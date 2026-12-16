import React, { useState } from "react";
import { Box, ButtonBase, useTheme } from "@mui/material";
import preview from "../../../.storybook/preview";
import { appearancePalette, colorContrast } from "@cowboy/web/appearanceThemes";
import { getFontPreset } from "@cowboy/web/fonts";
import { useReadingSettings } from "@cowboy/web/readingSettings";
import {
  CURATED_ACCENT_THEMES,
  DEFAULT_ACCENT_THEME_ID,
  Divider,
  FocusFrame,
  Keycap,
  Stack,
  StatusBadge,
  StatusDot,
  Surface,
  Text,
  UI_FONT_FAMILY,
  UI_RADIUS,
  resolveMatrixUiTokens,
  useUiTokens,
} from "@cowboy/web/ui";

function DesignTokensBoard() {
  const theme = useTheme();
  const tokens = useUiTokens();
  const isDark = theme.palette.mode === "dark";
  const reading = useReadingSettings();
  const activeFont = getFontPreset(reading.fontVariant);
  const [previewId, setPreviewId] = useState<string>(DEFAULT_ACCENT_THEME_ID);

  const selectedMeta =
    CURATED_ACCENT_THEMES.find((t) => t.id === previewId) ?? CURATED_ACCENT_THEMES[0]!;
  const previewPalette = appearancePalette(selectedMeta.id, isDark);
  const previewTokens = resolveMatrixUiTokens({
    mode: previewPalette.mode,
    canvas: previewPalette.background.default,
    paper: previewPalette.background.paper,
    primary: previewPalette.primary.main,
    secondary: previewPalette.secondary.main,
    primaryContrastText: previewPalette.primary.contrastText,
    textPrimary: previewPalette.text.primary,
    textSecondary: previewPalette.text.secondary,
  });

  const radiusEntries = [
    ["flush", UI_RADIUS.flush, "Panes, dividers, KV rows"],
    ["tail", UI_RADIUS.tail, "Micro tags, bubble tail"],
    ["inset", UI_RADIUS.inset, "Keycaps, tabs, badges, list rows"],
    ["control", UI_RADIUS.control, "Buttons, inputs, cards, dock tiles"],
    ["panel", UI_RADIUS.panel, "Raised cards, Decision, desktop modals"],
    ["bubble", UI_RADIUS.bubble, "Message bubbles, mobile composer"],
    ["sheet", UI_RADIUS.sheet, "Mobile sheets & confirm cards (max)"],
  ] as const;

  return (
    <Box
      sx={{
        p: { xs: "16px", md: "26px" },
        pt: "calc(var(--apple-safe-area-top, 0px) + 18px)",
        pb: "calc(var(--apple-safe-area-bottom, 0px) + 28px)",
        maxWidth: "1080px",
        mx: "auto",
        display: "flex",
        flexDirection: "column",
        gap: "18px",
      }}
    >
      <Stack gap="xs">
        <Stack direction="row" gap="xs" align="center" wrap>
          <StatusBadge label="Tight Precision Radii · 0–12px" tone="accent" mono />
          <StatusBadge label="12 Curated Accent Themes" tone="neutral" />
          <StatusBadge label={`Mode: ${theme.palette.mode}`} tone="info" mono />
        </Stack>
        <Text role="title" sx={{ fontSize: "1.3rem" }}>
          Matrix Design Tokens, Radii &amp; Multi-Accent Colorways
        </Text>
        <Text role="body" tone="secondary">
          Crisp instrument radii (no oversized bubbly corners), invariant semantic status colors,
          and 12 community-benchmarked accent palettes defaulting to <strong>Lilac Flow</strong>.
          Click any theme below for an instant live preview or switch the global{" "}
          <strong>Theme</strong> toolbar above.
        </Text>
      </Stack>

      {/* 1. Live Matrix Reading Settings */}
      <Surface variant="panel" radius="panel" padding="md">
        <Stack gap="sm">
          <Text role="overline" tone="muted">
            Live Reading Settings (Toolbar Controls · Defaults: 65% · Source Serif 4 · 8px · LH 1.6)
          </Text>
          <Stack direction="row" gap="xs" wrap>
            <StatusBadge label={`Font Scale: ${String(Math.round(reading.fontScale * 100))}%`} tone="accent" mono />
            <StatusBadge label={`Reading Font: ${activeFont.label}`} tone="neutral" />
            <StatusBadge label={`Side Padding: ${String(reading.padding)}px`} tone="neutral" mono />
            <StatusBadge label={`Line Height: ${String(reading.lineHeight)}`} tone="neutral" mono />
          </Stack>
          <Box
            sx={{
              py: "10px",
              px: `${String(reading.padding)}px`,
              borderRadius: `${String(UI_RADIUS.control)}px`,
              border: `1px dashed ${tokens.border.strong}`,
              bgcolor: tokens.surface.subtle,
              fontFamily: "var(--matrix-reading-font, var(--cowboy-reading-font, inherit))",
              lineHeight: "var(--matrix-reading-line-height, var(--cowboy-reading-line-height, 1.6))",
              fontSize: "1rem",
              color: tokens.text.primary,
            }}
          >
            Matrix uses <strong>{activeFont.label}</strong> at{" "}
            <strong>{String(Math.round(reading.fontScale * 100))}%</strong> root scale with{" "}
            <strong>{String(reading.padding)}px</strong> side gutter and{" "}
            <strong>{String(reading.lineHeight)}</strong> line height — 中英文混排阅读体验与生产环境完全一致。
          </Box>
        </Stack>
      </Surface>

      {/* 2. Restrained Precision Radius Scale + Surfaces */}
      <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", md: "1fr 1fr" }, gap: "16px" }}>
        <Surface variant="panel" radius="panel" padding="md">
          <Stack gap="sm">
            <Text role="overline" tone="muted">
              Precision Radius Scale (Restrained 0px → 12px · No Big Bubbly Corners)
            </Text>
            <Box sx={{ display: "grid", gridTemplateColumns: "repeat(auto-fit, minmax(128px, 1fr))", gap: "8px" }}>
              {radiusEntries.map(([name, px, usage]) => (
                <Box
                  key={name}
                  sx={{
                    p: "8px 10px",
                    borderRadius: `${String(px)}px`,
                    bgcolor: tokens.surface.subtle,
                    border: `1px solid ${tokens.border.strong}`,
                    display: "flex",
                    flexDirection: "column",
                    gap: "2px",
                  }}
                >
                  <Stack direction="row" justify="space-between" align="center">
                    <Text role="caption" weight={650}>{name}</Text>
                    <Text role="mono" tone="accent" sx={{ fontSize: "0.7rem" }}>{`${String(px)}px`}</Text>
                  </Stack>
                  <Text role="micro" tone="muted">{usage}</Text>
                </Box>
              ))}
            </Box>
          </Stack>
        </Surface>

        <Surface variant="panel" radius="panel" padding="md">
          <Stack gap="sm">
            <Text role="overline" tone="muted">
              Active Surfaces, Semantic Statuses &amp; Focus Frame
            </Text>
            <Box sx={{ display: "grid", gridTemplateColumns: "repeat(2, minmax(0, 1fr))", gap: "8px" }}>
              {[
                { name: "surface.canvas", value: tokens.surface.canvas },
                { name: "surface.subtle", value: tokens.surface.subtle },
                { name: "surface.panel", value: tokens.surface.panel },
                { name: "surface.elevated", value: tokens.surface.elevated },
              ].map((swatch) => (
                <Box
                  key={swatch.name}
                  sx={{
                    p: "8px",
                    borderRadius: `${String(UI_RADIUS.control)}px`,
                    border: `1px solid ${tokens.border.subtle}`,
                    bgcolor: tokens.surface.canvas,
                    display: "flex",
                    alignItems: "center",
                    gap: "8px",
                  }}
                >
                  <Box
                    sx={{
                      width: "24px",
                      height: "24px",
                      borderRadius: `${String(UI_RADIUS.inset)}px`,
                      bgcolor: swatch.value,
                      border: `1px solid ${tokens.border.strong}`,
                      flexShrink: 0,
                    }}
                  />
                  <Box sx={{ minWidth: 0 }}>
                    <Text role="micro" weight={640} as="div" truncate>{swatch.name}</Text>
                    <Text role="mono" tone="muted" sx={{ fontSize: "0.68rem" }}>{swatch.value}</Text>
                  </Box>
                </Box>
              ))}
            </Box>
            <Stack direction="row" gap="xs" wrap>
              <StatusBadge label="error — Broken / action needed" tone="error" dot />
              <StatusBadge label="warning — Caution" tone="warning" dot />
              <StatusBadge label="success — Healthy" tone="success" dot />
              <StatusBadge label="info — Notice" tone="info" dot />
            </Stack>
            <FocusFrame focused tinted radius="control" sx={{ p: "10px 12px" }}>
              <Text role="caption" weight={640} as="div">
                Desktop FocusFrame (`border.focus` + subtle `accent.focusFill`)
              </Text>
              <Text role="micro" tone="secondary">
                Crisp 6px radius · opaque color-mix perimeter · zero layout shift.
              </Text>
            </FocusFrame>
          </Stack>
        </Surface>
      </Box>

      {/* 3. Interactive 12-Theme Community Colorway Explorer */}
      <Surface variant="panel" radius="panel" padding="md">
        <Stack gap="md">
          <Stack direction="row" justify="space-between" align="center" wrap>
            <Box>
              <Text role="overline" tone="muted" as="div">
                12 Curated Accent Themes ({isDark ? "Dark" : "Light"} Mode · Click Any Swatch to Preview Live)
              </Text>
              <Text role="caption" tone="secondary">
                All 12 map to real Curlseal IDs with WCAG ≥ 4.6:1 contrast; neutral chrome and
                status colors stay identical across themes.
              </Text>
            </Box>
            <StatusBadge
              label={`Previewing: ${selectedMeta.name}${selectedMeta.isDefault ? " (Default)" : ""}`}
              tone="accent"
              mono
            />
          </Stack>

          {/* Live mini-cockpit preview rendered with the clicked theme's resolved tokens */}
          <Box
            data-ui-theme-preview={selectedMeta.id}
            sx={{
              p: "12px",
              borderRadius: `${String(UI_RADIUS.panel)}px`,
              bgcolor: previewTokens.surface.canvas,
              border: `1px solid ${previewTokens.border.focus}`,
              boxShadow: `inset 0 0 8px 0 ${previewTokens.accent.focusHalo}`,
              display: "flex",
              flexDirection: "column",
              gap: "10px",
            }}
          >
            <Stack direction="row" justify="space-between" align="center" wrap>
              <Stack direction="row" gap="xs" align="center" wrap>
                <Box
                  component="span"
                  sx={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: "6px",
                    height: "26px",
                    px: "9px",
                    borderRadius: `${String(UI_RADIUS.inset)}px`,
                    bgcolor:
                      previewTokens.mode === "dark"
                        ? `color-mix(in srgb, ${previewTokens.accent.main} 12%, ${previewTokens.surface.elevated})`
                        : `color-mix(in srgb, ${previewTokens.accent.main} 8%, ${previewTokens.surface.elevated})`,
                    border: `1px solid ${previewTokens.accent.softBorder}`,
                    color: previewTokens.text.primary,
                    fontSize: "0.78rem",
                    fontWeight: 640,
                  }}
                >
                  <StatusDot tone="success" size={6} />
                  <span>Plan · decision.md</span>
                  <Box
                    component="span"
                    sx={{
                      px: "4px",
                      borderRadius: `${String(UI_RADIUS.tail)}px`,
                      bgcolor: previewTokens.accent.softBg,
                      border: `1px solid ${previewTokens.accent.softBorder}`,
                      color: previewTokens.accent.main,
                      fontFamily: UI_FONT_FAMILY.mono,
                      fontSize: "0.64rem",
                      fontWeight: 700,
                    }}
                  >
                    3
                  </Box>
                </Box>
                <Box
                  component="span"
                  sx={{
                    display: "inline-flex",
                    alignItems: "center",
                    height: "26px",
                    px: "8px",
                    color: previewTokens.text.secondary,
                    fontSize: "0.78rem",
                  }}
                >
                  Conversation
                </Box>
                <Box
                  component="span"
                  sx={{
                    display: "inline-flex",
                    alignItems: "center",
                    height: "26px",
                    px: "8px",
                    color: previewTokens.text.secondary,
                    fontSize: "0.78rem",
                  }}
                >
                  Review
                </Box>
              </Stack>

              <Stack direction="row" gap="xs" align="center">
                <Box
                  component="span"
                  sx={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: "6px",
                    height: "28px",
                    px: "10px",
                    borderRadius: `${String(UI_RADIUS.control)}px`,
                    bgcolor: previewTokens.accent.softBg,
                    border: `1px solid ${previewTokens.accent.softBorder}`,
                    color: previewTokens.accent.main,
                    fontSize: "0.76rem",
                    fontWeight: 620,
                  }}
                >
                  <span>Focus Pane</span>
                  <Keycap keys="␣P" size="xs" />
                </Box>
                <Box
                  component="span"
                  sx={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: "6px",
                    height: "28px",
                    px: "11px",
                    borderRadius: `${String(UI_RADIUS.control)}px`,
                    bgcolor: previewTokens.accent.main,
                    color: previewTokens.accent.contrastText,
                    fontSize: "0.76rem",
                    fontWeight: 660,
                  }}
                >
                  <span>Send to Main</span>
                  <Box
                    component="kbd"
                    sx={{
                      px: "4px",
                      py: "1px",
                      borderRadius: `${String(UI_RADIUS.tail)}px`,
                      fontFamily: UI_FONT_FAMILY.mono,
                      fontSize: "0.62rem",
                      fontWeight: 700,
                      bgcolor: isDark ? "rgba(14,14,19,0.16)" : "rgba(255,255,255,0.22)",
                      border: `1px solid ${isDark ? "rgba(14,14,19,0.28)" : "rgba(255,255,255,0.36)"}`,
                    }}
                  >
                    ⌘↵
                  </Box>
                </Box>
              </Stack>
            </Stack>

            <Divider />

            <Stack direction="row" justify="space-between" align="center" wrap>
              <Text role="caption" tone="secondary">
                <strong>{selectedMeta.name}</strong> · {selectedMeta.reference}
              </Text>
              <Text role="mono" tone="muted" sx={{ fontSize: "0.7rem" }}>
                {`${selectedMeta.id} · primary ${previewPalette.primary.main} (${colorContrast(previewPalette.primary.main, previewPalette.background.paper).toFixed(1)}:1) · secondary ${previewPalette.secondary.main}`}
              </Text>
            </Stack>
          </Box>

          {/* 12 clickable theme cards */}
          <Box
            sx={{
              display: "grid",
              gridTemplateColumns: "repeat(auto-fit, minmax(235px, 1fr))",
              gap: "8px",
            }}
          >
            {CURATED_ACCENT_THEMES.map((item) => {
              const pal = appearancePalette(item.id, isDark);
              const selected = item.id === selectedMeta.id;
              return (
                <ButtonBase
                  key={item.id}
                  data-ui-theme-swatch={item.id}
                  aria-pressed={selected}
                  onClick={() => setPreviewId(item.id)}
                  sx={{
                    p: "10px 12px",
                    borderRadius: `${String(UI_RADIUS.control)}px`,
                    bgcolor: selected ? tokens.surface.elevated : tokens.surface.subtle,
                    border: `1px solid ${selected ? pal.primary.main : tokens.border.subtle}`,
                    boxShadow: selected ? `0 0 0 1px ${pal.primary.main}33` : "none",
                    display: "flex",
                    flexDirection: "column",
                    alignItems: "stretch",
                    gap: "5px",
                    textAlign: "left",
                    "&:hover": { borderColor: pal.primary.main, bgcolor: tokens.surface.elevated },
                  }}
                >
                  <Stack direction="row" justify="space-between" align="center">
                    <Stack direction="row" gap="xs" align="center">
                      <Text role="caption" weight={660}>
                        {item.name}
                      </Text>
                      {item.isDefault ? (
                        <StatusBadge label="Default" tone="accent" size="xs" />
                      ) : null}
                    </Stack>
                    <Stack direction="row" gap="xs">
                      <Box
                        sx={{
                          width: "16px",
                          height: "16px",
                          borderRadius: `${String(UI_RADIUS.inset)}px`,
                          bgcolor: pal.primary.main,
                          border: `1px solid ${tokens.border.strong}`,
                        }}
                      />
                      <Box
                        sx={{
                          width: "16px",
                          height: "16px",
                          borderRadius: `${String(UI_RADIUS.inset)}px`,
                          bgcolor: pal.secondary.main,
                          border: `1px solid ${tokens.border.strong}`,
                        }}
                      />
                    </Stack>
                  </Stack>
                  <Text role="micro" tone="muted" truncate>
                    {item.reference}
                  </Text>
                  <Text role="mono" tone="muted" sx={{ fontSize: "0.66rem" }}>
                    {`${item.id} · ${pal.primary.main}`}
                  </Text>
                </ButtonBase>
              );
            })}
          </Box>
        </Stack>
      </Surface>
    </Box>
  );
}

const meta = preview.meta({
  title: "Foundations/Design Tokens",
  component: DesignTokensBoard,
  parameters: {
    layout: "fullscreen",
    appleDevice: {
      defaults: { device: "desktop", appearance: "dark" },
    },
  },
});

export default meta;

export const Overview = meta.story({
  name: "Overview",
});
