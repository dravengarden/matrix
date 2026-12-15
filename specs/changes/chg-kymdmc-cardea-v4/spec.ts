import { defineSpecChange } from "vasco/dsl";

export default defineSpecChange({
  version: 1,
  id: "chg-kymdmc",
  title: "Isolate Matrix Cardea v4 login and action approval",
  kind: "architecture",
  areas: ["accounts", "platform", "state"],
  targets: [
    "specs/domains/accounts/product-auth-and-security.md",
    "specs/domains/platform-configuration.md",
    "specs/domains/durable-store.md",
  ],
  created: "2026-12-15T02:40:39.566Z",
});
