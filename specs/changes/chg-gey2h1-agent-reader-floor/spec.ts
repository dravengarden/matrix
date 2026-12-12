import { defineSpecChange } from "vasco/dsl";

export default defineSpecChange({
  version: 1,
  id: "chg-gey2h1",
  title: "Reader floor for Agents, Backends and Account custody",
  kind: "feature",
  areas: ["accounts", "execution"],
  targets: [
    "specs/domains/accounts/provider-accounts-and-isolation.md",
    "specs/domains/execution/automations.md",
    "specs/domains/provider-contracts.md",
    "specs/domains/durable-store.md",
  ],
  created: "2026-12-12T12:11:32.104Z",
  refs: ["chg-dn35k8"],
});
