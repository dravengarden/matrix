import { readDualStorage, writeDualStorage } from "../storageCompat";

const STORAGE_KEY = "matrix:code-review-progress:v1";
const LEGACY_STORAGE_KEY = "cowboy:code-review-progress:v1";

export type ReviewProgress = Record<string, string>;

function allProgress(): Record<string, ReviewProgress> {
  try {
    const parsed = JSON.parse(readDualStorage(STORAGE_KEY, LEGACY_STORAGE_KEY) ?? "{}");
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return {};
    }
    return parsed as Record<string, ReviewProgress>;
  } catch {
    return {};
  }
}

export function loadReviewProgress(sessionId: string): ReviewProgress {
  const progress = allProgress()[sessionId];
  if (!progress || typeof progress !== "object" || Array.isArray(progress)) {
    return {};
  }
  return Object.fromEntries(
    Object.entries(progress).filter((entry) =>
      typeof entry[0] === "string" && typeof entry[1] === "string"
    ),
  );
}

export function saveReviewProgress(
  sessionId: string,
  progress: ReviewProgress,
): void {
  const all = allProgress();
  if (Object.keys(progress).length === 0) delete all[sessionId];
  else all[sessionId] = progress;
  writeDualStorage(STORAGE_KEY, JSON.stringify(all));
}

export function revisionMatches(
  progress: ReviewProgress,
  key: string,
  revision: string | undefined,
): boolean {
  return revision !== undefined && progress[key] === revision;
}

/**
 * The marks that still hold. A mark records the change's fingerprint when the
 * Machine reports one, so a file edited after review counts as unreviewed in
 * the list before it is reopened. Without a fingerprint the mark is the diff
 * revision, which only the open diff can check; the list then trusts it.
 */
export function currentReviewMarks(
  progress: ReviewProgress,
  entries: readonly { key: string; fingerprint?: string | undefined }[],
): ReadonlySet<string> {
  const fingerprints = new Map(
    entries.map((entry) => [entry.key, entry.fingerprint]),
  );
  return new Set(
    Object.entries(progress).filter(([key, mark]) => {
      const fingerprint = fingerprints.get(key);
      return fingerprint === undefined || fingerprint === mark;
    }).map(([key]) => key),
  );
}
