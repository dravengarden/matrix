import {
  ContrastOutlined,
  DarkModeOutlined,
  FontDownloadOutlined,
  FormatIndentIncreaseOutlined,
  FormatSizeOutlined,
  KeyboardOutlined,
  LightModeOutlined,
  SystemUpdateAltOutlined,
  TimerOutlined,
} from "@mui/icons-material";
import { Box, ButtonBase, Stack } from "@mui/material";
import { useEffect, useState } from "react";
import {
  setClientUpdateDelay,
  setClientUpdateMode,
  useClientUpdateSettings,
} from "../../clientUpdatePreferences";
import { DEFAULT_FONT_ID, FONT_PRESETS, getFontPreset } from "../../fonts";
import {
  FONT_SCALE_DEFAULT,
  FONT_SCALE_PRESETS,
  PADDING_DEFAULT,
  PADDING_PRESETS,
  setFontScale,
  setFontVariant,
  setPadding,
  useReadingSettings,
} from "../../readingSettings";
import { useReviewSettings, updateReviewSettings } from "../../review/reviewSettings";
import { DEFAULT_REVIEW_SETTINGS, REVIEW_CODE_FONT_SIZES } from "../../review/reviewSettingsModel";
import { setThemeForAppearance, useThemeSettings } from "../../ui/themes/runtime";
import { defaultThemeId, themeForAppearance } from "../../ui/themes/registry";
import type { ThemeAppearance } from "../../ui/themes/types";
import type { Mode } from "../../theme";
import {
  OpensChevron,
  Text,
  useUiTokens,
} from "../../ui/primitives";
import {
  UI_FONT_FAMILY,
  UI_RADIUS,
  UI_TYPE,
  uiSize,
} from "../../ui/tokens/designTokens";
import {
  DesktopSettingsChoice,
  DesktopSettingsRow,
  useSettingsRowVisible,
} from "../DesktopSettingsPrimitives";
import { SettingsSelect } from "../SettingsSelect";
export { SettingsSelect };
import { SettingsGroup } from "./SettingsCard";
import {
  LEADER_PANEL_PLACEMENTS,
  setLeaderPanelPlacement,
  useLeaderPanelPlacement,
} from "./leaderPanelPlacement";
import { ThemeSwatches } from "./ThemePicker";

export function Choices<T extends string | number>({
  values,
  value,
  change,
  label = String,
  disabled = false,
}: {
  values: readonly T[];
  value: T;
  change: (v: T) => void;
  label?: (v: T) => string;
  disabled?: boolean;
}) {
  const tokens = useUiTokens();
  return (
    <Box
      role="group"
      data-settings-segments
      sx={{
        display: "inline-flex",
        flexWrap: "wrap",
        alignItems: "center",
        gap: "2px",
        p: "2px",
        borderRadius: `${UI_RADIUS.control}px`,
        bgcolor: tokens.surface.canvas,
        border: `1px solid ${tokens.border.subtle}`,
      }}
    >
      {values.map((v) => (
        <DesktopSettingsChoice
          key={v}
          active={v === value}
          onClick={() => change(v)}
          ariaLabel={label(v)}
          disabled={disabled}
        >
          {label(v)}
        </DesktopSettingsChoice>
      ))}
    </Box>
  );
}

const capitalized = (value: string) => value.charAt(0).toUpperCase() + value.slice(1);
const pixels = (value: number) => `${value} px`;
const percent = (value: number) => `${Math.round(value * 100)}%`;

function ThemeRows({
  themeMode,
  onSetThemeMode,
  onOpenThemePicker,
}: {
  themeMode: Mode;
  onSetThemeMode: (mode: Mode) => void;
  onOpenThemePicker: (appearance: ThemeAppearance) => void;
}) {
  const tokens = useUiTokens();
  const theme = useThemeSettings();
  return (
    <SettingsGroup title="Appearance" shortcuts="tbc">
      <DesktopSettingsRow
        shortcut="T"
        label="Mode"
        description="Follow the system or pin dark or light"
        icon={<ContrastOutlined />}
        onReset={() => onSetThemeMode("system")}
        modified={themeMode !== "system"}
      >
        <Choices
          values={["system", "dark", "light"] as const}
          value={themeMode}
          change={onSetThemeMode}
          label={capitalized}
        />
      </DesktopSettingsRow>
      {(["dark", "light"] as const).map((group) => {
        const selected = themeForAppearance(
          group,
          group === "dark" ? theme.darkThemeId : theme.lightThemeId,
        );
        return (
          <DesktopSettingsRow
            key={group}
            shortcut={group === "dark" ? "B" : "C"}
            label={group === "dark" ? "Dark theme" : "Light theme"}
            description="Preview and select a palette"
            icon={group === "dark" ? <DarkModeOutlined /> : <LightModeOutlined />}
            modified={selected.id !== defaultThemeId(group)}
            onReset={() => setThemeForAppearance(group, defaultThemeId(group))}
          >
            <ButtonBase
              data-settings-choice
              aria-label={`Choose ${group} theme: ${selected.name}`}
              onClick={() => onOpenThemePicker(group)}
              sx={{
                display: "inline-flex",
                alignItems: "center",
                gap: uiSize(6),
                maxWidth: "100%",
                minHeight: uiSize(24),
                px: uiSize(6),
                borderRadius: `${UI_RADIUS.control}px`,
                bgcolor: tokens.surface.panel,
                border: `1px solid ${tokens.border.subtle}`,
                "&:hover": { borderColor: tokens.border.strong },
                "&.Mui-focusVisible": { boxShadow: `inset 0 0 0 1px ${tokens.border.focusItem}` },
              }}
            >
              <ThemeSwatches theme={selected} />
              <Text role="chip" truncate>
                {selected.name}
              </Text>
              <OpensChevron />
            </ButtonBase>
          </DesktopSettingsRow>
        );
      })}
    </SettingsGroup>
  );
}

function ReadingRows() {
  const tokens = useUiTokens();
  const reading = useReadingSettings();
  const review = useReviewSettings();
  const fontVisible = useSettingsRowVisible("F");
  return (
    <SettingsGroup title="Reading & density" shortcuts="fzsp">
      <DesktopSettingsRow
        shortcut="F"
        label="Reading font"
        description="Typeface used for transcript prose"
        icon={<FontDownloadOutlined />}
        onReset={() => setFontVariant(DEFAULT_FONT_ID)}
        modified={reading.fontVariant !== DEFAULT_FONT_ID}
      >
        <SettingsSelect
          name="Reading font"
          values={FONT_PRESETS.map((p) => p.id)}
          value={reading.fontVariant}
          change={setFontVariant}
          label={(id) => getFontPreset(id).label}
        />
      </DesktopSettingsRow>
      {fontVisible && (
        <Box
          sx={{
            ml: uiSize(32),
            mr: uiSize(10),
            px: uiSize(9),
            py: uiSize(7),
            bgcolor: tokens.surface.subtle,
            borderRadius: `${UI_RADIUS.control}px`,
          }}
        >
          <Text role="micro" tone="muted" as="div">
            Live preview
          </Text>
          <Box
            sx={{
              fontFamily: getFontPreset(reading.fontVariant).stack,
              fontSize: UI_TYPE.lg,
              lineHeight: reading.lineHeight,
              px: `${reading.padding}px`,
              overflowWrap: "anywhere",
            }}
          >
            Make the common path fast. 阅读输出时，密度、节奏和字形会立即反映在这里。
          </Box>
        </Box>
      )}
      <DesktopSettingsRow
        shortcut="Z"
        label="Font scale"
        description="Scale application text and chrome"
        icon={<FormatSizeOutlined />}
        onReset={() => setFontScale(FONT_SCALE_DEFAULT)}
        modified={reading.fontScale !== FONT_SCALE_DEFAULT}
      >
        <SettingsSelect
          name="Font scale"
          values={FONT_SCALE_PRESETS}
          value={reading.fontScale}
          change={setFontScale}
          label={percent}
        />
      </DesktopSettingsRow>
      <DesktopSettingsRow
        shortcut="S"
        label="Code font size"
        description="Code and diff text"
        icon={<FormatSizeOutlined />}
        onReset={() => updateReviewSettings({ codeFontSize: DEFAULT_REVIEW_SETTINGS.codeFontSize })}
        modified={review.codeFontSize !== DEFAULT_REVIEW_SETTINGS.codeFontSize}
      >
        <SettingsSelect
          name="Code font size"
          values={REVIEW_CODE_FONT_SIZES}
          value={review.codeFontSize}
          change={(codeFontSize) => updateReviewSettings({ codeFontSize })}
          label={pixels}
        />
      </DesktopSettingsRow>
      <DesktopSettingsRow
        shortcut="P"
        label="Padding"
        description="Transcript and composer side gutter"
        icon={<FormatIndentIncreaseOutlined />}
        onReset={() => setPadding(PADDING_DEFAULT)}
        modified={reading.padding !== PADDING_DEFAULT}
      >
        <SettingsSelect
          name="Padding"
          values={PADDING_PRESETS}
          value={reading.padding}
          change={setPadding}
          label={pixels}
        />
      </DesktopSettingsRow>
    </SettingsGroup>
  );
}

function WebUpdateRows() {
  const tokens = useUiTokens();
  const settings = useClientUpdateSettings();
  const [delayInput, setDelayInput] = useState(String(settings.countdownSecs));
  useEffect(() => setDelayInput(String(settings.countdownSecs)), [settings.countdownSecs]);
  return (
    <>
      <DesktopSettingsRow
        shortcut="W"
        label="Apply web updates"
        description="Downloads run in the background in either mode"
        icon={<SystemUpdateAltOutlined />}
        onReset={() => setClientUpdateMode("automatic")}
        modified={settings.mode !== "automatic"}
      >
        <Choices
          values={["automatic", "manual"] as const}
          value={settings.mode}
          change={setClientUpdateMode}
          label={capitalized}
        />
      </DesktopSettingsRow>
      <DesktopSettingsRow
        shortcut="X"
        label="Update countdown"
        description={
          settings.mode === "automatic"
            ? "Seconds before applying a downloaded update; 0 applies immediately"
            : "Only with automatic updates"
        }
        icon={<TimerOutlined />}
        onReset={settings.mode === "automatic" ? () => setClientUpdateDelay(3) : undefined}
        modified={settings.countdownSecs !== 3}
      >
        <Box
          component="input"
          type="number"
          data-settings-choice
          aria-label="Countdown (seconds)"
          data-desktop-vim="off"
          min={0}
          max={3600}
          step={1}
          disabled={settings.mode !== "automatic"}
          value={delayInput}
          onChange={(event: React.ChangeEvent<HTMLInputElement>) => {
            const value = Number(event.target.value);
            setDelayInput(event.target.value);
            if (event.target.value !== "" && Number.isInteger(value) && value >= 0 && value <= 3600)
              setClientUpdateDelay(value);
          }}
          onBlur={() => setDelayInput(String(settings.countdownSecs))}
          sx={{
            width: uiSize(66),
            minHeight: uiSize(24),
            px: uiSize(6),
            bgcolor: tokens.surface.panel,
            color: tokens.text.primary,
            borderRadius: `${UI_RADIUS.control}px`,
            border: `1px solid ${tokens.border.subtle}`,
            fontFamily: UI_FONT_FAMILY.mono,
            fontSize: UI_TYPE.md,
            "&:focus": { outline: `1px solid ${tokens.border.focus}` },
            "&:disabled": { opacity: 0.45 },
          }}
        />
        <Text role="micro" tone="muted">
          sec
        </Text>
      </DesktopSettingsRow>
    </>
  );
}

function InterfaceRows() {
  const placement = useLeaderPanelPlacement();
  return (
    <SettingsGroup title="Interface & updates" shortcuts="qwx">
      <DesktopSettingsRow
        shortcut="Q"
        label="Leader panel"
        description="Where the which-key panel opens after Space"
        icon={<KeyboardOutlined />}
        onReset={() => setLeaderPanelPlacement("bottom-right")}
        modified={placement !== "bottom-right"}
      >
        <SettingsSelect
          name="Leader panel"
          values={LEADER_PANEL_PLACEMENTS}
          value={placement}
          change={setLeaderPanelPlacement}
          label={(v) => capitalized(v.replaceAll("-", " "))}
        />
      </DesktopSettingsRow>
      <WebUpdateRows />
    </SettingsGroup>
  );
}

export function Appearance({
  themeMode,
  onSetThemeMode,
  onOpenThemePicker,
}: {
  themeMode: Mode;
  onSetThemeMode: (mode: Mode) => void;
  onOpenThemePicker: (appearance: ThemeAppearance) => void;
}) {
  return (
    <Stack spacing={0}>
      <ThemeRows
        themeMode={themeMode}
        onSetThemeMode={onSetThemeMode}
        onOpenThemePicker={onOpenThemePicker}
      />
      <ReadingRows />
      <InterfaceRows />
    </Stack>
  );
}
