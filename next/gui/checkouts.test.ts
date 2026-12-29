import { test, expect } from "bun:test";
import { confirmation, pending } from "./checkouts.ts";

test("Trash distinguishes session deletion from pending and failed checkout removal", () => {
  for (const text of [
    "Its transcript, worktree and agent history are deleted now.",
    "The session and its 2 sub-sessions are permanently deleted with their transcripts, worktrees and agent history.",
    "The folder, its subfolders and the 2 items inside are deleted now.",
    "2 sessions, 2 drafts, 0 pinned documents and 1 folders are deleted now.",
  ]) {
    const copy = confirmation(text + " This cannot be undone.");
    expect(copy).toContain("each checkout separately");
    expect(copy).not.toContain("worktree");
  }
  expect(pending(undefined)).toContain("unconfirmed");
  expect(pending([{session:"n-one",reason:"2 files, a and b"}])).toContain("2 files, a and b");
  expect(pending([{session:"n-one",reason:"1 commits outside the project HEAD: abc"}])).toContain("1 commit outside");
  expect(pending([{session:"n-one",reason:"1 changed, untracked or ignored paths: local-note"}])).toContain("path: local-note");
  expect(pending([{session:"n-one",absent:true}])).toContain("confirmed the checkout is gone");
  expect(pending([])).toBe("");
});
