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
    digest: "sha256:935f0895bcf4608900fac43e13b0e295f1f60160a888e3e0bbc945e2d905c535",
    blob: "a374755de043e620acb843df4fdd0947c3f28389",
    at: "2026-12-17T06:47:33.535Z",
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
