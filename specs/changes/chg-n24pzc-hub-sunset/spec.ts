import { defineSpecChange } from "vasco/dsl";

export default defineSpecChange({
  version: 1,
  id: "chg-n24pzc",
  title: "Run Matrix on actors and retire the legacy Hub",
  kind: "architecture",
  areas: [],
  targets: [
    "specs/architecture/actor-abi-v1.md",
    "specs/domains/durable-store.md",
    "specs/domains/session-deletion-lifecycle.md",
    "specs/domains/client-state-sync.md",
    "specs/domains/execution/session-residency.md",
    "specs/domains/execution/turns-steering-and-recovery.md",
  ],
  created: "2026-12-22T08:06:09.606Z",
  refs: ["chg-zvd8v2", "chg-x6anpd", "chg-0hf36e", "chg-24jrxg", "chg-qrmhf1"],
});
