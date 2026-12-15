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
    digest: "sha256:9371749a7fc33e3254c14b474ed9cfd4f6aafd3dd7971eb8f0df649b2ac26bb2",
    blob: "742d71b45f3d2f509601558fcf6fb28959ed106e",
    at: "2026-12-15T10:31:25.782Z",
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
