import type { NavigationKind } from "./marks";
import type { ContinuityReport } from "./reporter";

export const BLANK_AFTER_MS = 1_000;

export interface BlankPagePort {
  now(): number;
  visible(): boolean;
  after(ms: number, callback: () => void): () => void;
  /** Known from commit marks, without touching the DOM. */
  marked(): boolean;
  /** Asked only when no mark answers. */
  painted(phase: "boot" | NavigationKind): boolean;
}

/** One check per boot and per settled navigation. A page that was hidden in
 * between is not judged. */
export function createBlankPageCheck(port: BlankPagePort, report: ContinuityReport) {
  let cancel: (() => void) | undefined;
  const drop = (): void => {
    cancel?.();
    cancel = undefined;
  };
  return {
    expect(phase: "boot" | NavigationKind): void {
      drop();
      if (!port.visible()) return;
      const from = port.now();
      cancel = port.after(BLANK_AFTER_MS, () => {
        cancel = undefined;
        if (!port.visible() || port.marked() || port.painted(phase)) return;
        report("blank_page", {
          phase,
          elapsed_ms: Math.round((port.now() - from) / 100) * 100,
        });
      });
    },
    drop,
  };
}

const PAINT =
  "svg, img, canvas, video, iframe, button, input, textarea, [contenteditable], " +
  "[role='status'], [role='progressbar'], .MuiSkeleton-root, .boot-shell";
const TEXT_NODES = 200;

/** Whether an element holds anything to look at. Structure only: no geometry
 * and no computed style, so it never makes the browser lay out. */
export function hasPaint(root: Element): boolean {
  if (root.querySelector(PAINT)) return true;
  const text = root.ownerDocument.createTreeWalker(root, 4 /* SHOW_TEXT */);
  for (let seen = 0; seen < TEXT_NODES && text.nextNode(); seen += 1)
    if (text.currentNode.nodeValue?.trim()) return true;
  return false;
}
