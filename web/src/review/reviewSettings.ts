import { persisted, useStore } from "@cowboy/state-store";
import { createDualKeyStorage } from "../storageCompat";
import {
  DEFAULT_REVIEW_SETTINGS,
  loadReviewSettings,
  persistReviewSettings,
  normalizeReviewSettings,
  type ReviewSettings,
} from "./reviewSettingsModel";

const reviewSettingsStore = persisted<ReviewSettings>(
  "matrix:review-settings",
  DEFAULT_REVIEW_SETTINGS,
  {
    ...createDualKeyStorage("matrix:review-settings", "cowboy:review-settings"),
    serialize: persistReviewSettings,
    deserialize: (raw) => {
      if (!raw) return DEFAULT_REVIEW_SETTINGS;
      try {
        return loadReviewSettings(JSON.parse(raw));
      } catch {
        return DEFAULT_REVIEW_SETTINGS;
      }
    },
  },
);

export function useReviewSettings(): ReviewSettings {
  return useStore(reviewSettingsStore);
}

/** Synchronous change notification, delivered before React re-renders. */
export function subscribeReviewSettings(listener: () => void): () => void {
  return reviewSettingsStore.subscribe(listener);
}

export function readReviewSettings(): ReviewSettings {
  return reviewSettingsStore.get();
}

export function updateReviewSettings(
  patch: Partial<ReviewSettings>,
): void {
  reviewSettingsStore.set(normalizeReviewSettings({
    ...reviewSettingsStore.get(),
    ...patch,
  }));
}

let reviewLanguage:
  | import("./codeApi").CodeLanguageCapabilities
  | undefined;
const reviewLanguageListeners = new Set<() => void>();
const reviewLanguageStore = {
  get: (): import("./codeApi").CodeLanguageCapabilities | undefined =>
    reviewLanguage,
  subscribe: (listener: () => void): (() => void) => {
    reviewLanguageListeners.add(listener);
    return () => {
      reviewLanguageListeners.delete(listener);
    };
  },
};

export function setReviewLanguageCapabilities(
  next: import("./codeApi").CodeLanguageCapabilities | undefined,
): void {
  reviewLanguage = next;
  for (const listener of reviewLanguageListeners) listener();
}

export function useReviewLanguageCapabilities():
  | import("./codeApi").CodeLanguageCapabilities
  | undefined {
  return useStore(reviewLanguageStore);
}
