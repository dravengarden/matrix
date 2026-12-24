import { defineSpecChange } from "vasco/dsl";

export default defineSpecChange({
  version: 1,
  id: "chg-qrmhf1",
  title: "P2–P3 Vendor and Tag Placement Floor",
  kind: "architecture",
  areas: ["accounts", "execution", "platform"],
  targets: ["specs/architecture/platform-topology.md"],
  created: "2026-12-14T04:26:09.043Z",
  refs: ["chg-x6anpd", "chg-b11y68"],
  approved: {
    digest: "sha256:49d765e0dc3757727bc36a846e07ab45a8e4deb46e938a5922230f3f9aa91c37",
    blob: "14f7bdf1531ee9948fc84a6d06a3bc2fc17c0d59",
    at: "2026-12-15T02:29:59.164Z",
    by: "owner",
  },
  amendments: [
    {
      reason: "Address R1 high-risk design review findings #1-#5 (post-hello attestation outside retained-worker boundary, narrowing-only egress_facts trust model, Studio standalone browser confinement, kernel process confinement + pre-P3 Claude worker drain, admission freeze barrier) and live Studio G1 audit",
      at: "2026-12-14T04:58:07.010Z",
      priorDigest: "sha256:1387b7e5ce393eb9d1ef57653f938a76013448203e134e15c78057ff277063cc",
    },
    {
      reason: "Owner selected Option 1 for direct-native Antigravity on explicitly enrolled Studio, Workshop and Attic with IPv4-only confinement and optional LAN address pins. Preserve the unique static Anthropic Studio floor.",
      at: "2026-12-15T02:18:38.309Z",
      priorDigest: "sha256:b579e849b4769e8b5271e0ffa0eb2547ad69f46154f0cf0c67d09c1926e45f5a",
    },
  ],
});
