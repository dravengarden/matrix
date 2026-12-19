import { Box, type TooltipProps } from "@mui/material";
import { createContext, type ReactNode, useContext } from "react";
import { desktopShortcutCaps } from "./desktop/commands/DesktopKeycap";
import { LayerTTooltip, type LayerTTooltipProps } from "./ui/tooltip/LayerTTooltip";
import { TooltipKeycaps } from "./ui/tooltip/TooltipPrimitives";
import { tokenVar } from "./ui/themes/variables";
import { UI_TYPE, uiSize } from "./ui/tokens/designTokens";

export type HintTooltipProps = Omit<LayerTTooltipProps, "title"> & {
  title?: ReactNode;
  shortcut?: string | undefined;
  detail?: ReactNode;
  widget?: ReactNode | (() => ReactNode);
};

/** Composition seam for shared, already-rendered row chrome: replace only
 * the matching title/detail hint, not its actions' hints or their layout. */
export const HintTooltipContentOverride = createContext<{
  title: ReactNode;
  detail?: ReactNode;
  widget: ReactNode | (() => ReactNode);
} | null>(null);

/**
 * The one hover hint: Layer T is read-only, never a Desktop focus owner.
 * LayerTTooltip owns the scoped hover delay, pointer rest, singleton and
 * cooldown; MUI handles placement and the shared tooltip surface.
 * A widget replaces the legacy title/shortcut/detail content, not the
 * anchor, accessible name, or interaction geometry.
 */
export function HintTooltip({
  title,
  shortcut,
  detail,
  widget,
  density,
  tooltipGroup,
  ...props
}: HintTooltipProps): React.JSX.Element {
  const override = useContext(HintTooltipContentOverride);
  const composed =
    override?.title === title && override?.detail === detail ? override?.widget : undefined;
  const content = widget ?? composed;
  return (
    <LayerTTooltip
      {...props}
      density={density ?? (content != null ? "card" : "compact")}
      tooltipGroup={tooltipGroup}
      title={
        content ??
        (title === "" || title == null || title === false
          ? ""
          : () => <HintContent title={title} shortcut={shortcut} detail={detail} />)
      }
    />
  );
}

function HintContent({
  title,
  shortcut,
  detail,
}: {
  title: TooltipProps["title"];
  shortcut: string | undefined;
  detail: ReactNode;
}): React.JSX.Element {
  return (
    <Box sx={{ display: "grid", gap: uiSize(3) }}>
      <Box sx={{ display: "flex", alignItems: "center", gap: uiSize(8) }}>
        <Box component="span" sx={{ minWidth: 0, whiteSpace: "pre-line", flex: 1 }}>
          {title}
        </Box>
        {shortcut && <TooltipKeycaps keys={desktopShortcutCaps(shortcut)} />}
      </Box>
      {detail != null && (
        <Box component="span" sx={{ color: tokenVar("text.secondary"), fontSize: UI_TYPE.xs }}>
          {detail}
        </Box>
      )}
    </Box>
  );
}
