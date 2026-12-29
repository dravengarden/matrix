import { array, record } from "../crates/service/contract.generated.ts";
import { contextProviders } from "./contextDisplay.ts";
import { MARKS } from "./providerMarks.generated.ts";

type Listed = (typeof MARKS)[number];
type Mark = Omit<Listed, "version" | "source"> & {
  readonly version: string;
  readonly source: string;
};

// The page draws a provider only from its catalog. Without an entry there is
// no icon, no name and no activity line. These entries are for drawing. The
// page takes a name only from a released entry, so they count as released and
// carry the digest of their source. They fit no platform, so nothing can be
// installed from them, and they hold no sign-in and no command.
function indicator({ activity: { indicator: given } }: Mark, loading: string): unknown {
  switch (given.kind) {
    case "mark_pulse":
      return { kind: "asset_pulse", asset: loading, interval_ms: given.interval_ms };
    case "mark_levitate":
      return { kind: "asset_levitate", asset: loading, interval_ms: given.interval_ms };
    case "glyph_cycle":
    case "terminal_prompt":
      return given;
  }
}

function entry(p: Mark): unknown {
  const asset = (role: string) => p.id + "-" + role;
  const empty = { component: "stack", direction: "column", gap: "sm", children: [] };
  return {
    provider_id: p.id,
    provider_version: p.version,
    publisher: p.publisher,
    package_digest: p.source,
    contract_fingerprint: p.source,
    artifact_digest: p.source,
    authentication_scope: p.id,
    release_state: "ready",
    supported_platforms: [],
    manifest: {
      id: p.id,
      version: p.version,
      publisher: p.publisher,
      sdk_version: p.sdk_version,
      display: { ...p.display, logo_asset: asset("logo"), icon_asset: asset("icon") },
      compatibility: p.compatibility,
      ui: {
        schema_version: 2,
        assets: ["logo", "icon", "loading"].map((role) => ({
          id: asset(role),
          role,
          media_type: "image/svg+xml",
          digest: p.source,
          accessible_label: p.display.name,
          content: p.mark,
        })),
        surfaces: {
          card: empty,
          setup: empty,
          settings: empty,
          information: empty,
          empty,
          error: empty,
          session: empty,
          loading: {
            component: "activity",
            indicator: indicator(p, asset("loading")),
            label: p.activity.label,
            accessible_label: p.activity.accessible_label,
          },
        },
      },
      logic: { schema_version: 1, state: [], messages: [], reducers: [], effects: [] },
      configuration: { schema_version: 1, presets: [], options: [] },
      authentication: { schema_version: 1, required: false, methods: [] },
      host: {
        schema_version: 2,
        features: [],
        tool_presentations: [],
        transcript: p.transcript,
      },
    },
  };
}

/** The service signs in named accounts only. Without this list the page shows a
 *  service account for each drawn provider, which does not exist. */
export const NO_SERVICE_ACCOUNT: readonly string[] = MARKS.map((p) => p.id);

/** A session, and the release it is pinned to when the service tells it. */
export interface Drawn {
  readonly provider: string;
  readonly version?: string;
  readonly digest?: string;
}

/** What the page draws for the accounts of this service and its sessions. */
export function catalog(choice: unknown, sessions: readonly Drawn[] = []): readonly unknown[] {
  const checked = contextProviders(choice);
  const known = new Set(checked.filter(record).map((row) => row["provider_id"]));
  const used = new Set<unknown>(sessions.map((row) => row.provider));
  if (record(choice) && array(choice["accounts"]))
    for (const row of choice["accounts"]) if (record(row)) used.add(row["provider"]);
  // The page reads the name of a pinned session from exactly its release.
  const pinned = new Map(
    sessions.flatMap(({ provider, version, digest }) => {
      const mark = MARKS.find((p) => p.id === provider);
      return mark && version !== undefined && digest !== undefined
        ? [[provider + digest, entry({ ...mark, version, source: digest })] as const]
        : [];
    }),
  );
  return [
    ...checked,
    ...MARKS.filter((p) => used.has(p.id) && !known.has(p.id)).map(entry),
    ...pinned.values(),
  ];
}
