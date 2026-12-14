import { defineSpecChange } from "vasco/dsl";

export default defineSpecChange({
  version: 1,
  id: "chg-qrmhf1",
  title: "P2–P3 Vendor and Tag Anti-Ban Floor",
  kind: "architecture",
  areas: ["accounts", "execution", "platform"],
  targets: ["specs/architecture/platform-topology.md"],
  created: "2026-12-14T04:26:09.043Z",
  refs: ["chg-x6anpd", "chg-b11y68"],
  approved: {
    digest: "sha256:1387b7e5ce393eb9d1ef57653f938a76013448203e134e15c78057ff277063cc",
    blob: "98aa70ead0ef38ef577ba63ed583b6f0f9372114",
    at: "2026-12-14T04:51:10.244Z",
    by: "owner",
  },
  amendments: [
    {
      reason: "Address R1 high-risk design review findings #1-#5 (post-hello attestation outside retained-worker boundary, narrowing-only egress_facts trust model, OVH standalone browser confinement, kernel process confinement + pre-P3 Claude worker drain, admission freeze barrier) and live OVH G1 audit",
      at: "2026-12-14T04:58:07.010Z",
      priorDigest: "sha256:1387b7e5ce393eb9d1ef57653f938a76013448203e134e15c78057ff277063cc",
    },
  ],
});
