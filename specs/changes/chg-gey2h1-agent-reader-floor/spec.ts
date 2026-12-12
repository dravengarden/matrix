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
  approved: {
    digest: "sha256:f70178080c29ecdc464535c6b19688ad829eaeae295a823f9580f44fd33bc519",
    blob: "7a01b09aa44aa1da05f2e364763acfbd2da6ffd9",
    at: "2026-12-12T14:45:27.224Z",
    by: "draven <dravengarden@gmail.com>",
  },
});
