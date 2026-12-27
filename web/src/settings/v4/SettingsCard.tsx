import { heldMark } from "../../service/serviceFunctions";
import { ChevronRightRounded, UnfoldMoreOutlined } from "@mui/icons-material";
import { Box, ButtonBase, Stack } from "@mui/material";
import { useContext, useRef, useState, type ReactNode } from "react";
import {
  SettingsRowLabel,
  SettingsSearchScope,
  settingsRowFocusSx,
  useSettingsRowVisible,
} from "../DesktopSettingsPrimitives";
import { Keycap, Text, useUiTokens } from "../../ui/primitives";
import { UI_ICON, uiSize } from "../../ui/tokens/designTokens";
import { matchingSettingsRows } from "./settingsSearch";

/** A quiet group divider, not another boxed card or interaction level. */
export function SettingsGroup({
  title,
  shortcuts,
  children,
}: {
  title: string;
  shortcuts: string;
  children: ReactNode;
}) {
  const tokens = useUiTokens();
  const scope = useContext(SettingsSearchScope);
  if (
    scope &&
    !matchingSettingsRows(
      scope.section,
      scope.query,
      scope.localOwner,
      undefined,
      scope.ready,
    ).some((key) => shortcuts.includes(key))
  ) {
    return null;
  }
  return (
    <Box component="section" aria-label={title}>
      <Box
        sx={{
          display: "flex",
          alignItems: "center",
          gap: uiSize(8),
          px: uiSize(10),
          pt: uiSize(12),
          pb: uiSize(4),
        }}
      >
        <Text role="overline" tone="muted" sx={{ whiteSpace: "nowrap" }}>
          {title}
        </Text>
        <Box sx={{ flex: 1, height: "1px", bgcolor: tokens.border.subtle }} />
      </Box>
      <Box sx={{ display: "flex", flexDirection: "column", gap: "2px" }}>{children}</Box>
    </Box>
  );
}

/**
 * Disclosure row for an existing live controller/panel. Keep its body lazy
 * (in particular the Provider and Machine APIs) and the group header sticky
 * below the category header. Search opens the matching disclosure without
 * changing the user's normal expansion state.
 */
export function SettingsCard({
  title,
  shortcut,
  description,
  icon,
  children,
  initiallyOpen = false,
  held,
}: {
  title: string;
  shortcut: string;
  description?: string;
  icon?: ReactNode;
  children: ReactNode;
  initiallyOpen?: boolean;
  /** Why the card is held in its place. Its body is never mounted. */
  held?: string | undefined;
}) {
  const tokens = useUiTokens();
  const visible = useSettingsRowVisible(shortcut);
  const query = useContext(SettingsSearchScope)?.query.trim() ?? "";
  const [expanded, setExpanded] = useState(initiallyOpen);
  const [searchOverride, setSearchOverride] = useState<{ query: string; open: boolean } | null>(
    null,
  );
  const open = held ? false : query ? (searchOverride?.query === query ? searchOverride.open : true) : expanded;
  const header = useRef<HTMLButtonElement>(null);
  if (!visible) return null;

  function toggle() {
    const top = header.current?.getBoundingClientRect().top;
    if (query) setSearchOverride({ query, open: !open });
    else setExpanded(!open);
    if (open && top !== undefined)
      requestAnimationFrame(() => {
        const node = header.current;
        const scroll = node?.closest("[data-settings-scroll]");
        if (node && scroll) scroll.scrollTop += node.getBoundingClientRect().top - top;
      });
  }

  return (
    <Box component="section" data-settings-card={title} sx={{ minWidth: 0 }}>
      <Box sx={{ position: "sticky", top: 42, zIndex: 2, bgcolor: tokens.surface.canvas }}>
        <ButtonBase
          ref={header}
          data-settings-row
          data-settings-card-toggle
          data-settings-shortcut={shortcut.toLowerCase()}
          aria-expanded={open}
          aria-label={title}
          onClick={toggle}
          {...heldMark(held)}
          sx={{
            ...settingsRowFocusSx(tokens),
            width: "100%",
            minHeight: uiSize(40),
            px: uiSize(10),
            py: uiSize(6),
            gap: uiSize(10),
            justifyContent: "flex-start",
            textAlign: "left",
            "&:hover": { bgcolor: tokens.surface.hover },
            "&[data-settings-cursor='true']:hover": { bgcolor: tokens.accent.softBg },
          }}
        >
          <SettingsRowLabel
            label={title}
            description={description}
            icon={icon ?? <UnfoldMoreOutlined />}
          />
          <ChevronRightRounded
            sx={{
              fontSize: UI_ICON.sm,
              flexShrink: 0,
              color: tokens.text.muted,
              transform: open ? "rotate(90deg)" : "none",
            }}
          />
          <Keycap keys={shortcut} size="xs" />
        </ButtonBase>
      </Box>
      {open && (
        <Stack
          data-settings-card-body
          spacing={1.25}
          sx={{
            mx: uiSize(10),
            mb: uiSize(8),
            pt: uiSize(8),
            pb: uiSize(10),
            minWidth: 0,
            borderTop: `1px solid ${tokens.border.subtle}`,
            borderBottom: `1px solid ${tokens.border.subtle}`,
          }}
        >
          {children}
        </Stack>
      )}
    </Box>
  );
}
