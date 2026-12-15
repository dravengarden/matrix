import { defineSpecChange } from "vasco/dsl";

export default defineSpecChange({
  version: 1,
  id: "chg-b08kmw",
  title: "Migrate the Cowboy namespace to Matrix without interrupting sessions",
  kind: "architecture",
  areas: ["platform"],
  targets: ["specs/architecture/platform-releases.md"],
  created: "2026-12-15T05:09:04.025Z",
  approved: {
    digest: "sha256:41cc3bbf5e3d8c6a2317a21e387d39954e535ffd558f37b5cbf98c8ae989abcc",
    blob: "93579b8f09a2f6e8577792ef253d5a6c55722f24",
    at: "2026-12-15T05:23:28.531Z",
    by: "draven",
  },
  amendments: [
    {
      reason: "Use the portable home-directory spelling required by the documentation gate. Preserve the same Machine state root and all provider protections.",
      at: "2026-12-15T06:03:04.054Z",
      priorDigest: "sha256:41cc3bbf5e3d8c6a2317a21e387d39954e535ffd558f37b5cbf98c8ae989abcc",
    },
  ],
});
