import { defineSpecChange } from "vasco/dsl";

export default defineSpecChange({
  version: 1,
  id: "chg-e6xc14",
  title: "Reclaim safe Session worktrees on the execution Machine after permanent deletion",
  kind: "feature",
  areas: ["state", "execution", "platform"],
  targets: ["specs/domains/session-deletion-lifecycle.md"],
  created: "2026-12-12T13:29:45.838Z",
  approved: {
    digest: "sha256:47d1099aaed86589473cce8789242d7b1b3f52bde6fb4c29607aaa1e6ebf2874",
    blob: "47a09d41e51cfb38d975cd2ac5509195bf5eea24",
    at: "2026-12-12T13:34:56.855Z",
    by: "draven <dravengarden@gmail.com>",
  },
});
