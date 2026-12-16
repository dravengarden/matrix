import { persisted } from "@cowboy/state-store";
import { createDualKeyStorage } from "./storageCompat";

/** Per-device explicit Machine/project identity; empty uses the automatic root. */
export const newSessionProjectPreference = persisted(
  "matrix:new-session-default-project",
  "",
  {
    ...createDualKeyStorage(
      "matrix:new-session-default-project",
      "cowboy:new-session-default-project",
    ),
    serialize: (value) => value,
    deserialize: (raw) => raw,
  },
);
