import { defineSpecChange } from "vasco/dsl";

export default defineSpecChange({
  version: 1,
  id: "chg-2jrrag",
  title: "Paid API accounts are owner-started only unless the owner allows agent-initiated use",
  kind: "feature",
  areas: ["accounts", "execution"],
  targets: ["specs/domains/accounts/provider-accounts-and-isolation.md"],
  created: "2026-12-13T09:54:46.123Z",
  refs: ["chg-dn35k8", "chg-9vwvqw"],
});
