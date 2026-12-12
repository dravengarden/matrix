import { defineSpecChange } from "vasco/dsl";

export default defineSpecChange({
  version: 1,
  id: "chg-dn35k8",
  title: "Agents, accounts and runtimes: one named execution identity for every path",
  kind: "architecture",
  areas: ["accounts", "execution", "model-routing"],
  targets: [],
  created: "2026-12-12T10:35:56.224Z",
  refs: ["columbus:chg-ty9hns", "chg-y04py9", "chg-tn61bc"],
  approved: {
    digest: "sha256:304a907f6f9c09d0693a0596de54c1f17814d9fc38e07cf3d5528a5b51752bb4",
    blob: "a5bb17f85da90fba1961d168117dfbbb84a32c51",
    at: "2026-12-12T12:07:59.156Z",
    by: "draven <dravengarden@gmail.com>",
  },
  amendments: [
    {
      reason: "Owner request: make the Anthropic (Claude) identity pin an explicit cross-cutting invariant every phase must prove",
      at: "2026-12-12T13:39:47.820Z",
      priorDigest: "sha256:304a907f6f9c09d0693a0596de54c1f17814d9fc38e07cf3d5528a5b51752bb4",
    },
  ],
});
