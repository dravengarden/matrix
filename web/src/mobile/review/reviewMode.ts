import { readDualStorage, writeDualStorage } from "../../storageCompat";

const STORAGE_KEY = "matrix:code-review-mode:v1";
const LEGACY_STORAGE_KEY = "cowboy:code-review-mode:v1";

export type ReviewMode = "files" | "git";

function allModes(): Record<string, unknown> {
  try {
    const parsed = JSON.parse(readDualStorage(STORAGE_KEY, LEGACY_STORAGE_KEY) ?? "{}");
    return parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? parsed as Record<string, unknown>
      : {};
  } catch {
    return {};
  }
}

export function normalizeReviewMode(value: unknown): ReviewMode {
  if (value === "files" || value === "code") return "files";
  return "git";
}

export function loadReviewMode(sessionId: string): ReviewMode {
  return normalizeReviewMode(allModes()[sessionId]);
}

export function saveReviewMode(sessionId: string, mode: ReviewMode): void {
  writeDualStorage(STORAGE_KEY, JSON.stringify({ ...allModes(), [sessionId]: mode }));
}
