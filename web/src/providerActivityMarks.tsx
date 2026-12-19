// Matrix-owned motion for a Provider's loading asset in the activity line
// (ProviderSurface's `activity` node). A Provider selects the strategy and its
// period; the geometry, colors and reduced-motion behavior stay here.
// Keyframes (`matrix-asset-*`) are hoisted once in MuiCssBaseline.
import { Box } from "@mui/material";

const centeredGraphic = {
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
} as const;

export function AssetActivityMark({
  kind,
  period,
  box,
  colors: [primary, secondary],
  reducedMotion,
  graphic,
}: {
  kind: "asset_signal" | "asset_pulse" | "asset_levitate";
  period: number;
  box: string;
  colors: [string, string];
  reducedMotion: boolean;
  graphic: () => React.JSX.Element;
}): React.JSX.Element {
  switch (kind) {
    case "asset_signal":
      return (
        <Box
          component="span"
          aria-hidden
          sx={{
            width: box,
            height: box,
            position: "relative",
            display: "inline-block",
            flexShrink: 0,
            "& .provider-signal-base": {
              opacity: reducedMotion ? 0.82 : 0.62,
            },
            "& .provider-signal-sweep": reducedMotion
              ? { display: "none" }
              : {
                WebkitMaskImage:
                  "linear-gradient(115deg, transparent 32%, var(--cb-text-primary) 46%, var(--cb-text-primary) 54%, transparent 68%)",
                maskImage:
                  "linear-gradient(115deg, transparent 32%, var(--cb-text-primary) 46%, var(--cb-text-primary) 54%, transparent 68%)",
                WebkitMaskSize: "300% 100%",
                maskSize: "300% 100%",
                WebkitMaskRepeat: "no-repeat",
                maskRepeat: "no-repeat",
                animation: `matrix-asset-signal ${period}ms ease-in-out infinite`,
                animationPlayState: "inherit",
              },
          }}
        >
          <Box className="provider-signal-base" sx={{ position: "absolute", inset: 0, ...centeredGraphic }}>
            {graphic()}
          </Box>
          <Box className="provider-signal-sweep" sx={{ position: "absolute", inset: 0, ...centeredGraphic }}>
            {graphic()}
          </Box>
        </Box>
      );
    case "asset_pulse":
      return (
        <Box
          component="span"
          aria-hidden
          sx={{
            width: box,
            height: box,
            ...centeredGraphic,
            animation: reducedMotion
              ? "none"
              : `matrix-asset-pulse ${period}ms ease-in-out infinite`,
            animationPlayState: "inherit",
          }}
        >
          {graphic()}
        </Box>
      );
    case "asset_levitate": {
      const particles = [
        { left: "12%", color: secondary, delay: 0 },
        { left: "78%", color: primary, delay: period / 3 },
        { left: "46%", color: secondary, delay: (period * 2) / 3 },
      ];
      return (
        <Box
          component="span"
          aria-hidden
          data-provider-levitate
          sx={{
            width: box,
            height: box,
            position: "relative",
            display: "inline-block",
            flexShrink: 0,
            overflow: "visible",
          }}
        >
          <Box
            component="span"
            sx={{
              position: "absolute",
              left: "50%",
              bottom: "-14%",
              width: "80%",
              height: "max(1.5px, 14%)",
              borderRadius: "50%",
              bgcolor: "text.primary",
              transform: "translateX(-50%)",
              opacity: 0.24,
              animation: reducedMotion
                ? "none"
                : `matrix-asset-levitate-shadow ${period}ms ease-in-out infinite`,
              animationPlayState: "inherit",
            }}
          />
          {!reducedMotion && particles.map((particle) => (
            <Box
              key={particle.left}
              component="span"
              sx={{
                position: "absolute",
                left: particle.left,
                bottom: 0,
                width: "max(1.5px, 14%)",
                height: "max(1.5px, 14%)",
                borderRadius: "50%",
                bgcolor: particle.color,
                opacity: 0,
                animation:
                  `matrix-asset-levitate-particle ${period}ms ease-out ${particle.delay}ms infinite`,
                animationPlayState: "inherit",
              }}
            />
          ))}
          <Box
            component="span"
            sx={{
              position: "absolute",
              inset: 0,
              ...centeredGraphic,
              transformOrigin: "center",
              animation: reducedMotion
                ? "none"
                : `matrix-asset-levitate ${period}ms ease-in-out infinite`,
              animationPlayState: "inherit",
            }}
          >
            {graphic()}
          </Box>
        </Box>
      );
    }
  }
}
