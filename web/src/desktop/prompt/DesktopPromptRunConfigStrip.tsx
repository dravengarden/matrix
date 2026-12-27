import { joinedSession } from "../../joinedSession";
import { Tune } from "@mui/icons-material";
import { Box, ButtonBase } from "@mui/material";
import type { SessionMeta } from "../../protocol";
import {
  providerConfigOptionOrder,
  providerConfigOptionPresentations,
  providerConfigOptions,
} from "../../providerConfigOptions";
import { openSessionSettings } from "../../sessionSettingsOpen";
import { useSessionStartStore } from "../../useSessionStartController";
import { Keycap, OpensChevron, Text, UI_ICON, uiFocusControlChromeSx, uiSize, useUiTokens } from "../../ui";
import { compactOptionName, fullOptionSummary } from "../runConfigOptions";
import { guardToolbarClick } from "./PromptChip";

/** Run configuration follows the writable Prompt target, not the active work
 * tab. The existing settings host owns the modal and its scoped commands. */
export function DesktopPromptRunConfigStrip({ session }: { session: SessionMeta }) {
  const tokens = useUiTokens();
  const { rawOptions } = useSessionStartStore(session.id);
  const presentations = providerConfigOptionPresentations(
    session.provider,
    session.provider_version,
    session.provider_generation_digest,
  );
  const options = providerConfigOptions(session.provider, rawOptions).sort(
    (left, right) =>
      providerConfigOptionOrder(left, presentations.get(left.id)) -
        providerConfigOptionOrder(right, presentations.get(right.id)) ||
      left.name.localeCompare(right.name),
  );
  const summary = options.map(compactOptionName).join(" · ");
  if (joinedSession(session.id)) {
    return summary ? <Text role="caption" truncate sx={{ px: uiSize(10) }}>{summary}</Text> : null;
  }
  return (
    <ButtonBase
      data-desktop-topbar-action="config"
      data-ui-run-config-strip="bar"
      aria-label="Open session run configuration"
      title={fullOptionSummary(options) || "Run configuration"}
      onPointerDown={(event) => {
        if (event.button === 0) event.preventDefault();
      }}
      onClickCapture={guardToolbarClick}
      // "agent" is the existing Run Configuration entry's focus target.
      onClick={() => openSessionSettings("agent", session.id)}
      sx={{
        display: "flex",
        width: "100%",
        alignItems: "center",
        gap: uiSize(6),
        minWidth: 0,
        minHeight: uiSize(30),
        px: uiSize(10),
        flexShrink: 0,
        bgcolor: tokens.surface.canvas,
        borderBottom: `1px solid ${tokens.border.subtle}`,
        textAlign: "left",
        "&:hover": { bgcolor: tokens.surface.hover },
        ...uiFocusControlChromeSx(true),
      }}
    >
      <Tune sx={{ fontSize: UI_ICON.sm, color: tokens.text.secondary, flexShrink: 0 }} />
      <Text role="caption" truncate sx={{ flex: 1, minWidth: 0 }}>
        {summary || "Run configuration"}
      </Text>
      <Box sx={{ display: "inline-flex", alignItems: "center", gap: uiSize(4), flexShrink: 0 }}>
        <Keycap keys="␣TR" size="xs" />
        <OpensChevron />
      </Box>
    </ButtonBase>
  );
}
