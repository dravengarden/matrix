import { defineSpecChange } from "vasco/dsl";

export default defineSpecChange({
  version: 1,
  id: "chg-x71fdt",
  title: "Project execution environments: file isolation",
  kind: "architecture",
  areas: ["execution", "agent-api", "platform"],
  targets: ["specs/domains/execution/execution-environment.md"],
  refs: ["chg-dd1shm"],
  created: "2026-12-17T08:02:12.245Z",
  approved: {
    digest: "sha256:c9e2ab56e420208bbc92a0d4d2c93c5d6b157b08439c9517dfc48f2f262d6640",
    blob: "090cebc949366ba06440e34f0d1b99998f06f079",
    at: "2026-12-17T08:48:38.795Z",
    by: "draven <dravengarden@gmail.com>",
  },
});
