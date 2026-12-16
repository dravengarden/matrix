/** The browser's minimum font size is not specified by the CSS zoom
 * algorithm. Blink clamps the authored font before zoom; WebKit can clamp
 * the *zoomed* font instead (e.g. 50% and 55% both paint at the minimum).
 * A logical font floor may apply even with the explicit minimum preference
 * set to zero. Choose by actual layout, never by User-Agent.
 */
export function zoomClampsTranscriptText(doc: Document): boolean {
  const view = doc.defaultView;
  if (!view || !doc.body) return false;
  const probe = doc.createElement("span");
  probe.dataset.cowboyTranscriptScaleProbe = "";
  probe.style.cssText =
    "position:fixed;left:0;top:0;visibility:hidden;white-space:nowrap;font:12px monospace;zoom:1";
  probe.textContent = "MMMMMMMMMMMMMMMM";
  doc.body.append(probe);
  try {
    const range = doc.createRange();
    range.selectNodeContents(probe);
    const before = range.getBoundingClientRect().width;
    const baseSize = parseFloat(view.getComputedStyle(probe).fontSize);
    probe.style.setProperty("zoom", "0.5");
    const after = range.getBoundingClientRect().width;
    const zoomSize = parseFloat(view.getComputedStyle(probe).fontSize);
    // CSSOM exposes the unzoomed font size. In WebKit with a font floor,
    // this grows when zoom shrinks. The Range additionally covers engines
    // that report the authored size despite clamping (or ignoring zoom).
    return zoomSize > baseSize + 0.1 || (before > 0 && Math.abs(after / before - 0.5) > 0.08);
  } finally {
    probe.remove();
  }
}

export function nativeFontClampsTranscriptText(doc: Document, targetPx: number): boolean {
  const view = doc.defaultView;
  if (!view || !doc.body) return false;
  const probe = doc.createElement("span");
  probe.dataset.cowboyTranscriptScaleProbe = "";
  probe.style.cssText =
    "position:fixed;left:0;top:0;visibility:hidden;white-space:nowrap;font:16px monospace;zoom:1";
  probe.textContent = "MMMMMMMMMMMMMMMM";
  doc.body.append(probe);
  try {
    const range = doc.createRange();
    range.selectNodeContents(probe);
    const before = range.getBoundingClientRect().width;
    probe.style.setProperty("font-size", `${targetPx}px`);
    const after = range.getBoundingClientRect().width;
    const size = parseFloat(view.getComputedStyle(probe).fontSize);
    return size > targetPx + 0.1 || (before > 0 && Math.abs(after / before - targetPx / 16) > 0.08);
  } finally {
    probe.remove();
  }
}

export type TranscriptScaleMode = "inactive" | "native" | "zoom" | "transform";

export function minTranscriptMarkdownFontPx(surface: "desktop" | "mobile", scale: number): number {
  return surface === "desktop" ? 11.5 * (scale / 0.65) : 16 * scale * (11.5 / 13.5);
}

export function resolveTranscriptScaleMode(
  doc: Document | null | undefined,
  surface: "desktop" | "mobile",
  scale: number,
  publishedMode: TranscriptScaleMode,
): "native" | "zoom" | "transform" {
  if (
    Math.abs(scale - 1) < 1e-4 ||
    !doc ||
    !nativeFontClampsTranscriptText(doc, minTranscriptMarkdownFontPx(surface, scale))
  ) {
    return "native";
  }
  return publishedMode === "transform" ? "transform" : "zoom";
}
export interface TranscriptScaleState {
  readonly mode: TranscriptScaleMode;
  readonly scale: number;
}
let state: TranscriptScaleState = { mode: "inactive", scale: 1 };
const listeners = new Set<() => void>();

export const transcriptScaleStore = {
  get: (): TranscriptScaleState => state,
  subscribe(listener: () => void): () => void {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  },
};

/** Publish on the document, before the reader's first paint. The layout unit
 * inside a scaled Markdown subtree is its 100% value, not the already-scaled
 * UI unit (which would make nested icons and controls scale twice).
 */
export function publishTranscriptScale(root: HTMLElement, zoom: string): void {
  root.style.setProperty("--matrix-transcript-zoom", zoom);
  root.style.setProperty("--cowboy-transcript-zoom", zoom);
  root.style.setProperty("--matrix-transcript-layout-unit", "16px");
  const doc = root.ownerDocument;
  if (!doc.defaultView || !doc.body) return;
  const parsed = Number(zoom);
  const scale = Number.isFinite(parsed) && parsed > 0 ? parsed : 1;
  if (state.mode !== "inactive" && state.scale === scale) return;
  const mode: TranscriptScaleMode = zoomClampsTranscriptText(doc) ? "transform" : "zoom";
  if (state.mode === mode && state.scale === scale) return;
  state = { mode, scale };
  for (const listener of listeners) listener();
}
