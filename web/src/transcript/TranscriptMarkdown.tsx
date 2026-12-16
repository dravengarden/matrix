import {
  createContext,
  type ComponentProps,
  type CSSProperties,
  type RefObject,
  useContext,
  useLayoutEffect,
  useMemo,
  useRef,
} from "react";
import { useStore } from "@cowboy/state-store";
import type { Theme } from "@mui/material/styles";
import { Markdown } from "../Markdown";
import { glyphSize } from "../surface/desktopSize";
import { UI_TYPE } from "../ui/tokens/designTokens";
import { resolveTranscriptScaleMode, transcriptScaleStore } from "./transcriptScale";

export interface TranscriptScaleContextValue {
  readonly surface: "desktop" | "mobile";
  readonly mode: "native" | "zoom" | "transform";
  readonly scale: number;
}

export const TranscriptScaleContext = createContext<TranscriptScaleContextValue | null>(null);

const COLUMN_WIDTH = "--matrix-transcript-column-width";
const USER_PADDING = "--matrix-transcript-user-padding-inline";

const pendingBoxUpdates = new Set<() => unknown>();
let boxFrame: number | null = null;

/** Deliver layout writes together before the next frame, not inside
 * ResizeObserver: Transcript already observes ancestor rows.
 */
export function observeBox(element: HTMLElement, update: () => unknown): () => void {
  const observer = new ResizeObserver(([entry]) => {
    if (!entry) return;
    pendingBoxUpdates.add(update);
    if (boxFrame !== null) return;
    boxFrame = requestAnimationFrame(() => {
      boxFrame = null;
      const updates = [...pendingBoxUpdates];
      pendingBoxUpdates.clear();
      const writes = updates.map((read) => read());
      for (const write of writes) if (typeof write === "function") write();
    });
  });
  observer.observe(element);
  return () => {
    observer.disconnect();
    pendingBoxUpdates.delete(update);
    if (pendingBoxUpdates.size === 0 && boxFrame !== null) {
      cancelAnimationFrame(boxFrame);
      boxFrame = null;
    }
  };
}

function isUnscaled(scale: number): boolean {
  return !Number.isFinite(scale) || scale <= 0 || Math.abs(scale - 1) < 1e-4;
}

function scaledPx(value: number, scale: number): string {
  return `${Math.ceil(value * scale * 100) / 100}px`;
}

/** Bind the shared available column width only on a browser that needs the
 * post-font-layout correction. User bubbles still shrink to their content,
 * rather than filling the row or wrapping at the unscaled intrinsic width.
 */
export function useTranscriptScaleContext(
  scroller: RefObject<HTMLElement | null>,
  desktop: boolean,
): TranscriptScaleContextValue | null {
  const { mode: publishedMode, scale } = useStore(transcriptScaleStore);
  const surface = desktop ? "desktop" : "mobile";
  const doc = scroller.current?.ownerDocument ?? globalThis.document;
  const mode = useMemo(
    () => resolveTranscriptScaleMode(doc, surface, scale, publishedMode),
    [doc, surface, scale, publishedMode],
  );
  const transform = mode === "transform";
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!transform || !el) return;
    const style = getComputedStyle(el);
    const setWidth = (width: number): void => {
      const value = `${width}px`;
      if (el.style.getPropertyValue(COLUMN_WIDTH) !== value)
        el.style.setProperty(COLUMN_WIDTH, value);
    };
    setWidth(el.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight));
    const observer = new ResizeObserver(([entry]) => {
      if (entry) setWidth(entry.contentRect.width);
    });
    observer.observe(el);
    return () => {
      observer.disconnect();
      el.style.removeProperty(COLUMN_WIDTH);
    };
  }, [scroller, transform]);
  // No global layout owner (standalone fixtures): inherit the natural rem
  // typography exactly as before, without a redundant scaling frame.
  return useMemo(() => {
    if (publishedMode === "inactive") return null;
    return { surface, mode, scale };
  }, [surface, mode, scale, publishedMode]);
}

/** Same padding as the user Paper; also provides its actual interior width
 * to the transform fallback (allow for the optional 1px border on each side).
 */
export function transcriptUserBubbleInlineSx(theme: Theme) {
  return {
    [USER_PADDING]: { xs: theme.spacing(1), sm: theme.spacing(1.25) },
    px: `var(${USER_PADDING})`,
  };
}

const FRAME_NATIVE: CSSProperties = { display: "contents" };
const FRAME_ZOOM: CSSProperties = { display: "contents" };
const FRAME_TRANSFORM_UNSCALED: CSSProperties = {
  minWidth: 0,
  maxWidth: "100%",
  boxSizing: "border-box",
};
const FRAME_TRANSFORM: CSSProperties = {
  ...FRAME_TRANSFORM_UNSCALED,
  // The transform shrinks paint, not the layout/overflow box. Clip only that
  // excess unscaled geometry; inner pre/table viewports still scroll normally.
  overflow: "clip",
  height: "var(--matrix-transcript-frame-height, auto)",
};
const CONTENT_COMMON = {
  display: "flow-root",
  minWidth: 0,
  boxSizing: "border-box",
} as CSSProperties;
const CONTENT_SCALED = {
  "--cowboy-ui-unit": "var(--matrix-transcript-layout-unit, 1rem)",
  "--cowboy-desktop-size-unit": "var(--matrix-transcript-layout-unit, 16px)",
  "--cowboy-font-scale": "1",
} as CSSProperties;

function contentStyle(
  context: TranscriptScaleContextValue,
  shrink: boolean,
  kind: MarkdownKind,
): CSSProperties {
  const base: CSSProperties = {
    ...CONTENT_COMMON,
    fontSize: readingSize(context.surface, kind),
    lineHeight: 1.6,
  };
  if (context.mode === "native") return base;
  const fallback = { ...base, ...CONTENT_SCALED };
  if (isUnscaled(context.scale)) return fallback;
  // Pass concrete numeric values directly instead of var(--matrix-transcript-zoom, var(--cowboy-transcript-zoom))
  // inside transform/zoom/calc-division: Apple WebKit can skip invalidating
  // transform:scale(var(...)) when a root custom property changes, leaving the
  // widened layout box unscaled and clipped at the right edge. Both zoom and
  // transform scale viewport units (`vw`), so pre-divide the 80vw table-cell
  // measure to keep one cell capped at 80% of the visual viewport.
  const tableCellVw = `${Number((80 / context.scale).toFixed(4))}vw`;
  const scaledBase = {
    ...fallback,
    "--matrix-table-cell-vw": tableCellVw,
  } as CSSProperties;
  if (context.mode === "zoom") return { ...scaledBase, zoom: context.scale };
  const invFactor = Number((1 / context.scale).toFixed(6));
  const invPercent = `${Number((100 / context.scale).toFixed(4))}%`;
  return {
    ...scaledBase,
    transform: `scale(${context.scale})`,
    transformOrigin: "top left",
    ...(shrink
      ? {
          width: "max-content",
          maxWidth: `calc(max(0px, var(${COLUMN_WIDTH}, 100vw) - 2 * var(${USER_PADDING}, 10px) - 2px) * ${invFactor})`,
        }
      : { width: invPercent }),
  };
}

type MarkdownKind = "message" | "thought" | "note";
function readingSize(surface: "desktop" | "mobile", kind: MarkdownKind): string {
  const desktop = surface === "desktop";
  if (kind === "thought") return desktop ? UI_TYPE.md : glyphSize(13.5);
  if (kind === "note" && !desktop) return glyphSize(13);
  return desktop ? UI_TYPE.lg : glyphSize(16);
}

const FRAME_HEIGHT = "--matrix-transcript-frame-height";
const FRAME_WIDTH = "--matrix-transcript-frame-width";

export function syncFrameSize(
  outer: HTMLElement,
  inner: HTMLElement,
  shrink: boolean,
  scale: number,
): void {
  measureFrameSize(outer, inner, shrink, scale)();
}

function measureFrameSize(outer: HTMLElement, inner: HTMLElement, shrink: boolean, scale: number) {
  const height = inner.offsetHeight;
  const width = shrink ? inner.offsetWidth : 0;
  const setSize = (property: string, size: number): void => {
    if (size <= 0) return;
    const next = scaledPx(size, scale);
    if (outer.style.getPropertyValue(property) !== next) outer.style.setProperty(property, next);
  };
  return () => {
    setSize(FRAME_HEIGHT, height);
    if (shrink) setSize(FRAME_WIDTH, width);
  };
}

/** Measure committed text before the parent reader restores its anchor.
 * Observe later intrinsic changes (lazy Markdown, fonts, images, resize)
 * separately, using the current layout rather than a stale observer entry.
 */
function useScaledFrame(
  transform: boolean,
  shrink: boolean,
  scale: number,
  frame: RefObject<HTMLDivElement | null>,
  content: RefObject<HTMLDivElement | null>,
  text: string,
): void {
  const scaleRef = useRef(scale);
  scaleRef.current = scale;
  useLayoutEffect(() => {
    const outer = frame.current;
    const inner = content.current;
    if (!transform || !outer || !inner) return;
    const stop = observeBox(inner, () => measureFrameSize(outer, inner, shrink, scaleRef.current));
    return () => {
      stop();
      outer.style.removeProperty(FRAME_HEIGHT);
      outer.style.removeProperty(FRAME_WIDTH);
    };
  }, [transform, shrink, frame, content]);
  useLayoutEffect(() => {
    const outer = frame.current;
    const inner = content.current;
    if (transform && outer && inner) syncFrameSize(outer, inner, shrink, scale);
  }, [transform, shrink, scale, frame, content, text]);
}

/** Scale exactly one stable Markdown chunk (including its source fallback).
 * Outside a Transcript, Markdown keeps its caller-owned typography. Do not
 * use zoom on both the row and its rendered Markdown, or on nested renderers.
 */
export function TranscriptMarkdown({
  shrink = false,
  kind = "message",
  ...markdown
}: ComponentProps<typeof Markdown> & { shrink?: boolean; kind?: MarkdownKind }): React.JSX.Element {
  const context = useContext(TranscriptScaleContext);
  const frame = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLDivElement>(null);
  const scale = context?.scale ?? 1;
  const activeTransform = context?.mode === "transform" && !isUnscaled(scale);
  useScaledFrame(activeTransform, shrink, scale, frame, content, markdown.text);
  if (!context) return <Markdown {...markdown} />;
  return (
    <div
      ref={frame}
      data-transcript-markdown-frame={context.mode}
      style={
        context.mode === "transform"
          ? activeTransform
            ? shrink
              ? { ...FRAME_TRANSFORM, width: "var(--matrix-transcript-frame-width, auto)" }
              : FRAME_TRANSFORM
            : FRAME_TRANSFORM_UNSCALED
          : context.mode === "native"
            ? FRAME_NATIVE
            : FRAME_ZOOM
      }
    >
      <div
        ref={content}
        data-transcript-markdown-content
        style={contentStyle(context, shrink, kind)}
      >
        <Markdown {...markdown} />
      </div>
    </div>
  );
}
