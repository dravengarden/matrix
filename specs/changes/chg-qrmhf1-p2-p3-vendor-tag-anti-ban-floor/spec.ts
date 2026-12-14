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
    digest: "sha256:b579e849b4769e8b5271e0ffa0eb2547ad69f46154f0cf0c67d09c1926e45f5a",
    blob: "9765f1d111db1ee4498a9a949aa17efc44524a6b",
    at: "2026-12-14T05:25:51.966Z",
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
