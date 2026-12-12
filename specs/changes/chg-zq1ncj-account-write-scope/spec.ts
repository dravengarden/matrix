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
    digest: "sha256:b8aff6aaa9621ee29ade792be7048edcfe5bfe10f3eb01c826114fd924c4cd6d",
    blob: "8c2b0cb71edd8aa713707a8e9d1fa13fc071559c",
    at: "2026-12-12T15:07:19.870Z",
    by: "draven <dravengarden@gmail.com>",
  },
});
