import { defineSpecChange } from "vasco/dsl";

export default defineSpecChange({
  version: 1,
  id: "chg-0hf36e",
  title: "Phase S3: Session-owned work view, admission locks, durable approvals and notice ledgers",
  kind: "feature",
  areas: ["state", "execution", "agent-api"],
  targets: [
    "specs/architecture/session-owned-work.md",
    "specs/domains/session-deletion-lifecycle.md",
    "specs/domains/execution/managed-calls-and-delegation.md",
  ],
  created: "2026-12-13T23:14:15.915Z",
  approved: {
    digest: "sha256:34f20baf08433633f3d18261d096966f5a401229438ec61cdeb55aab41055e9f",
    blob: "6f4e1a0faf4e4f2b2403b07b70c62a6de14e4a0e",
    at: "2026-12-26T04:17:15.807Z",
    by: "draven <dravengarden@gmail.com>",
  },
  amendments: [
    {
      reason: "Matrix runs only on SQLite. The recipe test-postgres is removed, so the change no longer names it as evidence.",
      at: "2026-12-26T03:18:16.866Z",
      priorDigest: "sha256:5b5d46d2987c69220f6f680c7ec2f994609ae0434f53d746ba94276fe188be26",
    },
  ],
});
