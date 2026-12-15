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
  approved: {
    digest: "sha256:99a4895aba1cf8a7aeecd94dd2da9667745be3c9ace242b367927e12cca9b57f",
    blob: "83066f2540adac3b7ae7adc0b5d82d4bf61c46ff",
    at: "2026-12-15T02:56:12.688Z",
    by: "draven <dravengarden@gmail.com>",
  },
});
