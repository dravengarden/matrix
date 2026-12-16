import { CheckRounded, SearchRounded } from "@mui/icons-material";
import { Box, ButtonBase } from "@mui/material";
import FocusTrap from "@mui/material/Unstable_TrapFocus";
import { createPortal } from "react-dom";
import { layerAbove } from "../../desktop/commands/desktopKeyOwnership";
import { isTopmostDialog } from "../../desktop/commands/modalGuard";
import { ModalLayer } from "../../ui/workbench";
import { useEffect, useRef, useState, type RefObject } from "react";
import { THEMES } from "../../ui/themes/registry";
import {
  previewTheme,
  setThemeForAppearance,
  useThemeSettings,
  setThemeMode,
  type ThemeMode,
} from "../../ui/themes/runtime";
import { CloseAction } from "../../ui/workbench/CloseAction";
import { tokenVar } from "../../ui/themes/variables";
import type { ThemeAppearance, ThemeDefinition } from "../../ui/themes/types";
import { Action, Keycap, Text, isBareEscape, useUiTokens } from "../../ui/primitives";
import { UI_FONT_FAMILY, UI_ICON, UI_RADIUS, UI_TYPE, uiSize } from "../../ui/tokens/designTokens";
import { desktopScrollbarSx } from "../../desktop/desktopScrollbar";
import { desktopImeOwnsKey } from "../../desktop/commands/imeShortcut";
import { DesktopSettingsChoice } from "../DesktopSettingsPrimitives";

export function ThemeSwatches({ theme }: { theme: ThemeDefinition }) {
  const tokens = useUiTokens();
  const { canvas, accent, success, warning, error } = theme.palette;
  return (
    <Box
      component="span"
      aria-hidden
      data-theme-swatch={theme.id}
      sx={{
        display: "inline-flex",
        flexShrink: 0,
        overflow: "hidden",
        border: `1px solid ${tokens.border.subtle}`,
        borderRadius: `${UI_RADIUS.tail}px`,
      }}
    >
      {[canvas, accent, success, warning, error].map((color, i) => (
        <Box
          key={i}
          component="span"
          sx={{ bgcolor: color, width: uiSize(9), height: uiSize(13) }}
        />
      ))}
    </Box>
  );
}

function ThemeSegments<T extends string>({
  values,
  value,
  onChange,
}: {
  values: readonly T[];
  value: T;
  onChange: (value: T) => void;
}) {
  const tokens = useUiTokens();
  return (
    <Box
      sx={{
        display: "inline-flex",
        alignItems: "center",
        gap: "2px",
        p: "2px",
        border: `1px solid ${tokens.border.subtle}`,
        borderRadius: `${UI_RADIUS.control}px`,
        bgcolor: tokens.surface.canvas,
      }}
    >
      {values.map((option) => (
        <DesktopSettingsChoice
          key={option}
          active={value === option}
          onClick={() => onChange(option)}
          ariaLabel={option}
        >
          {option.charAt(0).toUpperCase() + option.slice(1)}
        </DesktopSettingsChoice>
      ))}
    </Box>
  );
}

function ThemePickerList({
  themes,
  active,
  selected,
  changeCursor,
  commit,
}: {
  themes: readonly ThemeDefinition[];
  active: ThemeDefinition | undefined;
  selected: string;
  changeCursor: (id: string) => void;
  commit: (id: string) => void;
}) {
  const tokens = useUiTokens();
  const cursorRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    // Newer engines can return a scrolling promise. An effect must never
    // return it as React's teardown function.
    cursorRef.current?.scrollIntoView({ block: "nearest" });
  }, [active?.id]);
  return (
    <Box sx={{ minWidth: 0, minHeight: 0, overflowY: "auto", p: uiSize(8), ...desktopScrollbarSx }}>
      {themes.map((theme) => {
        const cursor = active?.id === theme.id;
        return (
          <ButtonBase
            ref={cursor ? cursorRef : undefined}
            key={theme.id}
            aria-label={theme.name}
            aria-pressed={cursor}
            onMouseEnter={() => changeCursor(theme.id)}
            onFocus={() => changeCursor(theme.id)}
            onClick={() => commit(theme.id)}
            sx={{
              width: "100%",
              px: uiSize(8),
              py: uiSize(5),
              minHeight: uiSize(34),
              display: "flex",
              justifyContent: "space-between",
              gap: uiSize(8),
              borderRadius: `${UI_RADIUS.control}px`,
              textAlign: "left",
              bgcolor: cursor ? tokens.accent.softBg : "transparent",
              boxShadow: cursor ? `inset 0 0 0 1px ${tokens.border.focusItem}` : "none",
              "&:hover": { bgcolor: tokens.surface.hover },
            }}
          >
            <Box sx={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column" }}>
              <Text role="caption" weight={620} truncate>
                {theme.name}
              </Text>
              <Text role="micro" tone="muted" truncate>
                {theme.source?.name ?? "Matrix original"}
              </Text>
            </Box>
            <ThemeSwatches theme={theme} />
            <Box sx={{ width: UI_ICON.sm, display: "inline-flex", flexShrink: 0 }}>
              {theme.id === selected && (
                <CheckRounded sx={{ fontSize: UI_ICON.sm, color: tokens.accent.fg }} />
              )}
            </Box>
          </ButtonBase>
        );
      })}
      {!themes.length && (
        <Box sx={{ py: uiSize(24), textAlign: "center" }}>
          <Text role="caption" tone="muted">
            No matching themes
          </Text>
        </Box>
      )}
    </Box>
  );
}

function ThemeSpecimen({ theme }: { theme: ThemeDefinition | undefined }) {
  const tokens = useUiTokens();
  return (
    <Box
      sx={{
        display: "flex",
        flexDirection: "column",
        gap: uiSize(10),
        minWidth: 0,
        p: uiSize(14),
        bgcolor: tokens.surface.subtle,
        borderLeft: `1px solid ${tokens.border.subtle}`,
      }}
    >
      <Text role="overline" tone="muted">
        Live preview
      </Text>
      <Text role="section">{theme?.name ?? "No theme selected"}</Text>
      <Text role="reading" as="p" sx={{ m: 0 }}>
        Specimen · 阅读 Aa
      </Text>
      <Box
        sx={{
          bgcolor: tokens.surface.canvas,
          p: uiSize(9),
          borderRadius: `${UI_RADIUS.control}px`,
          fontFamily: UI_FONT_FAMILY.mono,
          fontSize: UI_TYPE.md,
        }}
      >
        <Box component="code" sx={{ color: tokenVar("syntax.keyword") }}>
          const{" "}
        </Box>
        <Box component="code" sx={{ color: tokenVar("syntax.variable") }}>
          answer ={" "}
        </Box>
        <Box component="code" sx={{ color: tokenVar("syntax.number") }}>
          42;
        </Box>
        <Box sx={{ pt: uiSize(6) }}>
          <Text role="mono" tone="success">
            + connected
          </Text>
        </Box>
        <Text role="mono" tone="error">
          − disconnected
        </Text>
      </Box>
      <Text role="mono">$ matrix status</Text>
      <Box
        sx={{
          bgcolor: tokens.accent.softBg,
          boxShadow: `inset 0 0 0 1px ${tokens.border.focusItem}`,
          py: uiSize(6),
          px: uiSize(8),
          borderRadius: `${UI_RADIUS.control}px`,
        }}
      >
        <Text role="caption" tone="accent">
          Focused row
        </Text>
      </Box>
      <Box inert aria-hidden sx={{ display: "flex", alignItems: "center", gap: uiSize(6) }}>
        <Action variant="primary">Primary</Action>
        <Action variant="secondary">Secondary</Action>
      </Box>
    </Box>
  );
}

function ThemePickerHeader({
  mode,
  group,
  query,
  search,
  onClose,
  pickMode,
  pickGroup,
  setQuery,
}: {
  mode: ThemeMode;
  group: ThemeAppearance;
  query: string;
  search: RefObject<HTMLInputElement | null>;
  onClose: () => void;
  pickMode: (mode: ThemeMode) => void;
  pickGroup: (group: ThemeAppearance) => void;
  setQuery: (value: string) => void;
}) {
  const tokens = useUiTokens();
  const [filterFocused, setFilterFocused] = useState(false);
  return (
    <>
      <Box
        sx={{
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
          px: uiSize(14),
          py: uiSize(10),
        }}
      >
        <Box sx={{ display: "flex", flexDirection: "column" }}>
          <Text role="title">Theme picker</Text>
          <Text role="micro" tone="muted">
            Preview live · keep a theme for its appearance
          </Text>
        </Box>
        <CloseAction subject="theme picker" onClick={onClose} inScope={!filterFocused && !query} />
      </Box>
      <Box
        sx={{
          display: "flex",
          alignItems: "center",
          flexWrap: "wrap",
          gap: uiSize(10),
          px: uiSize(14),
          pb: uiSize(10),
          borderBottom: `1px solid ${tokens.border.subtle}`,
        }}
      >
        <ThemeSegments
          values={["system", "dark", "light"] as const}
          value={mode}
          onChange={pickMode}
        />
        <ThemeSegments values={["dark", "light"] as const} value={group} onChange={pickGroup} />
        <Keycap keys="Tab" size="xs" />
        <Box
          sx={{
            display: "flex",
            alignItems: "center",
            gap: uiSize(6),
            flex: 1,
            minWidth: uiSize(120),
            height: uiSize(26),
            px: uiSize(7),
            borderRadius: `${UI_RADIUS.control}px`,
            bgcolor: tokens.surface.subtle,
            border: `1px solid ${tokens.border.subtle}`,
            "&:focus-within": { borderColor: tokens.border.focus },
          }}
        >
          <SearchRounded sx={{ fontSize: UI_ICON.sm, color: tokens.text.muted }} />
          <Box
            component="input"
            ref={search}
            data-desktop-vim="off"
            aria-label="Filter themes"
            placeholder="Filter themes"
            value={query}
            onFocus={() => setFilterFocused(true)}
            onBlur={() => setFilterFocused(false)}
            onChange={(event: React.ChangeEvent<HTMLInputElement>) => setQuery(event.target.value)}
            sx={{
              flex: 1,
              minWidth: 0,
              border: 0,
              outline: "none",
              bgcolor: "transparent",
              color: tokens.text.primary,
              fontSize: UI_TYPE.md,
              fontFamily: UI_FONT_FAMILY.ui,
            }}
          />
          <Keycap keys="/" size="xs" state={filterFocused ? "inactive" : "available"} />
        </Box>
      </Box>
    </>
  );
}

function ThemePickerFooter({ canKeep, onKeep }: { canKeep: boolean; onKeep: () => void }) {
  const tokens = useUiTokens();
  return (
    <Box
      sx={{
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: uiSize(8),
        px: uiSize(14),
        py: uiSize(8),
        borderTop: `1px solid ${tokens.border.subtle}`,
      }}
    >
      <Text role="micro" tone="muted">
        J / K move · Esc restores
      </Text>
      <Action variant="primary" shortcut="↵" onClick={onKeep} disabled={!canKeep}>
        Keep theme
      </Action>
    </Box>
  );
}

function ThemePickerLayer({
  frame,
  onClose,
  onKeyDown,
  children,
}: {
  frame: RefObject<HTMLDivElement | null>;
  onClose: () => void;
  onKeyDown: (event: React.KeyboardEvent) => void;
  children: React.ReactNode;
}) {
  const tokens = useUiTokens();
  return createPortal(
    <Box sx={{ position: "fixed", inset: 0, zIndex: (theme) => theme.zIndex.modal + 1 }}>
      <ModalLayer onDismiss={onClose}>
        <FocusTrap
          open
          isEnabled={() => isTopmostDialog(frame.current) && !layerAbove(frame.current)}
        >
          <Box
            ref={frame}
            tabIndex={-1}
            role="dialog"
            aria-modal="true"
            aria-label="Theme picker"
            onKeyDown={onKeyDown}
            sx={{
              display: "flex",
              flexDirection: "column",
              minHeight: 0,
              outline: "none",
              width: "min(calc(100vw - 48px), 760px)",
              maxHeight: "calc(100vh - 48px)",
              bgcolor: tokens.surface.panel,
              boxShadow: tokens.shadow.overlay,
              border: `1px solid ${tokens.border.strong}`,
              borderRadius: `${UI_RADIUS.panel}px`,
              overflow: "hidden",
            }}
          >
            <Box
              data-desktop-modal-keys="own"
              sx={{ display: "flex", flexDirection: "column", minHeight: 0 }}
            >
              {children}
            </Box>
          </Box>
        </FocusTrap>
      </ModalLayer>
    </Box>,
    document.body,
  );
}

export function ThemePicker({
  appearance,
  onClose,
}: {
  appearance: ThemeAppearance;
  onClose: () => void;
}) {
  const settings = useThemeSettings();
  const [mode, setMode] = useState(settings.mode);
  const [group, setGroup] = useState(appearance);
  const [query, setQuery] = useState("");
  const selected = group === "dark" ? settings.darkThemeId : settings.lightThemeId;
  const [cursor, setCursor] = useState(selected);
  const listFocus = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const themes = THEMES.filter(
    (t) =>
      t.appearance === group &&
      `${t.name} ${t.family} ${t.source?.name ?? ""}`
        .toLowerCase()
        .includes(query.trim().toLowerCase()),
  );
  const active = themes.find((t) => t.id === cursor) ?? themes[0];

  useEffect(() => {
    previewTheme(active?.id ?? null);
    return () => previewTheme(null);
  }, [active?.id]);

  function commit(id = active?.id) {
    if (!id) return;
    setThemeMode(mode);
    setThemeForAppearance(group, id);
    onClose();
  }

  function pickGroup(next: ThemeAppearance) {
    setGroup(next);
    setCursor(next === "dark" ? settings.darkThemeId : settings.lightThemeId);
    setQuery("");
  }

  function pickMode(next: ThemeMode) {
    setMode(next);
    if (next !== "system") pickGroup(next);
  }

  function keydown(event: React.KeyboardEvent) {
    const native = event.nativeEvent;
    if (
      event.defaultPrevented ||
      desktopImeOwnsKey(native) ||
      event.metaKey ||
      event.ctrlKey ||
      event.altKey
    )
      return;
    const key = event.key;
    const filtering = document.activeElement === search.current;
    if (key === "Escape") {
      if (!isBareEscape(native)) return;
      if (filtering || query) {
        setQuery("");
        listFocus.current?.focus();
      } else onClose();
    } else if (key === "Tab") pickGroup(group === "dark" ? "light" : "dark");
    else if (
      key === "ArrowDown" ||
      key === "ArrowUp" ||
      (!filtering && (key === "j" || key === "k"))
    ) {
      const index = themes.findIndex((t) => t.id === active?.id);
      const delta = key === "ArrowDown" || key === "j" ? 1 : -1;
      const next = themes[Math.max(0, Math.min(themes.length - 1, index + delta))];
      if (next) setCursor(next.id);
    } else if (key === "Enter") {
      if (!native.repeat) commit();
    } else if (!filtering && key === "/") search.current?.focus();
    else if (!filtering && key === "m") {
      const modes = ["system", "dark", "light"] as const;
      pickMode(modes[(modes.indexOf(mode) + 1) % modes.length]!);
    } else return;
    event.preventDefault();
    event.stopPropagation();
  }

  return (
    <ThemePickerLayer frame={listFocus} onClose={onClose} onKeyDown={keydown}>
      <ThemePickerHeader
        mode={mode}
        group={group}
        query={query}
        search={search}
        onClose={onClose}
        pickMode={pickMode}
        pickGroup={pickGroup}
        setQuery={setQuery}
      />
      <Box
        sx={{
          display: "grid",
          gridTemplateColumns: "minmax(0, 1.15fr) minmax(0, 1fr)",
          minHeight: 0,
          height: uiSize(360),
          overflow: "hidden",
        }}
      >
        <ThemePickerList
          themes={themes}
          active={active}
          selected={selected}
          changeCursor={setCursor}
          commit={commit}
        />
        <ThemeSpecimen theme={active} />
      </Box>
      <ThemePickerFooter canKeep={!!active} onKeep={() => commit()} />
    </ThemePickerLayer>
  );
}
