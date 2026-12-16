// Per-device Desktop diff preferences: unified or split (`␣VD`), and the
// patch's own context or the whole file (`␣VZ`).
import { useSyncExternalStore } from "react";
import { readDualStorage, writeDualStorage } from "../../storageCompat";

function devicePreference<T extends string>(
  storageKey: string,
  legacyStorageKey: string,
  initial: T,
  other: T,
) {
  const listeners = new Set<() => void>();
  let value: T | undefined;
  const current = (): T => {
    if (value) return value;
    value = readDualStorage(storageKey, legacyStorageKey) === other ? other : initial;
    return value;
  };
  const toggle = (): T => {
    value = current() === other ? initial : other;
    writeDualStorage(storageKey, value);
    for (const listener of listeners) listener();
    return value;
  };
  const usePreference = (): T =>
    useSyncExternalStore(
      (listener) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
      current,
      () => initial,
    );
  return { toggle, usePreference };
}

export type ReviewDiffLayout = "unified" | "split";
const layout = devicePreference<ReviewDiffLayout>(
  "matrix.desktop.reviewDiffLayout.v1",
  "cowboy.desktop.reviewDiffLayout.v1",
  "unified",
  "split",
);
export const toggleReviewDiffLayout = layout.toggle;
export const useReviewDiffLayout = layout.usePreference;

export type ReviewDiffContext = "patch" | "file";
const context = devicePreference<ReviewDiffContext>(
  "matrix.desktop.reviewDiffContext.v1",
  "cowboy.desktop.reviewDiffContext.v1",
  "patch",
  "file",
);
export const toggleReviewDiffContext = context.toggle;
export const useReviewDiffContext = context.usePreference;
