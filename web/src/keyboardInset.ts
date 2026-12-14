import type { SurfaceInput } from "./surface/profile";
import { useEffect, useRef, useState } from "react";
import {
  inferKeyboardOpen,
  isStrayDocumentScroll,
  isUnreliableVisualViewport,
  keyboardCoverOverlap,
  fixedLayoutHeight,
  paintedLayoutHeight,
  shouldLearnKeyboardFreeBaseline,
  visualViewportBox,
} from "./keyboardGeometry.ts";
import { isMobileEditorFocusTransferPending } from "./composer/mobileComposerFocus";
import { isNativeShell } from "./nativeShell";
import { reportKeyboardInsetSample } from "./sheetKeyboardDiagnostics";

export const KEYBOARD_INSET_CHANGED_EVENT = "cowboy:keyboard-inset-changed";

// Publish the on-screen keyboard's overlap of the layout viewport as the
// `--kb-inset` CSS var (px). Browser/PWA surfaces use it to clear the keyboard
// and the iOS-native accessory / IME-candidate bar. The Tauri shell skips it
// because its native layer already resizes the WKWebView.
//
// Why visualViewport, not `interactive-widget=resizes-content` alone: iOS Safari
// doesn't reliably shrink the LAYOUT viewport for the keyboard, and never for
// that extra bar, so the painted page can stay full height and the keyboard
// chrome covers the bottom. Measure the painted html/#root box against
// visualViewport.height. window.innerHeight is not that box: it often stays on
// the pre-keyboard layout after resizes-content or Safari's compact URL bar
// have already shortened the page, and padding from that stale height leaves
// a lavender band above chrome that is already outside the webview.
//
// Imperative (sets the CSS var, no React state) so the keyboard's open/close
// animation doesn't re-render the tree every frame; a rAF coalesces bursts.
export function useKeyboardInset(input?: SurfaceInput): void {
  useEffect(() => installKeyboardInset(input), [input]);
}

export function installKeyboardInset(input?: SurfaceInput): (() => void) | undefined {
  // Hybrid desktops and unprofiled mobile fixtures still need the touch path.
  // Changing profiles runs the previous cleanup, restoring CSS defaults.
  if (input === "keyboard-pointer") return undefined;
  // In the native shell the WebView itself is resized for the keyboard (the
  // Capacitor resize:native model — CowboyNativeTweaks.mm shrinks the WKWebView
  // frame), so the native side ALREADY lifts the composer clear of the keyboard.
  // visualViewport ALSO reports the overlap inside WKWebView (it fires here,
  // unlike `interactive-widget`), so publishing --kb-inset on top would lift the
  // composer a SECOND time → a keyboard-height blank gap between the composer and
  // the keyboard (observed on device). Native resize is the sole avoidance in the
  // shell; --kb-inset stays 0 so `bottom/pb: var(--kb-inset, 0px)` collapse to the
  // native-resized bottom. Browser surfaces continue to use visualViewport.
  if (isNativeShell()) return pinNativeDocumentScroll();
  const vv = globalThis.visualViewport;
  if (!vv) return undefined;
  const root = globalThis.document.documentElement;
  const doc = globalThis.document;
  let raf = 0;
  let timers: number[] = [];
  let poll = 0;
  let pendingCoverBox = false;
  const measurement = keyboardMeasurement(doc, vv);
  const { apply } = measurement;
  const flush = (): void => {
    const updateCoverBox = pendingCoverBox;
    pendingCoverBox = false;
    raf = 0;
    apply(updateCoverBox);
  };
  const applyNow = (): void => {
    pendingCoverBox = true;
    if (raf === 0) raf = globalThis.requestAnimationFrame(flush);
  };
  const applyScroll = (): void => {
    // Inner sheet scrolling pans visualViewport on iOS. Re-measure the
    // keyboard inset, but keep the cover pinned so Title/actions do not
    // fight the form scroller every frame.
    if (raf === 0) raf = globalThis.requestAnimationFrame(flush);
  };
  const clearTimers = (): void => {
    for (const t of timers) globalThis.clearTimeout(t);
    timers = [];
  };
  // iOS fires visualViewport `resize` DURING the keyboard's open/close
  // animation, but the FINAL settled frame is routinely missed — leaving
  // --kb-inset at a mid-animation (often near-zero) value. A sheet that opens
  // and focuses its field then renders its footer BEHIND the keyboard until the
  // next event (the "float bar only appears once you start typing" bug). So on a
  // keyboard-changing event re-measure NOW and again after the animation settles
  // (~120/300/550ms). focusin/focusout also re-measure: focusing a field is what
  // raises the keyboard, and its resize can land before the field settles.
  const schedule = (): void => {
    applyNow();
    clearTimers();
    timers = [120, 300, 550].map((d) =>
      globalThis.setTimeout(() => apply(true), d)
    );
  };
  // Poll WHILE a field is focused. iOS changes the keyboard's height — the
  // IME candidate / predictive bar appearing or disappearing as you type, a
  // layout switch — WITHOUT reliably firing a visualViewport `resize`, so
  // --kb-inset goes stale (too big) and the cover sheet sits with a gap above the
  // keyboard ("还是有一定概率出现"). A 300ms re-measure while focused self-corrects
  // any untracked change; the change-guard above keeps idle ticks free.
  const startPoll = (): void => {
    if (poll === 0) poll = globalThis.setInterval(() => apply(true), 300);
  };
  const stopPoll = (): void => {
    if (poll !== 0) {
      globalThis.clearInterval(poll);
      poll = 0;
    }
  };
  const onFocusIn = (): void => {
    schedule();
    startPoll();
  };
  const onFocusOut = (): void => {
    schedule();
    stopPoll();
  };
  // Rotation re-lays out the keyboard, and on iPad it can also re-dock or
  // re-merge a split one. useKeyboardOpen already listens to both of these;
  // this hook listened to visualViewport alone, so it depended on that one
  // event firing. Re-measuring is idempotent, so make the trigger symmetric.
  const onOrientation = (): void => {
    reportKeyboardInsetSample("orientation", { published_inset: measurement.inset() });
    schedule();
  };
  vv.addEventListener("resize", schedule);
  // `scroll` fires every scroll frame and never changes the keyboard height.
  vv.addEventListener("scroll", applyScroll);
  globalThis.addEventListener("resize", schedule);
  globalThis.addEventListener("orientationchange", onOrientation);
  doc.addEventListener("focusin", onFocusIn);
  doc.addEventListener("focusout", onFocusOut);
  schedule();
  // A field may already be focused before this effect mounts (the sheet auto-
  // focuses its editor on open).
  if (doc.activeElement !== null && doc.activeElement !== doc.body) startPoll();
  return () => {
    vv.removeEventListener("resize", schedule);
    vv.removeEventListener("scroll", applyScroll);
    globalThis.removeEventListener("resize", schedule);
    globalThis.removeEventListener("orientationchange", onOrientation);
    doc.removeEventListener("focusin", onFocusIn);
    doc.removeEventListener("focusout", onFocusOut);
    clearTimers();
    stopPoll();
    if (raf !== 0) globalThis.cancelAnimationFrame(raf);
    root.style.removeProperty("--kb-inset");
    root.style.removeProperty("--vv-height");
    root.style.removeProperty("--vv-offset");
  };
}

function keyboardMeasurement(doc: Document, vv: VisualViewport) {
  const root = doc.documentElement;
  let lastInset = -1;
  let lastVvHeight = -1;
  let lastVvOffset = -1;
  // Field diagnostics for the iPad split-keyboard band (PITFALLS #22). The
  // band outlives the 300ms poll and only clears on rotation, so the open
  // question is whether apply() keeps bailing on an unreliable reading (the
  // published value is then frozen) or keeps recomputing the SAME too-large
  // overlap (the inputs are stably wrong). One sample per unreliable episode
  // and a slow steady sample answer that without a per-tick log.
  let unreliableReported = false;
  let lastSteadySampleMs = 0;
  return {
    inset: () => lastInset,
    apply(updateCoverBox: boolean): void {
      // Keyboard overlap = how much of the painted page still sits *below*
      // the visual viewport. Subtract clamped offsetTop so a Safari pan to
      // keep the field on screen is not counted as cover; rubber-band
      // spikes are clamped and cannot inflate the inset.
      const rootHeight = doc.getElementById("root")?.clientHeight ?? 0;
      const layoutHeight = paintedLayoutHeight(
        globalThis.innerHeight,
        doc.documentElement.clientHeight,
        rootHeight,
      );
      if (isUnreliableVisualViewport(layoutHeight, vv.height)) {
        // Bailing LEAVES the previously published --kb-inset in place. Report
        // the first reading of each episode so a frozen band is visible as
        // such; resetting the latch below keeps a flapping viewport to one
        // sample per episode instead of one every poll tick.
        if (!unreliableReported) {
          unreliableReported = true;
          reportKeyboardInsetSample("unreliable-viewport", {
            layout_height: layoutHeight,
            published_inset: lastInset,
          });
        }
        return;
      }
      unreliableReported = false;
      // Cover sheets (New Session) are position:fixed against html's box,
      // which stays tall on Safari tabs. Pin them with --vv-* so Title
      // cannot pan off the top of a 100dvh cover. Do not follow
      // visualViewport.scroll: that fires while the form itself scrolls
      // and jumps the whole sheet (the New Session twitch).
      if (updateCoverBox) {
        const coverBox = visualViewportBox(
          fixedLayoutHeight(
            doc.documentElement.clientHeight,
            rootHeight,
            globalThis.innerHeight,
          ),
          vv.height,
          vv.offsetTop,
        );
        if (coverBox.height !== lastVvHeight) {
          lastVvHeight = coverBox.height;
          root.style.setProperty("--vv-height", `${String(coverBox.height)}px`);
        }
        if (coverBox.offset !== lastVvOffset) {
          lastVvOffset = coverBox.offset;
          root.style.setProperty("--vv-offset", `${String(coverBox.offset)}px`);
        }
      }
      // Do not add the iOS form accessory (∧ ∨ ✓) here. On PWA,
      // resizes-content already parks the painted page at the keyboard
      // top; the accessory sits below the visual viewport. Folding 44px
      // into --kb-inset left an empty band between the composer and the
      // bar. New Session clears that bar by being a cover sheet, not by
      // padding the whole app.
      // Safari tabs (not PWA/app): after resizes-content the painted box
      // already excludes the keyboard. visualViewport is then shorter by
      // the compact URL pill, often with offsetTop = 0. keyboardCoverOverlap
      // drops that chrome-sized remainder so we do not pad a lavender band
      // above matrix.stormbird.xyz. PWA remainder is ~0; native skips this.
      const overlap = keyboardCoverOverlap(
        layoutHeight,
        vv.height,
        vv.offsetTop,
      );
      // Only write on change — the focus poll below runs apply() every 300ms, and
      // a same-value setProperty would still be a needless style touch each tick.
      if (overlap !== lastInset) {
        const previous = lastInset;
        lastInset = overlap;
        root.style.setProperty("--kb-inset", `${String(overlap)}px`);
        globalThis.dispatchEvent(
          new CustomEvent(KEYBOARD_INSET_CHANGED_EVENT, {
            detail: { inset: overlap },
          }),
        );
        lastSteadySampleMs = Date.now();
        reportKeyboardInsetSample("inset-change", {
          layout_height: layoutHeight,
          published_inset: overlap,
          previous_inset: previous,
        });
        return;
      }
      // The poll re-measured and agreed. Sample that rarely: it is the only
      // evidence that a standing band is a live recomputation rather than a
      // value nothing is touching any more.
      const now = Date.now();
      if (overlap > 0 && now - lastSteadySampleMs >= 5000) {
        lastSteadySampleMs = now;
        reportKeyboardInsetSample("inset-steady", {
          layout_height: layoutHeight,
          published_inset: overlap,
        });
      }
    },
  };
}

// The native shell's document never scrolls (html/body overflow:hidden; the
// WKWebView frame itself shrinks for the keyboard). WebKit's focus reveal can
// still set the document scroll view's contentOffset programmatically while
// that frame animates, which UIScrollView does not clamp: a physical iPhone
// left the Create cover painted 228px down with scrollY = -228 and blank page
// above it, the footer behind the keyboard (2026-10-06). Return the document
// to its rest offset whenever it strays; inner scrollers are unaffected
// because their scroll events do not reach window.
function pinNativeDocumentScroll(): () => void {
  const vv = globalThis.visualViewport;
  const doc = globalThis.document;
  let raf = 0;
  let timers: number[] = [];
  const pin = (): void => {
    raf = 0;
    if (isStrayDocumentScroll(globalThis.scrollX, globalThis.scrollY)) {
      globalThis.scrollTo(0, 0);
    }
  };
  const pinNow = (): void => {
    if (raf === 0) raf = globalThis.requestAnimationFrame(pin);
  };
  // The reveal can land after the keyboard animation without a further
  // scroll event reaching the page, so also re-check once it settles.
  const schedule = (): void => {
    pinNow();
    for (const t of timers) globalThis.clearTimeout(t);
    timers = [120, 300, 550, 900].map((d) => globalThis.setTimeout(pin, d));
  };
  globalThis.addEventListener("scroll", pinNow);
  globalThis.addEventListener("resize", schedule);
  vv?.addEventListener("resize", schedule);
  vv?.addEventListener("scroll", pinNow);
  doc.addEventListener("focusin", schedule);
  doc.addEventListener("focusout", schedule);
  pinNow();
  return () => {
    globalThis.removeEventListener("scroll", pinNow);
    globalThis.removeEventListener("resize", schedule);
    vv?.removeEventListener("resize", schedule);
    vv?.removeEventListener("scroll", pinNow);
    doc.removeEventListener("focusin", schedule);
    doc.removeEventListener("focusout", schedule);
    for (const t of timers) globalThis.clearTimeout(t);
    if (raf !== 0) globalThis.cancelAnimationFrame(raf);
  };
}

function hasEditableFocus(doc: Document): boolean {
  const active = doc.activeElement;
  if (!(active instanceof Element)) return false;
  return active.matches("input, textarea, [contenteditable='true']") ||
    active.closest("[contenteditable='true']") !== null;
}

// The keyboard-free viewport height, shared by every useKeyboardOpen. Each
// hook used to learn it on mount; one mounted while the keyboard was already
// up (a sheet's footer that appears when its field gains focus) learned the
// keyboard-sized height and reported the keyboard closed. That is fatal where
// the host resizes the layout viewport too (the native shell), because only
// the baseline can reveal the keyboard there. Seeded at startup, before any
// field can hold focus, and kept in step by every instance.
let sharedKeyboardFreeHeight = 0;

function seedKeyboardFreeHeight(): void {
  const vv = globalThis.visualViewport;
  const doc = globalThis.document;
  if (!vv || !doc || sharedKeyboardFreeHeight !== 0 || hasEditableFocus(doc)) return;
  const layoutHeight = globalThis.innerHeight;
  if (isUnreliableVisualViewport(layoutHeight, vv.height)) return;
  sharedKeyboardFreeHeight = Math.max(layoutHeight, vv.height);
}
seedKeyboardFreeHeight();

/** Test seam: the shared keyboard-free height. */
export function keyboardFreeHeightForTest(): number {
  return sharedKeyboardFreeHeight;
}

// Reactive "is the on-screen keyboard open?" — true when it overlaps the layout
// viewport by more than a flicker threshold. Drives the compose sheet's
// full-screen ↔ content-height switch: full-screen while typing, snug when the
// keyboard is dismissed (no stranded bar over an empty canvas). Re-measures on
// the same signals as useKeyboardInset, incl. focus changes + the settle timers,
// so it flips the moment the keyboard finishes animating.
export function useKeyboardOpen(): boolean {
  const [open, setOpen] = useState(false);
  const baselineHeightRef = useRef(0);
  useEffect(() => {
    const vv = globalThis.visualViewport;
    if (!vv) return undefined;
    const doc = globalThis.document;
    let raf = 0;
    let timers: number[] = [];
    let poll = 0;
    const apply = (): void => {
      raf = 0;
      const layoutHeight = globalThis.innerHeight;
      const visualHeight = vv.height;
      if (isUnreliableVisualViewport(layoutHeight, visualHeight)) return;
      const editableFocused = hasEditableFocus(doc);
      const visibleHeight = Math.min(layoutHeight, visualHeight);
      if (baselineHeightRef.current === 0) {
        baselineHeightRef.current = sharedKeyboardFreeHeight ||
          Math.max(layoutHeight, visualHeight);
      }
      const next = inferKeyboardOpen({
        layoutHeight,
        visualHeight,
        baselineHeight: baselineHeightRef.current,
        editableFocused,
      }) || isMobileEditorFocusTransferPending();
      setOpen(next);
      // Never learn the shrunken keyboard viewport as the baseline. Expand →
      // collapse remounts the editor and drops focus for a frame; treating
      // that keyboard-sized height as the new rest height makes later
      // focused frames look like "keyboard closed". Rotation reseeds below.
      if (
        !editableFocused && !next &&
        shouldLearnKeyboardFreeBaseline(
          baselineHeightRef.current,
          visibleHeight,
        )
      ) {
        baselineHeightRef.current = visibleHeight;
      } else if (next || editableFocused) {
        baselineHeightRef.current = Math.max(
          baselineHeightRef.current,
          visibleHeight,
        );
      }
      if (!editableFocused && !next) {
        sharedKeyboardFreeHeight = baselineHeightRef.current;
      }
    };
    const applyNow = (): void => {
      if (raf === 0) raf = globalThis.requestAnimationFrame(apply);
    };
    const clearTimers = (): void => {
      for (const t of timers) globalThis.clearTimeout(t);
      timers = [];
    };
    const schedule = (): void => {
      applyNow();
      clearTimers();
      timers = [120, 300, 550].map((d) => globalThis.setTimeout(apply, d));
    };
    const startPoll = (): void => {
      if (poll === 0) poll = globalThis.setInterval(apply, 250);
    };
    const stopPoll = (): void => {
      if (poll !== 0) {
        globalThis.clearInterval(poll);
        poll = 0;
      }
    };
    const onFocusIn = (): void => {
      schedule();
      startPoll();
    };
    const onFocusOut = (): void => {
      schedule();
      stopPoll();
    };
    const onOrientation = (): void => {
      baselineHeightRef.current = 0;
      sharedKeyboardFreeHeight = 0;
      schedule();
    };
    vv.addEventListener("resize", schedule);
    vv.addEventListener("scroll", applyNow);
    globalThis.addEventListener("resize", schedule);
    globalThis.addEventListener("orientationchange", onOrientation);
    doc.addEventListener("focusin", onFocusIn);
    doc.addEventListener("focusout", onFocusOut);
    schedule();
    if (hasEditableFocus(doc)) startPoll();
    return () => {
      vv.removeEventListener("resize", schedule);
      vv.removeEventListener("scroll", applyNow);
      globalThis.removeEventListener("resize", schedule);
      globalThis.removeEventListener("orientationchange", onOrientation);
      doc.removeEventListener("focusin", onFocusIn);
      doc.removeEventListener("focusout", onFocusOut);
      clearTimers();
      stopPoll();
      if (raf !== 0) globalThis.cancelAnimationFrame(raf);
    };
  }, []);
  return open;
}
