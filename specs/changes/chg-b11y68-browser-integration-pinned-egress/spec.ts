import { defineSpecChange } from "vasco/dsl";

export default defineSpecChange({
  version: 1,
  id: "chg-b11y68",
  title: "Unified browsers with Studio-pinned Anthropic identities",
  kind: "feature",
  areas: ["accounts", "web"],
  targets: [
    "specs/domains/accounts/provider-account-admission-and-acceptance.md",
    "specs/domains/standalone-browsers.md",
  ],
  created: "2026-12-12T13:36:26.338Z",
  refs: ["chg-dn35k8", "chg-9c8gx3"],
  approved: {
    digest: "sha256:319ee283c1aaf5ca1adac117035f7d23eb05792c4623b1fc2abe8c682d477095",
    blob: "36d229a832a42b21d9a9599944cc39171a3b0722",
    at: "2026-12-12T14:45:09.448Z",
    by: "draven <dravengarden@gmail.com>",
  },
});
