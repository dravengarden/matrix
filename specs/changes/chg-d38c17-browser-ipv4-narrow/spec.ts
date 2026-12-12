import { defineSpecChange } from "vasco/dsl";

export default defineSpecChange({
  version: 1,
  id: "chg-d38c17",
  title: "Keep Antigravity and shared browsers IPv4-only while allowing dual-stack browsing",
  kind: "feature",
  areas: ["accounts", "execution", "platform"],
  targets: [
    "specs/domains/accounts/provider-account-admission-and-acceptance.md",
    "specs/domains/standalone-browsers.md",
  ],
  created: "2026-12-12T14:34:39.928Z",
  refs: ["chg-dn35k8"],
  approved: {
    digest: "sha256:fa44680dac327f97a701efa9dcf043b13ac70acf17a6ba29df9dfbafdbf2749b",
    blob: "3754bf62fc31ec39c6606ecd7ea363b38315b8c3",
    at: "2026-12-12T18:54:29.240Z",
    by: "draven <dravengarden@gmail.com>",
  },
});
