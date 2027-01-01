import { uiSize } from "./ui/tokens/designTokens";
import { desktopSize, glyphSize } from "./surface/desktopSize";
import { Box, CircularProgress, Typography, useTheme } from "@mui/material";
import OpenInFullRounded from "@mui/icons-material/OpenInFullRounded";
import type { MermaidConfig } from "mermaid";
import { resolvedTheme, themeForAppearance } from "./ui/themes/registry";
import type { ResolvedTheme } from "./ui/themes/types";
import { type ReactNode, useEffect, useId, useMemo, useState } from "react";
import { type GalleryMedia, ImageLightbox } from "@cowboy/app-shell";
import { useReliableTouchTap } from "./useReliableTouchTap";
import { HintTooltip } from "./HintTooltip";

/** Mermaid evaluates its palette in JS and embeds colours in the generated
 * SVG. Pass concrete resolved values (not CSS var strings), including graph
 * plates, sequence actors, notes and data series. */
function diagramThemeVariables(theme: ResolvedTheme): MermaidConfig["themeVariables"] {
  const t = theme.nested;
  return {
    darkMode: theme.appearance === "dark",
    background: t.surface.inset,
    mainBkg: t.surface.panel,
    primaryColor: t.surface.panel,
    primaryBorderColor: t.border.focus,
    primaryTextColor: t.text.primary,
    secondaryColor: t.surface.elevated,
    secondaryTextColor: t.text.primary,
    secondaryBorderColor: t.border.focusItem,
    tertiaryColor: t.surface.subtle,
    tertiaryTextColor: t.text.primary,
    tertiaryBorderColor: t.text.muted,
    nodeBorder: t.border.focus,
    nodeTextColor: t.text.primary,
    textColor: t.text.primary,
    titleColor: t.text.primary,
    lineColor: t.text.secondary,
    clusterBkg: t.surface.subtle,
    clusterBorder: t.text.muted,
    edgeLabelBackground: t.surface.inset,
    actorBkg: t.surface.panel,
    actorBorder: t.border.focus,
    actorTextColor: t.text.primary,
    actorLineColor: t.text.secondary,
    signalColor: t.text.secondary,
    signalTextColor: t.text.primary,
    labelBoxBkgColor: t.surface.elevated,
    labelBoxBorderColor: t.border.focus,
    labelTextColor: t.text.primary,
    loopTextColor: t.text.primary,
    noteBkgColor: t.surface.elevated,
    noteTextColor: t.text.primary,
    noteBorderColor: t.status.warning.solid,
    activationBkgColor: t.surface.subtle,
    activationBorderColor: t.accent.fg,
    pie1: t.chart.series1, pie2: t.chart.series2, pie3: t.chart.series3, pie4: t.chart.series4,
    pie5: t.chart.series5, pie6: t.chart.series6, pie7: t.chart.series7, pie8: t.chart.series8,
    pieTitleTextColor: t.text.primary,
    pieSectionTextColor: t.text.primary,
    pieLegendTextColor: t.text.secondary,
    pieStrokeColor: t.surface.inset,
  };
}

let configuredTheme: string | undefined;
// Mermaid's site config is global. Serialize initialize + render so a
// rapid preview switch cannot paint an earlier SVG with the later palette.
let renderTail: Promise<unknown> = Promise.resolve();
function renderMermaid(id: string, source: string, theme: ResolvedTheme): Promise<string> {
  const task = renderTail.then(async () => {
    const mermaid = (await import("mermaid")).default;
    if (configuredTheme !== theme.id) {
      mermaid.initialize({
        startOnLoad: false,
        securityLevel: "strict",
        suppressErrorRendering: true,
        theme: "base",
        themeVariables: diagramThemeVariables(theme),
      });
      configuredTheme = theme.id;
    }
    try {
      return (await mermaid.render(id, source)).svg;
    } catch (error) {
      // Drop a temporary container after a failed render.
      document.getElementById(`d${id}`)?.remove();
      document.getElementById(id)?.remove();
      throw error;
    }
  });
  renderTail = task.catch(() => undefined);
  return task;
}

function prepareInlineSvg(markup: string): string {
  // Mermaid's HTML labels live in foreignObject nodes and follow HTML parsing
  // rules (for example, <br> is not XML-self-closing). Parsing the result as
  // image/svg+xml turns an otherwise valid diagram into a parsererror document.
  // An inert template preserves those labels exactly as the successful in-page
  // render does, while still letting us validate and size the SVG root.
  const template = document.createElement("template");
  template.innerHTML = markup;
  const root = template.content.firstElementChild;
  if (!(root instanceof SVGSVGElement)) {
    throw new Error("Mermaid returned invalid SVG markup");
  }
  const viewBox = root.getAttribute("viewBox")?.trim().split(/[ ,]+/)
    .map(Number);
  if (
    viewBox?.length !== 4 ||
    !Number.isFinite(viewBox[2]) || !Number.isFinite(viewBox[3]) ||
    viewBox[2]! <= 0 || viewBox[3]! <= 0
  ) {
    throw new Error("Mermaid returned an invalid SVG viewport");
  }
  if (!root.getAttribute("xmlns")) {
    root.setAttribute("xmlns", "http://www.w3.org/2000/svg");
  }
  // Mermaid's responsive page SVG uses width="100%". Give the inline
  // lightbox copy an intrinsic size from its viewBox so normal max-width /
  // max-height containment can fit it without loading it as another image.
  root.setAttribute("width", String(Math.ceil(viewBox[2]!)));
  root.setAttribute("height", String(Math.ceil(viewBox[3]!)));
  root.style.removeProperty("max-width");
  root.style.removeProperty("width");
  root.style.removeProperty("height");
  root.style.backgroundColor = "transparent";
  return root.outerHTML;
}

export function MermaidDiagram({
  source,
  fallback,
  pending = false,
}: {
  source: string;
  /** The source as ordinary code. Shown until the figure is drawn, and again
   *  if it cannot be. */
  fallback?: ReactNode;
  /** The source is still streaming, so it is not a finished diagram yet. */
  pending?: boolean;
}): React.JSX.Element {
  const reactId = useId().replaceAll(":", "") || "diagram";
  const mui = useTheme();
  const theme = resolvedTheme(themeForAppearance(mui.palette.mode, mui.matrixThemeId));
  const [svg, setSvg] = useState<string>();
  const [failed, setFailed] = useState(false);
  const [previewOpen, setPreviewOpen] = useState(false);
  useEffect(() => {
    // A half-streamed diagram is a different graph on every chunk: laying it
    // out live re-flows the whole figure (or fails to parse) many times a
    // second. Its source streams as ordinary code until the fence closes.
    if (pending) return undefined;
    let cancelled = false;
    // The previous figure stays up until its replacement is drawn. Dropping
    // back to the spinner on every source or theme change collapses the block
    // and re-expands it, which shakes everything below it.
    void renderMermaid(`cowboy-mermaid-${reactId}`, source, theme)
      .then((next) => {
        const prepared = prepareInlineSvg(next);
        if (cancelled) return;
        setSvg(prepared);
        setFailed(false);
      })
      .catch(() => {
        if (cancelled) return;
        setPreviewOpen(false);
        setFailed(true);
      });
    return () => {
      cancelled = true;
    };
  }, [reactId, source, theme, pending]);
  const previewImages = useMemo<GalleryMedia[]>(() =>
    svg
      ? [{
        kind: "inline-svg",
        markup: svg,
        alt: "Mermaid diagram",
        themed: true,
      }]
      : [], [svg]);
  const openTap = useReliableTouchTap<HTMLDivElement>(() => {
    if (previewImages.length > 0) setPreviewOpen(true);
  });
  if (failed || !svg) {
    // One tree for "not drawn yet" and "cannot be drawn": the code block keeps
    // its place while the reply streams, and a spinner never collapses it.
    if (!failed && !fallback) {
      return (
        <Box sx={{ display: "grid", placeItems: "center", flex: 1, py: 6 }}>
          <CircularProgress size={desktopSize(24)} />
        </Box>
      );
    }
    return (
      <Box
        {...(failed ? { "data-mermaid-source-fallback": true } : {})}
        sx={failed ? { px: 2, py: 2 } : undefined}
      >
        {failed && (
          <Typography variant="body2" color="text.secondary" sx={{ mb: 1 }}>
            Mermaid preview unavailable. Showing the Markdown source.
          </Typography>
        )}
        {fallback ?? (
          <Box
            component="pre"
            sx={{
              m: 0,
              fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
              fontSize: glyphSize(14),
              whiteSpace: "pre-wrap",
              overflowWrap: "anywhere",
            }}
          >
            {source}
          </Box>
        )}
      </Box>
    );
  }
  return (
    <>
      <HintTooltip title="Open diagram preview" followCursor>
        <Box
          data-review-mermaid-preview
          role="button"
          tabIndex={0}
          aria-label="Open Mermaid diagram preview"
          {...openTap}
          onKeyDown={(event): void => {
            if (event.key !== "Enter" && event.key !== " ") return;
            event.preventDefault();
            setPreviewOpen(true);
          }}
          sx={{
            position: "relative",
            width: "100%",
            maxWidth: 880,
            mx: "auto",
            cursor: "zoom-in",
            borderRadius: 1,
            outline: 0,
            "&:focus-visible": {
              outline: 2,
              outlineColor: "primary.main",
              outlineOffset: 2,
            },
            // The whole figure is the tap target, so the corner glyph is only a
            // hint. It sits over diagram content, so keep it barely there and
            // only resolve it once a pointer is on the figure.
            "&:hover [data-mermaid-expand-hint], &:focus-visible [data-mermaid-expand-hint]":
              { opacity: 0.85 },
          }}
        >
          <Box
            sx={{
              px: 2,
              py: 2,
              overflow: "auto",
              // In dark mode the diagram sits on its own recessed card. Without
              // it the tuned node fills still read against whatever surface the
              // transcript happens to use, and a wide diagram's edges trail off
              // into the page with no figure boundary.
              ...(theme.appearance === "dark"
                ? {
                  borderRadius: 1,
                  bgcolor: "var(--cb-surface-inset)",
                  border: 1,
                  borderColor: "var(--cb-border-subtle)",
                }
                : {}),
              "& svg": { maxWidth: "100%", height: "auto" },
            }}
            // mermaid.render() returns sanitized SVG when securityLevel is strict.
            dangerouslySetInnerHTML={{ __html: svg }}
          />
          <Box
            aria-hidden
            data-mermaid-expand-hint
            sx={{
              position: "absolute",
              top: 8,
              right: 8,
              display: "grid",
              placeItems: "center",
              width: uiSize(32),
              height: uiSize(32),
              borderRadius: 1.5,
              color: "text.secondary",
              opacity: 0.2,
              transition: "opacity 120ms ease",
              pointerEvents: "none",
            }}
          >
            <OpenInFullRounded sx={{ fontSize: glyphSize(18) }} />
          </Box>
        </Box>
      </HintTooltip>
      <ImageLightbox
        images={previewImages}
        index={previewOpen ? 0 : null}
        onIndex={(): void => undefined}
        onClose={(): void => setPreviewOpen(false)}
      />
    </>
  );
}
