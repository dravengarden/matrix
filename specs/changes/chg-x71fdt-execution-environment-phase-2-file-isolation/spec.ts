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
    digest: "sha256:409d499e227639d86c962be60fff72f1fa13dbe43e9796b95fe05a0f25091c0c",
    blob: "4bceb6184eb93677262377d80b6bffd049cfd795",
    at: "2026-12-17T10:08:48.077Z",
    by: "draven <dravengarden@gmail.com>",
  },
  amendments: [
    {
      reason: "Replace a host absolute path in the write-grant example with <storage-root>; the docs check refuses checkout-specific paths. No change of meaning.",
      at: "2026-12-17T10:06:38.655Z",
      priorDigest: "sha256:c9e2ab56e420208bbc92a0d4d2c93c5d6b157b08439c9517dfc48f2f262d6640",
    },
  ],
});
