import { defineSpecChange } from "vasco/dsl";

export default defineSpecChange({
  version: 1,
  id: "chg-zq1ncj",
  title: "Person-only account, browser and Service writes",
  kind: "feature",
  areas: ["accounts", "agent-api", "platform"],
  targets: [
    "specs/domains/accounts/preferences-and-controls.md",
    "specs/domains/accounts/provider-account-admission-and-acceptance.md",
    "specs/domains/platform-configuration.md",
  ],
  created: "2026-12-12T12:11:31.913Z",
  refs: ["chg-dn35k8"],
  approved: {
    digest: "sha256:7ca8545b4a6a6d97c24e81b0563a0a07ae5d0c483755b9f8f13243e90645beec",
    blob: "4d1e33c8b2d953815e92d3bde5bf9e0a3d62a979",
    at: "2026-12-12T14:45:20.870Z",
    by: "draven <dravengarden@gmail.com>",
  },
});
