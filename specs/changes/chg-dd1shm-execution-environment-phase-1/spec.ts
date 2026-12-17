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
    digest: "sha256:9583e1b993301e96270b457dea1ccb72dd696691fdb685456f9fde624617ef0e",
    blob: "4bf963638b6a9e055be29e2b6ca91e6ef0d98183",
    at: "2026-12-17T04:05:15.159Z",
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
    {
      reason: "name the step 2 tests that now exist",
      at: "2026-12-17T06:46:03.126Z",
      priorDigest: "sha256:9583e1b993301e96270b457dea1ccb72dd696691fdb685456f9fde624617ef0e",
    },
  ],
});
