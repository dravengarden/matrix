import type { ProviderUiManifest, UiAsset } from "@cowboy/provider-ui";
import { Box, SvgIcon, Typography, useTheme } from "@mui/material";
import type { Theme } from "@mui/material/styles";
import { useId } from "react";
import { readableProviderAccent } from "../providerVisual";
import { contrastRatio } from "../ui/themes/color";
import { tokenVar } from "../ui/themes/variables";
import { desktopSize } from "../surface/desktopSize";
import { uiSize, UI_WEIGHT } from "../ui/tokens/designTokens";

/**
 * How a mark's `size` maps to CSS: `true` (legacy) authors `size` for a 16px
 * root and multiplies by the font scale; `"ui"` authors it in Cockpit v4
 * design px (`uiSize`), so `size={14}` sits exactly beside a `uiSize(14)`
 * glyph at every font scale; `false` keeps the Desktop size unit.
 */
export type ProviderMarkScale = boolean | "ui";

function markLength(size: number, scale: ProviderMarkScale): string {
  if (scale === "ui") return uiSize(size);
  return scale
    ? `calc(${size}px * var(--matrix-font-scale, var(--cowboy-font-scale, 1)))`
    : desktopSize(size);
}

export function isMonochromeVectorAsset(asset: UiAsset): boolean {
  return (
    asset.content.kind === "vector_path" &&
    asset.content.gradient === undefined &&
    asset.content.fill === undefined
  );
}

/** Theme wrapper around the shared accent-contrast helper. */
export function readableProviderMarkColor(accent: string, theme: Theme): string {
  return readableProviderAccent(
    accent,
    theme.palette.mode,
    theme.palette.mode === "dark" ? theme.palette.common.white : theme.palette.text.primary,
  );
}

/** Brand colours are not theme pigments. Insufficient contrast gets a
 * neutral plate rather than replacing the signed identity with accent ink. */
export function providerMarkNeedsPlate(accent: string, background: string): boolean {
  try { return contrastRatio(accent, background) < 3; }
  catch { return false; } // Non-colour SVG/user artwork keeps its authored paint.
}

/** Shared safe renderer for signed Provider artwork. */
export function ProviderAssetGraphic({
  asset,
  size,
  className,
  sx,
  scaleWithFont = true,
}: {
  asset: UiAsset;
  size: number;
  className?: string | undefined;
  sx?: Record<string, unknown>;
  scaleWithFont?: ProviderMarkScale;
}): React.JSX.Element {
  const gradientId = `provider-gradient-${useId().replaceAll(":", "")}`;
  // Transcript marks use the shared UI unit, with a brand-specific optical
  // size inside the leading glyph square. Legacy callers may retain the
  // Desktop-only sizing unit.
  const scaledSize = scaleWithFont === "ui"
    ? markLength(size, scaleWithFont)
    : scaleWithFont
    ? `calc(${size}px * var(--matrix-font-scale, var(--cowboy-font-scale, 1)))`
    : desktopSize(size);
  if (asset.content.kind === "vector_path") {
    const gradient = asset.content.gradient;
    return (
      <SvgIcon
        className={className}
        role="img"
        aria-label={asset.accessible_label}
        viewBox={asset.content.view_box}
        sx={{
          width: scaledSize,
          height: scaledSize,
          minWidth: scaledSize,
          minHeight: scaledSize,
          fontSize: scaledSize,
          display: "block",
          lineHeight: 0,
          overflow: "visible",
          ...(asset.content.fill ? { color: asset.content.fill } : {}),
          flexShrink: 0,
          ...sx,
        }}
      >
        {gradient ? (
          <defs>
            <linearGradient
              id={gradientId}
              x1={`${gradient.x1_percent}%`}
              y1={`${gradient.y1_percent}%`}
              x2={`${gradient.x2_percent}%`}
              y2={`${gradient.y2_percent}%`}
            >
              {gradient.stops.map((stop) => (
                <stop
                  key={`${stop.offset_percent}:${stop.color}`}
                  offset={`${stop.offset_percent}%`}
                  stopColor={stop.color}
                />
              ))}
            </linearGradient>
          </defs>
        ) : null}
        <path
          d={asset.content.path}
          fill={gradient ? `url(#${gradientId})` : (asset.content.fill ?? "currentColor")}
        />
      </SvgIcon>
    );
  }
  return (
    <Box
      component="img"
      className={className}
      alt={asset.accessible_label}
      src={`data:${asset.media_type};base64,${asset.content.base64}`}
      sx={{
        width: scaledSize,
        height: scaledSize,
        minWidth: scaledSize,
        minHeight: scaledSize,
        display: "block",
        flexShrink: 0,
        ...sx,
      }}
    />
  );
}

export function ProviderMark({
  manifest,
  role = "icon",
  size = 24,
  className,
  appearance = "plain",
  scaleWithFont = true,
  monochromeColor = "accent",
}: {
  manifest: ProviderUiManifest;
  role?: UiAsset["role"];
  size?: number;
  className?: string | undefined;
  appearance?: "plain" | "accentBadge";
  /** `"ui"` in Cockpit v4 chrome (see `ProviderMarkScale`). */
  scaleWithFont?: ProviderMarkScale;
  monochromeColor?: "accent" | "inherit";
}): React.JSX.Element | null {
  const theme = useTheme();
  const assetId =
    role === "logo"
      ? manifest.display.logo_asset
      : role === "icon"
        ? manifest.display.icon_asset
        : undefined;
  const asset = manifest.ui.assets.find(
    (candidate) => (assetId !== undefined && candidate.id === assetId) || candidate.role === role,
  );
  if (!asset) return null;
  const markColor =
    monochromeColor === "accent" && isMonochromeVectorAsset(asset)
      ? manifest.display.accent
      : undefined;
  const brandColors = asset.content.kind === "vector_path"
    ? asset.content.gradient?.stops.map((stop) => stop.color) ?? [asset.content.fill ?? markColor].filter((color): color is string => Boolean(color))
    : [];
  const needsPlate = brandColors.some((color) => providerMarkNeedsPlate(color, theme.palette.background.paper) ||
    providerMarkNeedsPlate(color, theme.palette.background.default));
  const graphic = (
    <ProviderAssetGraphic
      asset={asset}
      size={appearance === "accentBadge" ? Math.round(size * 0.62) : size}
      className={appearance === "plain" ? className : undefined}
      scaleWithFont={scaleWithFont}
      {...(appearance === "accentBadge"
        ? { sx: { color: theme.palette.common.white } }
        : markColor
          ? { sx: { color: markColor } }
          : {})}
    />
  );
  if (appearance === "plain") return needsPlate ? (
    <Box
      data-provider-neutral-plate
      sx={{ display: "inline-flex", alignItems: "center", justifyContent: "center", flexShrink: 0, borderRadius: 0.75,
        bgcolor: tokenVar("status.neutral.bg") }}
    >
      {graphic}
    </Box>
  ) : graphic;
  const scaledBadgeSize = markLength(size, scaleWithFont === "ui" ? "ui" : true);
  return (
    <Box
      className={className}
      sx={{
        width: scaledBadgeSize,
        height: scaledBadgeSize,
        minWidth: scaledBadgeSize,
        minHeight: scaledBadgeSize,
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        borderRadius: "30%",
        bgcolor: manifest.display.accent,
        color: theme.palette.common.white,
        flexShrink: 0,
      }}
    >
      {graphic}
    </Box>
  );
}

/** One mark is one item. Several items stand in a wrapping horizontal row
 *  so another Provider is another item, not a tighter collage. */
export function ProviderMarkStack({
  manifests,
  size = 22,
  labeled = false,
  className,
  scaleWithFont = true,
  monochromeColor = "accent",
}: {
  manifests: readonly ProviderUiManifest[];
  size?: number;
  labeled?: boolean;
  className?: string;
  scaleWithFont?: ProviderMarkScale;
  monochromeColor?: "accent" | "inherit";
}): React.JSX.Element | null {
  if (manifests.length === 0) return null;
  return (
    <Box
      className={className}
      data-provider-mark-stack
      sx={{
        display: "flex",
        flexWrap: "wrap",
        alignItems: "center",
        columnGap: labeled ? 0.75 : 1,
        rowGap: 0.75,
        minWidth: 0,
      }}
    >
      {manifests.map((manifest, index) => (
        <Box
          key={`${manifest.display.name}:${index}`}
          data-provider-identity-item
          sx={{
            display: "inline-flex",
            alignItems: "center",
            gap: 0.75,
            minWidth: 0,
            maxWidth: "100%",
            ...(labeled
              ? {
                  minHeight: 32,
                  px: 0.9,
                  py: 0.4,
                  borderRadius: 1.25,
                  border: 1,
                  borderColor: "divider",
                }
              : {}),
          }}
        >
          <ProviderMark
            manifest={manifest}
            size={size}
            scaleWithFont={scaleWithFont}
            monochromeColor={monochromeColor}
          />
          {labeled ? (
            <Typography
              variant="caption"
              fontWeight={UI_WEIGHT.strong}
              sx={{
                minWidth: 0,
                lineHeight: 1.3,
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
            >
              {manifest.display.name}
            </Typography>
          ) : null}
        </Box>
      ))}
    </Box>
  );
}
