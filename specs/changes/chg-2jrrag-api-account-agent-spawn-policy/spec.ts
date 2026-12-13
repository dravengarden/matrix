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
  approved: {
    digest: "sha256:60713842d95dc909efd9c8edb4839290f0ee1aada255b3badf12e14bbdd2f6bc",
    blob: "c9b6ed0b3f0435d4696545883e72d180d4154523",
    at: "2026-12-13T09:56:42.923Z",
    by: "draven <dravengarden@gmail.com>",
  },
});
