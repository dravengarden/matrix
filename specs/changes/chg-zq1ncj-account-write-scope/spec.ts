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
});
