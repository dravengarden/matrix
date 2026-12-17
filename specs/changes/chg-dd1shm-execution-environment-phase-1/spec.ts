import { defineSpecChange } from "vasco/dsl";

export default defineSpecChange({
  version: 1,
  id: "chg-dd1shm",
  title: "Project execution environments: toolchain, variables, limits and Card",
  kind: "feature",
  areas: ["execution", "agent-api", "platform"],
  targets: ["specs/domains/execution/execution-environment.md"],
  created: "2026-12-17T02:36:48.992Z",
  refs: ["chg-m084ea"],
  approved: {
    digest: "sha256:31cead28b0d0a387ea4f4835703129a9f643286e2b3463beae3521995add861b",
    blob: "ce497d0b863fff0bdad890e67662c0d989846634",
    at: "2026-12-17T03:05:44.920Z",
    by: "draven <dravengarden@gmail.com>",
  },
  amendments: [
    {
      reason: "implementation: activation by sourcing, same-user limit is not a boundary",
      at: "2026-12-17T03:25:04.614Z",
      priorDigest: "sha256:31cead28b0d0a387ea4f4835703129a9f643286e2b3463beae3521995add861b",
    },
    {
      reason: "step 2 tests are named when they exist",
      at: "2026-12-17T03:38:07.837Z",
      priorDigest: "sha256:31cead28b0d0a387ea4f4835703129a9f643286e2b3463beae3521995add861b",
    },
    {
      reason: "review: ready state, fixed failure reasons",
      at: "2026-12-17T03:43:14.224Z",
      priorDigest: "sha256:31cead28b0d0a387ea4f4835703129a9f643286e2b3463beae3521995add861b",
    },
  ],
});
