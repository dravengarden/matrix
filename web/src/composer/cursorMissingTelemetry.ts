import { ViewPlugin, EditorView } from "@codemirror/view";
import type { CodeMirror } from "@replit/codemirror-vim";
import { isMac } from "../platform";
import { recordUiAnomaly } from "../uiTelemetry";
import { VIM_NATIVE_CARET_CLASS } from "../desktop/vim/vimCursorOwnership";

export type CursorTransition =
  | "send"
  | "session_switch"
  | "pane_switch"
  | "overlay_close"
  | "window_focus"
  | "mode_change"
  | "host_swap"
  | "other";
type CursorMode = "normal" | "visual" | "insert" | "off" | "unknown";
type CursorOwner = "content" | "sink" | "other";

export interface CursorObservation {
  owner: CursorOwner;
  mode: CursorMode;
  nativeCaret: boolean;
  nativeSelection: boolean;
  vimPiece: boolean;
  nativeClass: boolean;
  focusedClass: boolean;
  empty: boolean;
}

export function cursorMissing(sample: CursorObservation): boolean {
  // A native range selection intentionally replaces the collapsed caret.
  return !sample.nativeCaret && !sample.nativeSelection && !sample.vimPiece;
}

export const TRANSITION_SETTLE_MS = 300;
export const COMPOSITION_QUIET_MS = 1_200;

/** Shared across remounts: at most one incident per minute per page. */
export class CursorMissingRate {
  private last = -Infinity;
  canAdmit(now: number): boolean {
    return now - this.last >= 60_000;
  }
  admit(now: number): boolean {
    if (!this.canAdmit(now)) return false;
    this.last = now;
    return true;
  }
}

const rate = new CursorMissingRate();
const trackers = new WeakMap<EditorView, CursorMonitor>();
const lastFocused = new WeakMap<Document, { session?: string; root: WeakRef<HTMLElement> }>();

export function noteCursorTransition(view: EditorView, kind: CursorTransition): void {
  trackers.get(view)?.schedule(kind);
}

function modeOf(view: EditorView, sink: HTMLElement | null): CursorMode {
  if (!sink) return "off";
  // getCM(view) reads this adapter slot. Type-only import keeps the
  // optional Vim runtime lazy; inspect live mode, not the sink's potentially
  // stale data attribute (a missing mode callback is one of the hypotheses).
  const vim = (view as EditorView & { cm?: CodeMirror }).cm?.state.vim;
  if (!vim) return "unknown";
  return vim.insertMode ? "insert" : vim.visualMode ? "visual" : "normal";
}

function hasHeight(rect: DOMRect | null): boolean {
  return !!rect && rect.height > 0;
}

function nativeGeometry(view: EditorView): { nativeCaret: boolean; nativeSelection: boolean } {
  const none = { nativeCaret: false, nativeSelection: false };
  const selection = view.dom.ownerDocument.getSelection();
  if (
    !selection?.rangeCount ||
    !view.contentDOM.contains(selection.anchorNode) ||
    !view.contentDOM.contains(selection.focusNode)
  )
    return none;
  if (!selection.isCollapsed) return { ...none, nativeSelection: true };
  const anchor = selection.anchorNode;
  const element = anchor instanceof Element ? anchor : anchor?.parentElement;
  if (!element || element.closest('[contenteditable="false"]')) return none;
  const style = getComputedStyle(element);
  if (
    style.caretColor === "transparent" ||
    /^rgba\(.*,[\s]*0(?:\.0+)?\)$/.test(style.caretColor) ||
    style.visibility !== "visible"
  )
    return none;
  const rect = selection.getRangeAt(0).getBoundingClientRect();
  // Chrome reports no collapsed Range rect on a BR-only line, and WebKitGTK
  // can keep the Selection at a line element boundary even after typing, with
  // no Range rect despite a visibly painted caret. For these element anchors
  // use the exact logical caret geometry, not a box or a Selection write.
  if (!hasHeight(rect) && anchor instanceof Element && element.closest(".cm-line")) {
    try {
      if (
        anchor &&
        view.posAtDOM(anchor, selection.anchorOffset) === view.state.selection.main.head
      ) {
        const coords = view.coordsAtPos(view.state.selection.main.head);
        if (coords && coords.bottom > coords.top) return { ...none, nativeCaret: true };
      }
    } catch {
      // A detached/unmappable DOM anchor is not evidence of a native caret.
    }
  }
  return { ...none, nativeCaret: hasHeight(rect) };
}

function visibleVimPiece(root: HTMLElement): boolean {
  if (root.dataset?.vimEmpty === "true") {
    const line = root.querySelector(".cm-content > .cm-line");
    if (line) {
      const block = getComputedStyle(line, "::before");
      if (
        block.content === '""' &&
        block.visibility === "visible" &&
        Number.parseFloat(block.width) > 0 &&
        Number.parseFloat(block.height) > 0
      )
        return true;
    }
  }
  const layer = root.querySelector<HTMLElement>(".cm-vimCursorLayer");
  if (!layer || getComputedStyle(layer).display === "none") return false;
  return Array.from(layer.children).some((piece) => {
    const rect = piece.getBoundingClientRect();
    const style = getComputedStyle(piece);
    return (
      rect.width > 0 &&
      rect.height > 0 &&
      style.visibility === "visible" &&
      Number(style.opacity) > 0
    );
  });
}

/** One deferred read per settled transition; no selection, focus or paint writes. */
export class CursorMonitor {
  private frame: number | undefined;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private transition: CursorTransition = "other";
  private transitionAt = 0;
  private pendingFromComposition = false;
  private readonly doc: Document;
  private readonly overlay: MutationObserver;
  private covered = false;

  constructor(
    private readonly view: EditorView,
    private readonly session?: string,
  ) {
    this.doc = view.dom.ownerDocument;
    trackers.set(view, this);
    this.covered = this.overlayActive();
    this.overlay = new MutationObserver(() => {
      const covered = this.overlayActive();
      if (this.covered && !covered) this.schedule("overlay_close");
      this.covered = covered;
    });
    this.overlay.observe(this.doc.documentElement, {
      attributes: true,
      attributeFilter: ["data-desktop-overlay-active"],
    });
    this.doc.addEventListener("focusin", this.onFocus);
    this.doc.addEventListener("visibilitychange", this.onVisibility);
    view.contentDOM.addEventListener("compositionstart", this.onCompositionStart, {
      passive: true,
    });
    view.contentDOM.addEventListener("beforeinput", this.onBeforeInput, { passive: true });
    view.contentDOM.addEventListener("compositionend", this.onCompositionEnd);
    this.doc.defaultView?.addEventListener("focus", this.onWindowFocus);
    this.schedule("other");
  }

  private overlayActive(): boolean {
    return !!this.doc.documentElement.getAttribute("data-desktop-overlay-active");
  }

  private owner(active: Element | null): CursorOwner | null {
    if (active === this.view.contentDOM) return "content";
    if (active?.matches("[data-vim-command-sink]") && this.view.dom.contains(active)) return "sink";
    // A focus perimeter can survive a failed handoff to the real editor.
    const region = this.view.dom.closest("[data-desktop-region='prompt.composer']");
    if (active && (active === this.view.dom || active === region)) return "other";
    return null;
  }

  private readonly onFocus = (event: FocusEvent): void => {
    if (!this.owner(this.doc.activeElement)) return;
    const last = lastFocused.get(this.doc);
    const previous = event.relatedTarget instanceof Element ? event.relatedTarget : null;
    const previousRegion = previous?.closest("[data-desktop-region]");
    const region = this.view.dom.closest("[data-desktop-region]");
    let kind: CursorTransition = "other";
    if (last && last.session !== this.session) kind = "session_switch";
    else if (last && last.root.deref() !== this.view.dom && last.session === this.session)
      kind = "host_swap";
    else if (previousRegion && previousRegion !== region) kind = "pane_switch";
    else if (this.covered) kind = "overlay_close";
    lastFocused.set(this.doc, {
      ...(this.session !== undefined ? { session: this.session } : {}),
      root: new WeakRef(this.view.dom),
    });
    // The focus handoff in an already-recorded mode change is the same
    // transition, not a second anonymous focus.
    if (
      kind !== "other" ||
      performance.now() - this.transitionAt > 300 ||
      (this.frame === undefined && this.timer === undefined)
    )
      this.schedule(kind);
  };

  private readonly onCompositionStart = (): void => {
    // Active composition cancels any deferred post-composition read; the new
    // composition's own compositionend will reschedule once typing settles.
    if (this.pendingFromComposition) this.cancel();
  };

  private readonly onBeforeInput = (): void => {
    // Keep pushing post-composition cursor checks behind active typing bursts
    // so forced style/layout reads never run between keystrokes.
    if (this.pendingFromComposition) {
      this.schedule("mode_change", COMPOSITION_QUIET_MS, true);
    }
  };

  private readonly onCompositionEnd = (): void =>
    this.schedule("mode_change", COMPOSITION_QUIET_MS, true);

  private readonly onWindowFocus = (): void => this.schedule("window_focus");

  private readonly onVisibility = (): void => {
    if (!this.doc.hidden) this.schedule("window_focus");
  };

  schedule(kind: CursorTransition, delayMs = TRANSITION_SETTLE_MS, fromComposition = false): void {
    if (!this.owner(this.doc.activeElement)) return;
    this.transition = kind;
    this.transitionAt = performance.now();
    this.cancel();
    this.pendingFromComposition = fromComposition;
    this.frame = requestAnimationFrame(() => {
      this.frame = undefined;
      this.timer = setTimeout(() => {
        this.timer = undefined;
        this.pendingFromComposition = false;
        this.inspect();
      }, delayMs);
    });
  }

  private inspect(): void {
    const { view, doc } = this;
    const owner = this.owner(doc.activeElement);
    if (
      !owner ||
      !view.dom.isConnected ||
      view.state.readOnly ||
      !view.state.facet(EditorView.editable) ||
      !doc.hasFocus() ||
      doc.hidden ||
      this.overlayActive() ||
      !rate.canAdmit(performance.now())
    )
      return;
    const sink = view.dom.querySelector<HTMLElement>("[data-vim-command-sink]");
    // Native composition may deliberately use a marked range rather than a
    // caret. A stuck sink is still suspicious, so only skip editable IME.
    if (owner === "content" && view.compositionStarted) return;
    const mode = modeOf(view, sink);
    const sample: CursorObservation = {
      owner,
      mode,
      ...(owner === "content" && (!sink || mode === "insert")
        ? nativeGeometry(view)
        : { nativeCaret: false, nativeSelection: false }),
      vimPiece: owner !== "other" && visibleVimPiece(view.dom),
      nativeClass: view.dom.classList.contains(VIM_NATIVE_CARET_CLASS),
      focusedClass: view.dom.classList.contains("cm-focused"),
      empty: view.state.doc.length === 0,
    };
    if (!cursorMissing(sample) || !rate.admit(performance.now())) return;
    recordUiAnomaly(
      "richtext",
      "richtext.anomaly.cursor_missing",
      "Focused composer has no measurable cursor",
      {
        surface: "desktop",
        platform: isMac ? "macos" : "web",
        vim: !!sink,
        vim_mode: sample.mode,
        owner: sample.owner,
        cm_vim_native_caret: sample.nativeClass,
        cm_focused: sample.focusedClass,
        doc_empty: sample.empty,
        transition: this.transition,
        ms_since_transition: Math.round(performance.now() - this.transitionAt),
      },
    );
  }

  private cancel(): void {
    if (this.frame !== undefined) cancelAnimationFrame(this.frame);
    if (this.timer !== undefined) clearTimeout(this.timer);
    this.frame = this.timer = undefined;
    this.pendingFromComposition = false;
  }

  destroy(): void {
    this.cancel();
    trackers.delete(this.view);
    this.overlay.disconnect();
    this.doc.removeEventListener("focusin", this.onFocus);
    this.doc.removeEventListener("visibilitychange", this.onVisibility);
    this.view.contentDOM.removeEventListener("compositionstart", this.onCompositionStart);
    this.view.contentDOM.removeEventListener("beforeinput", this.onBeforeInput);
    this.view.contentDOM.removeEventListener("compositionend", this.onCompositionEnd);
    this.doc.defaultView?.removeEventListener("focus", this.onWindowFocus);
  }
}

export function cursorMissingExtension(session?: string) {
  return ViewPlugin.define((view) => new CursorMonitor(view, session));
}
