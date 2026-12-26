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
    digest: "sha256:5b5d46d2987c69220f6f680c7ec2f994609ae0434f53d746ba94276fe188be26",
    blob: "8c8a96e35e93385db6a4f983a5d46a80dae8da0c",
    at: "2026-12-14T00:10:14.779Z",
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
