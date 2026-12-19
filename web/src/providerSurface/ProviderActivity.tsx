import { tokenVar } from "../ui/themes/variables";
import {
  assertNever,
  type ProviderHostContext,
  type ProviderState,
  type ProviderUiManifest,
  resolveText,
  type UiAsset,
  type UiNode,
} from "@cowboy/provider-ui";
import {
  Box,
  CircularProgress,
  Stack,
  Typography,
  useMediaQuery,
  useTheme,
} from "@mui/material";
import { useEffect, useState } from "react";
import { AssetActivityMark } from "../providerActivityMarks";
import { TRANSCRIPT_FIRST_LINE_GLYPH_SX, TRANSCRIPT_LEADING } from "../transcript/transcriptRowChrome";
import { UI_FONT_FAMILY, UI_TYPE, UI_WEIGHT } from "../ui/tokens/designTokens";
import {
  isMonochromeVectorAsset,
  ProviderAssetGraphic,
  providerMarkNeedsPlate,
} from "./ProviderMarks";

// Activity motion keyframes (`matrix-activity-fade`, `matrix-terminal-prompt`,
// `matrix-terminal-caret`) are hoisted once in MuiCssBaseline (`loadingProgress.ts`).
// Shimmer labels keep a static theme-colored gradient so WebKit never runs
// 60fps CoreText glyph shaping + text-mask rasterization (`paintMaskForTextFillBox`).
export function LegacyProviderActivity(): React.JSX.Element {
  return (
    <Stack
      role="status"
      aria-label="Provider is thinking"
      direction="row"
      alignItems="flex-start"
      sx={{ py: 0, gap: TRANSCRIPT_LEADING.gap, typography: "caption", alignSelf: "flex-start", color: "text.secondary" }}
    >
      <Box component="span" data-transcript-leading-glyph sx={TRANSCRIPT_FIRST_LINE_GLYPH_SX}>
        <CircularProgress data-session-activity="true" size={TRANSCRIPT_LEADING.size} thickness={5} color="inherit" aria-hidden />
      </Box>
      <Typography variant="caption" aria-hidden>
        Thinking…
      </Typography>
    </Stack>
  );
}

type ActivityNode = Extract<UiNode, { component: "activity" }>;

function ProviderActivityIndicator({
  indicator,
  markBox,
  primary,
  secondary,
  reducedMotion,
  frameIndex,
  assets,
}: {
  indicator: ActivityNode["indicator"];
  markBox: string;
  primary: string;
  secondary: string;
  reducedMotion: boolean;
  frameIndex: number;
  assets: ReadonlyMap<string, UiAsset>;
}): React.JSX.Element {
  switch (indicator.kind) {
    case "progress_ring":
      return (
        <CircularProgress
          size={TRANSCRIPT_LEADING.size}
          thickness={5}
          color="inherit"
          aria-hidden
          sx={{ display: "block" }}
        />
      );
    case "glyph_cycle":
      return (
        <Box
          component="span"
          aria-hidden
          sx={{
            width: markBox,
            flexShrink: 0,
            textAlign: "center",
            color: primary,
            fontSize: UI_TYPE.sm,
            fontWeight: UI_WEIGHT.strong,
            lineHeight: 1,
            fontFamily: UI_FONT_FAMILY.mono,
          }}
        >
          {indicator.frames[reducedMotion ? 0 : frameIndex % indicator.frames.length]}
        </Box>
      );
    case "terminal_prompt":
      return (
        <Box
          component="svg"
          viewBox="0 0 18 18"
          aria-hidden
          sx={{
            width: markBox,
            height: markBox,
            display: "block",
            flexShrink: 0,
            overflow: "visible",
            color: primary,
            "& .provider-terminal-prompt": {
              animation: reducedMotion
                ? "none"
                : `matrix-terminal-prompt ${indicator.interval_ms}ms ease-in-out infinite`,
              animationPlayState: "inherit",
            },
            "& .provider-terminal-caret": {
              animation: reducedMotion
                ? "none"
                : `matrix-terminal-caret ${indicator.interval_ms}ms ease-in-out infinite`,
              animationPlayState: "inherit",
            },
          }}
        >
          <path
            className="provider-terminal-prompt"
            d="M3.5 5.5 7 9l-3.5 3.5"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.7"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
          <path
            className="provider-terminal-caret"
            d="M9.5 12.5h5"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.7"
            strokeLinecap="round"
          />
        </Box>
      );
    case "asset_signal":
    case "asset_pulse":
    case "asset_levitate": {
      const asset = assets.get(indicator.asset);
      if (!asset) {
        return <CircularProgress size={TRANSCRIPT_LEADING.size} aria-hidden />;
      }
      return (
        <AssetActivityMark
          kind={indicator.kind}
          period={indicator.interval_ms}
          box={markBox}
          colors={[primary, secondary]}
          reducedMotion={reducedMotion}
          graphic={() => (
            <ProviderAssetGraphic
              asset={asset}
              size={TRANSCRIPT_LEADING.brandPx}
              scaleWithFont="ui"
              {...(isMonochromeVectorAsset(asset) ? { sx: { color: primary } } : {})}
            />
          )}
        />
      );
    }
    default:
      return assertNever(indicator);
  }
}

export function ProviderActivity({
  node,
  manifest,
  host,
  state,
  assets,
}: {
  node: ActivityNode;
  manifest: ProviderUiManifest;
  host: ProviderHostContext;
  state: ProviderState;
  assets: ReadonlyMap<string, UiAsset>;
}): React.JSX.Element {
  const theme = useTheme();
  const reducedMotion = useMediaQuery("(prefers-reduced-motion: reduce)");
  const labelAccent = tokenVar("accent.fg");
  const needsPlate = providerMarkNeedsPlate(manifest.display.accent, theme.palette.background.paper);
  const [frameIndex, setFrameIndex] = useState(0);
  const [phraseIndex, setPhraseIndex] = useState(0);
  const frames = node.indicator.kind === "glyph_cycle" ? node.indicator.frames : [];
  const frameInterval = node.indicator.kind === "glyph_cycle" ? node.indicator.interval_ms : 0;
  useEffect(() => {
    if (reducedMotion || frames.length < 2 || frameInterval === 0) return undefined;
    const timer = globalThis.setInterval(
      () => setFrameIndex((current) => current + 1),
      frameInterval,
    );
    return () => globalThis.clearInterval(timer);
  }, [frameInterval, frames.length, reducedMotion]);
  const phrases = node.label.kind === "phrase_cycle" ? node.label.phrases : [];
  const phraseInterval = node.label.kind === "phrase_cycle" ? node.label.interval_ms : 0;
  useEffect(() => {
    if (reducedMotion || phrases.length < 2 || phraseInterval === 0) return undefined;
    const timer = globalThis.setInterval(
      () => setPhraseIndex((current) => current + 1),
      phraseInterval,
    );
    return () => globalThis.clearInterval(timer);
  }, [phraseInterval, phrases.length, reducedMotion]);

  const markBox = node.indicator.kind === "terminal_prompt" ? TRANSCRIPT_LEADING.size : TRANSCRIPT_LEADING.brandSize;
  const label =
    node.label.kind === "text"
      ? resolveText(node.label.value, state, host)
      : `${node.label.phrases[phraseIndex % node.label.phrases.length]}${node.label.suffix}`;
  const effect = node.label.effect;
  const muted = theme.palette.text.secondary;

  return (
    <Stack
      role="status"
      aria-label={node.accessible_label}
      direction="row"
      alignItems="flex-start"
      data-provider-activity-indicator={node.indicator.kind}
      data-provider-activity-effect={node.label.effect}
      sx={{
        py: 0,
        alignSelf: "flex-start",
        color: "text.secondary",
        gap: TRANSCRIPT_LEADING.gap,
        typography: "caption",
        lineHeight: 1.2,
      }}
    >
      <Box
        aria-hidden
        data-transcript-leading-glyph
        sx={{
          ...TRANSCRIPT_FIRST_LINE_GLYPH_SX,
          overflow: "visible",
          ...(needsPlate ? { bgcolor: "var(--cb-status-neutral-bg)", borderRadius: 0.75 } : {}),
        }}
      >
        <ProviderActivityIndicator
          indicator={node.indicator}
          markBox={markBox}
          primary={manifest.display.accent}
          secondary={manifest.display.secondary_accent}
          reducedMotion={reducedMotion}
          frameIndex={frameIndex}
          assets={assets}
        />
      </Box>
      <Typography
        key={node.label.kind === "phrase_cycle" && effect === "fade" ? phraseIndex : undefined}
        aria-hidden
        variant="caption"
        sx={{
          fontWeight: 500,
          letterSpacing: "0.01em",
          lineHeight: "inherit",
          ...(effect === "shimmer"
            ? {
                backgroundImage: `linear-gradient(100deg, ${muted} 0%, ${muted} 40%, ${labelAccent} 47%, ${labelAccent} 53%, ${muted} 60%, ${muted} 100%)`,
                backgroundSize: "340% 100%",
                backgroundPosition: "50% 0",
                backgroundRepeat: "no-repeat",
                WebkitBackgroundClip: "text",
                backgroundClip: "text",
                color: "transparent",
              }
            : effect === "fade"
              ? {
                  color: muted,
                  animation: reducedMotion
                    ? "none"
                    : `matrix-activity-fade ${Math.max(1200, phraseInterval || 2400)}ms ease-in-out infinite`,
                  animationPlayState: "inherit",
                }
              : {}),
          ...(effect === "none" ? { color: muted } : {}),
          ...(reducedMotion && effect === "shimmer"
            ? {
                background: "none",
                color: muted,
                WebkitTextFillColor: muted,
              }
            : {}),
        }}
      >
        {label}
      </Typography>
    </Stack>
  );
}
