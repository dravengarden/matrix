import type { CodeChange, CodeDiffScope } from "./codeApi.ts";
import { compareGitTreePaths } from "./gitChangeTree.ts";

export type GitReviewSectionKind =
  | "comparison"
  | "conflicts"
  | "unstaged"
  | "staged";

export interface GitReviewEntry {
  change: CodeChange;
  scope: CodeDiffScope;
  comparison?: string;
}

export interface GitReviewSection {
  kind: GitReviewSectionKind;
  label: string;
  entries: GitReviewEntry[];
}

/**
 * Group changes by review scope. Each section lists its entries in the change
 * tree's visible order, so the review queue, Next/Previous and the windowed
 * list follow what the reader sees rather than Git's status order.
 */
export function groupGitChanges(
  input: CodeChange[],
  comparison?: string,
): GitReviewSection[] {
  const changes = input.toSorted((left, right) =>
    compareGitTreePaths(left.path, right.path)
  );
  if (comparison) {
    return [{
      kind: "comparison",
      label: "Compared changes",
      entries: changes.map((change) => ({
        change,
        scope: "combined",
        comparison,
      })),
    }];
  }
  const conflicts: GitReviewEntry[] = [];
  const unstaged: GitReviewEntry[] = [];
  const staged: GitReviewEntry[] = [];
  const either: GitReviewEntry[] = [];

  for (const change of changes) {
    if (change.status === "conflicted") {
      conflicts.push({ change, scope: "combined" });
      continue;
    }
    // The new Matrix does not tell the two apart.
    if (!change.unstaged && !change.staged) {
      either.push({ change, scope: "combined" });
    }
    if (change.unstaged) {
      unstaged.push({ change, scope: "unstaged" });
    }
    if (change.staged) {
      staged.push({ change, scope: "staged" });
    }
  }

  const sections: GitReviewSection[] = [
    { kind: "conflicts", label: "Conflicts", entries: conflicts },
    { kind: "comparison", label: "Since the last commit", entries: either },
    { kind: "unstaged", label: "Unstaged", entries: unstaged },
    { kind: "staged", label: "Staged", entries: staged },
  ];
  return sections.filter((section) => section.entries.length > 0);
}

export function reviewQueue(
  sections: GitReviewSection[],
): GitReviewEntry[] {
  return sections.flatMap((section) => section.entries);
}

export function limitGitSections(
  sections: GitReviewSection[],
  limit: number,
): GitReviewSection[] {
  let remaining = Math.max(0, limit);
  const visible: GitReviewSection[] = [];
  for (const section of sections) {
    if (remaining === 0) break;
    const entries = section.entries.slice(0, remaining);
    if (entries.length > 0) visible.push({ ...section, entries });
    remaining -= entries.length;
  }
  return visible;
}

/** Files that are hidden, ignored or links changed too, but stay unlisted. */
export function hiddenChanges(result: { readonly hiddenCount?: number }): string {
  const count = result.hiddenCount ?? 0;
  if (count === 0) return "";
  return ` · ${count} hidden ${count === 1 ? "file" : "files"} changed`;
}
