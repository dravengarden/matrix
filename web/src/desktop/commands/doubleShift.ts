import { useEffect, useRef, useSyncExternalStore } from "react";
import { readDualStorage, writeDualStorage } from "../../storageCompat";
import { createStageStore, stageStorage } from "../stage/deviceLocalStore";
import { exclusiveLayers } from "./desktopKeyOwnership";
import { remoteViewerOwnsKey } from "./desktopShortcutScope";
import { popupOwnsKeys } from "./hintTargets";
import { desktopCompositionActive } from "./keyIntent";

/** Longest press that still counts as a tap, and longest gap between taps. */
export const DOUBLE_SHIFT_MS = 300;

type ShiftStroke = Pick<
  KeyboardEvent,
  "key" | "code" | "repeat" | "ctrlKey" | "metaKey" | "altKey" | "timeStamp"
>;

function isShift(event: Pick<KeyboardEvent, "key" | "code">): boolean {
  // An idle CJK input source can relabel `key`; the physical code survives.
  return event.key === "Shift" || event.code === "ShiftLeft" || event.code === "ShiftRight";
}

/**
 * Recognizes two clean Shift taps. Anything else in between (another key, a
 * modifier, a hold, a pointer press or a composition) starts over, so typing
 * capitals and extending a selection never trigger it. It only observes:
 * the input method and the editor still receive every Shift.
 */
export function createDoubleShift() {
  let pressedAt: number | null = null;
  let tappedAt: number | null = null;
  const reset = (): void => {
    pressedAt = null;
    tappedAt = null;
  };
  return {
    reset,
    down(event: ShiftStroke): void {
      if (
        !isShift(event) ||
        event.repeat ||
        event.ctrlKey ||
        event.metaKey ||
        event.altKey ||
        pressedAt !== null
      ) {
        reset();
        return;
      }
      if (tappedAt !== null && event.timeStamp - tappedAt > DOUBLE_SHIFT_MS) tappedAt = null;
      pressedAt = event.timeStamp;
    },
    /** True when this release completes the second tap. */
    up(event: ShiftStroke): boolean {
      if (!isShift(event) || pressedAt === null || event.timeStamp - pressedAt > DOUBLE_SHIFT_MS) {
        reset();
        return false;
      }
      const second = tappedAt !== null;
      pressedAt = null;
      tappedAt = second ? null : event.timeStamp;
      return second;
    },
  };
}

const KEY = "matrix:double-shift";
const LEGACY_KEY = "cowboy:double-shift";
const preference = createStageStore<boolean>(
  readDualStorage(KEY, LEGACY_KEY, stageStorage()) !== "off",
);

/** Device-local Editor & Keys preference, on by default. */
export function setDoubleShiftSetting(value: boolean): void {
  preference.update(() => value);
  writeDualStorage(KEY, value ? "on" : "off", stageStorage());
}

export function useDoubleShiftSetting(): boolean {
  return useSyncExternalStore(preference.subscribe, preference.get, preference.get);
}

/** Runs `open` on Shift Shift, also while text is being typed. */
export function useDoubleShift(open: () => void, available: () => boolean): void {
  const live = useRef({ open, available });
  live.current = { open, available };
  useEffect(() => {
    const taps = createDoubleShift();
    const blocked = (event: KeyboardEvent): boolean =>
      !preference.get() ||
      event.isComposing ||
      desktopCompositionActive() ||
      remoteViewerOwnsKey(event);
    const onKeyDown = (event: KeyboardEvent): void => {
      if (blocked(event)) taps.reset();
      else taps.down(event);
    };
    const onKeyUp = (event: KeyboardEvent): void => {
      if (blocked(event)) {
        taps.reset();
        return;
      }
      if (!taps.up(event)) return;
      // An open layer, menu or armed leader keeps the keyboard.
      if (exclusiveLayers().length > 0 || popupOwnsKeys() || !live.current.available()) return;
      live.current.open();
    };
    globalThis.addEventListener("keydown", onKeyDown, true);
    globalThis.addEventListener("keyup", onKeyUp, true);
    for (const type of ["pointerdown", "wheel", "compositionstart"] as const)
      globalThis.addEventListener(type, taps.reset, { capture: true, passive: true });
    globalThis.addEventListener("blur", taps.reset);
    return () => {
      globalThis.removeEventListener("keydown", onKeyDown, true);
      globalThis.removeEventListener("keyup", onKeyUp, true);
      for (const type of ["pointerdown", "wheel", "compositionstart"] as const)
        globalThis.removeEventListener(type, taps.reset, true);
      globalThis.removeEventListener("blur", taps.reset);
    };
  }, []);
}
