import { defineSpecChange } from "vasco/dsl";

export default defineSpecChange({
  version: 1,
  id: "chg-9vwvqw",
  title: "Agents switch-over: Agent records, legacy translation, Agent-first UI and MCP",
  kind: "feature",
  areas: ["accounts", "execution", "web", "agent-api"],
  targets: [
    "specs/domains/accounts/provider-accounts-and-isolation.md",
    "specs/ui/web/desktop-cockpit-and-shortcuts.md",
  ],
  created: "2026-12-13T04:21:56.740Z",
  refs: ["chg-dn35k8", "chg-gey2h1", "chg-zq1ncj"],
  approved: {
    digest: "sha256:1b2c61b2ccd8870990b3a6dcfb38cf7de09b7db12f8a4d80217ff2db4b8f0918",
    blob: "5502155658e71cf3476f96c3742ced11fe6307a1",
    at: "2026-12-13T04:46:04.273Z",
    by: "draven <dravengarden@gmail.com>",
  },
});
