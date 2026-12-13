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
});
