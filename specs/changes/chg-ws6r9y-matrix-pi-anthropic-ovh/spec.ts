import { defineSpecChange } from "vasco/dsl";

export default defineSpecChange({
  version: 1,
  id: "chg-ws6r9y",
  title: "Matrix Pi Anthropic API pinned to OVH with remote execution",
  kind: "feature",
  areas: ["accounts", "execution"],
  targets: [
    "specs/domains/provider-contracts.md",
    "specs/domains/accounts/provider-accounts-and-isolation.md",
  ],
  created: "2026-12-12T14:47:26.886Z",
  refs: ["chg-dn35k8", "columbus:chg-ty9hns"],
  approved: {
    digest: "sha256:da8803da395c29de5e38ec3f634cff2e984df5bde525ec87807ee1ddd68c51df",
    blob: "603e7a93053feb4c0268f5f56283aab07265bb73",
    at: "2026-12-12T18:52:37.263Z",
    by: "draven <dravengarden@gmail.com>",
  },
});
