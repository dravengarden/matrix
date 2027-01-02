import {
  GppMaybeOutlined,
  HelpOutlineRounded,
  HourglassEmptyRounded,
  ShieldOutlined,
  WarningAmberRounded,
} from "@mui/icons-material";
import { UI_ICON, useUiTokens } from "../../ui";
import type { ApprovalRisk } from "./approvalRisk";

export function approvalRiskLabel(risk: ApprovalRisk): string {
  return risk === "read" ? "Read-only" : risk === "production" ? "Production" : "Writes";
}

/** Kind, not the queue's fallback risk, describes a question. */
export function RequestKindGlyph({
  kind,
  risk,
}: {
  kind: "permission" | "call" | "question" | "install" | "unavailable";
  risk: ApprovalRisk;
}) {
  const tokens = useUiTokens();
  const Icon =
    kind === "question"
      ? HelpOutlineRounded
      : kind === "unavailable"
        ? HourglassEmptyRounded
        : risk === "read"
          ? ShieldOutlined
          : risk === "production"
            ? WarningAmberRounded
            : GppMaybeOutlined;
  const label =
    kind === "question"
      ? "Question"
      : kind === "unavailable"
        ? "Input needed"
        : approvalRiskLabel(risk);
  const color =
    kind === "question"
      ? tokens.accent.fg
      : kind === "unavailable"
        ? tokens.text.muted
        : tokens.tones[risk === "read" ? "success" : risk === "production" ? "error" : "warning"]
            .fg;
  return (
    <Icon
      titleAccess={label}
      sx={{ fontSize: UI_ICON.sm, width: UI_ICON.sm, height: UI_ICON.sm, color, flexShrink: 0 }}
    />
  );
}
