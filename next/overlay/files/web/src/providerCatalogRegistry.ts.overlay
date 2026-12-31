import { apiFetch, apiFetchJson, apiFetchText } from "./api/httpClient";
import {
  compareProviderVersions,
  type MachineProviderInventory,
  projectAgentPluginInventory,
  type ProviderCatalogEntry,
  type ProviderCatalogResponse,
  type ProviderCompatibilityProblem,
  providerCompatibilityProblem,
  type ProviderCompatibilityTarget,
  validateProviderCatalog,
} from "@cowboy/provider-ui";
import { knownRowsChanged } from "./lastKnownRows";
import { webPluginHosts } from "./pluginHost/inventory";
import { applyOccupancyHostPlugins } from "./occupancyHostMap";
import { applyVisualHostPlugins } from "./visualHostMap";
import { applyUsageHostPlugins } from "./usageHostMap";
import {
  type OptionCacheImpactPolicy,
  parseOptionCacheImpactPolicy,
} from "./cacheMetricsApi";

let cached: ProviderCatalogResponse | null = null;
let cachedCacheImpactPolicy: OptionCacheImpactPolicy | null = null;
let pending: Promise<ProviderCatalogResponse> | null = null;
// Installed identities that a successful Catalog read still did not carry.
// They stay host-owned recovery rows and must not trigger another read on
// every Machine snapshot.
const uncatalogued = new Set<string>();
const listeners = new Set<() => void>();

export async function loadProviderCatalog(
  force = false,
): Promise<ProviderCatalogResponse> {
  // Foreground recovery, reconnect, and account surfaces share one fetch.
  // A forced refresh must not race another response back into the cache.
  if (pending) return await pending;
  if (!force && cached) return cached;
  const read = webPluginHosts.beginRead("catalog");
  const request = apiFetch("/api/plugins", {
    headers: { accept: "application/json", "x-cowboy-auth-machine": "1" },
    cache: "no-store",
    credentials: "same-origin",
    signal: read.signal,
  })
    .then(async (response) => {
      if (!response.ok) {
        throw new Error(
          (await apiFetchText(response)).trim() || "Could not load Providers",
        );
      }
      const payload = await apiFetchJson(response) as {
        platform?: { hosts?: unknown };
        cache_impact_policy?: unknown;
      };
      // A rejected Catalog must not change renderers, usage or occupancy.
      const catalog = validateProviderCatalog(withoutInvalidProviderEntries(payload));
      const hosts = webPluginHosts.commitRead(read, payload.platform?.hosts);
      if (!hosts) throw new Error("Matrix Catalog observation was superseded");
      applyUsageHostPlugins(hosts);
      applyOccupancyHostPlugins(hosts);
      applyVisualHostPlugins(hosts);
      cached = catalog;
      cachedCacheImpactPolicy = parseOptionCacheImpactPolicy(payload.cache_impact_policy);
      notifyCatalog();
      knownRowsChanged();
      return catalog;
    })
    .finally(() => {
      webPluginHosts.finishRead(read);
      if (pending === request) pending = null;
    });
  pending = request;
  return await request;
}

/**
 * The Catalog keeps every published release forever. One release whose entry
 * fails validation (matrix-pi-gemini 0.1.1 published a required sign-in with no
 * public method) must not reject the whole response: that hid every Provider
 * mark and the usage widget until the Controller store was rewritten. Each
 * entry is validated alone and an invalid one is dropped; the response shape
 * and the authentication sections are still validated as a whole.
 */
export function withoutInvalidProviderEntries(payload: unknown): unknown {
  if (
    typeof payload !== "object" ||
    payload === null ||
    !("providers" in payload) ||
    !Array.isArray(payload.providers)
  ) {
    return payload;
  }
  const providers = payload.providers.filter((entry: unknown) => {
    try {
      validateProviderCatalog({ providers: [entry], authentications: [], authentication_executors: [] });
      return true;
    } catch (error) {
      const identity = typeof entry === "object" && entry !== null
        ? `${String((entry as { provider_id?: unknown }).provider_id)}@${
          String((entry as { provider_version?: unknown }).provider_version)
        }`
        : "unknown";
      console.warn(
        `Provider Catalog skipped ${identity}: ${error instanceof Error ? error.message : String(error)}`,
      );
      return false;
    }
  });
  return { ...payload, providers };
}

function notifyCatalog(): void {
  // New subscriptions start with the next observation, not half of this one.
  const observers = [...listeners];
  for (const listener of observers) {
    if (!listeners.has(listener)) continue;
    try {
      listener();
    } catch {
      console.warn("Matrix Catalog observer failed");
    }
  }
}

/** Core session-boundary cleanup, not Plugin uninstall or operation cancel. */
export function resetProviderCatalog(): void {
  cached = null;
  cachedCacheImpactPolicy = null;
  pending = null;
  uncatalogued.clear();
  applyUsageHostPlugins([]);
  applyOccupancyHostPlugins([]);
  applyVisualHostPlugins([]);
  notifyCatalog();
}

/** Revalidate Provider metadata after a live connection or foreground return.
 * Keep the last validated catalog available if the Service is still recovering. */
export function refreshProviderCatalog(): void {
  void loadProviderCatalog(true).catch((cause: unknown) => {
    if (cause instanceof Error && cause.message === "Matrix Catalog observation was superseded") return;
    console.warn("Could not refresh Providers", cause);
  });
}

function installedIdentity(
  providerId: string,
  providerVersion: string,
  digest: string | null,
): string {
  return `${providerId}@${providerVersion}@${digest ?? ""}`;
}

/** Catalog identities a live Machine inventory has active but the cached
 * Catalog does not carry. Machine inventory arrives over WS while the Catalog
 * is only read on demand, so a Provider release installed after this tab read
 * the Catalog would otherwise be hidden by every exact-identity join. */
export function uncataloguedInstallations(
  catalog: ProviderCatalogResponse,
  machinePlugins: readonly (readonly unknown[])[],
): string[] {
  const known = new Set(
    catalog.providers.map((entry) =>
      installedIdentity(
        entry.provider_id,
        entry.provider_version,
        entry.artifact_digest,
      )
    ),
  );
  const missing = new Set<string>();
  for (const plugins of machinePlugins) {
    let inventory;
    try {
      inventory = projectAgentPluginInventory(plugins);
    } catch {
      continue;
    }
    for (const installed of inventory) {
      if (installed.state !== "active") continue;
      const identity = installedIdentity(
        installed.provider_id,
        installed.provider_version,
        installed.generation_digest,
      );
      if (!known.has(identity)) missing.add(identity);
    }
  }
  return [...missing];
}

/** Revalidate the cached Catalog when live Machine inventory reports an
 * active Provider release it does not carry. A tab that has not read the
 * Catalog yet is left alone; its first read observes the current releases. */
export function reconcileProviderCatalog(
  machinePlugins: readonly (readonly unknown[])[],
): void {
  if (pending) {
    // That read may predate the install; judge against its result instead.
    void pending.then(() => reconcileProviderCatalog(machinePlugins), () => {});
    return;
  }
  if (!cached) return;
  const missing = uncataloguedInstallations(cached, machinePlugins)
    .filter((identity) => !uncatalogued.has(identity));
  if (missing.length === 0) return;
  void loadProviderCatalog(true).then((catalog) => {
    const still = new Set(uncataloguedInstallations(catalog, machinePlugins));
    for (const identity of missing) {
      if (still.has(identity)) uncatalogued.add(identity);
    }
  }).catch((cause: unknown) => {
    if (cause instanceof Error && cause.message === "Matrix Catalog observation was superseded") return;
    console.warn("Could not refresh Providers", cause);
  });
}

export function subscribeProviderCatalog(listener: () => void): () => void {
  const owned = () => listener();
  listeners.add(owned);
  return () => {
    listeners.delete(owned);
  };
}

export function peekProviderCatalog(): ProviderCatalogResponse | null {
  return cached;
}

export function peekCacheImpactPolicy(): OptionCacheImpactPolicy | null {
  return cachedCacheImpactPolicy;
}

function sameStringList(a: readonly string[], b: readonly string[]): boolean {
  return a.length === b.length && a.every((value, index) => value === b[index]);
}

function sameCacheImpactPolicy(
  a: OptionCacheImpactPolicy | null,
  b: OptionCacheImpactPolicy | null,
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    sameStringList(a.preserving_options, b.preserving_options) &&
    sameStringList(a.breaking_options, b.breaking_options)
  );
}

/** Adopt a newer live-reloaded policy delivered by a session cache-metrics read
 * so subsequent Run Configuration opens render without stale markers. */
export function syncCacheImpactPolicy(raw: unknown): void {
  const parsed = parseOptionCacheImpactPolicy(raw);
  if (!parsed || sameCacheImpactPolicy(cachedCacheImpactPolicy, parsed)) return;
  cachedCacheImpactPolicy = parsed;
  notifyCatalog();
}

export function latestProviderEntries(
  entries: readonly ProviderCatalogEntry[],
): ProviderCatalogEntry[] {
  const latest = new Map<string, ProviderCatalogEntry>();
  for (const entry of entries) {
    const current = latest.get(entry.provider_id);
    const versionOrder = current
      ? compareProviderVersions(
        current.provider_version,
        entry.provider_version,
      )
      : -1;
    if (
      !current || versionOrder < 0 ||
      (versionOrder === 0 && current.release_state !== "ready" &&
        entry.release_state === "ready")
    ) {
      latest.set(entry.provider_id, entry);
    }
  }
  return [...latest.values()].sort((left, right) =>
    left.manifest.display.name.localeCompare(right.manifest.display.name)
  );
}

/** Service authentication is an account concern, not a release-discovery
 * surface. Prefer the newest signed release for each Provider so a newly
 * authored but not-yet-published runtime cannot disable existing credentials
 * or duplicate a release error inside every account card. If a Provider has
 * never published a signed release, retain its unbound entry so the UI can
 * still explain that the account method is not available yet. */
export function serviceAuthenticationProviderEntries(
  entries: readonly ProviderCatalogEntry[],
): ProviderCatalogEntry[] {
  const latest = latestProviderEntries(entries);
  const latestReady = new Map(
    latestProviderEntries(
      entries.filter((entry) =>
        entry.release_state === "ready" && entry.artifact_digest !== null
      ),
    ).map((entry) => [entry.provider_id, entry]),
  );
  return latest.map((entry) => latestReady.get(entry.provider_id) ?? entry);
}

export function latestCompatibleProviderEntries(
  entries: readonly ProviderCatalogEntry[],
  target: ProviderCompatibilityTarget,
): ProviderCatalogEntry[] {
  const compatible = entries.filter((entry) =>
    providerCompatibilityProblem(entry, target) === undefined
  );
  const ready = latestProviderEntries(
    compatible.filter((entry) => entry.release_state === "ready"),
  );
  const readyIds = new Set(ready.map((entry) => entry.provider_id));
  return [
    ...ready,
    ...latestProviderEntries(
      compatible.filter((entry) => !readyIds.has(entry.provider_id)),
    ),
  ].sort((left, right) =>
    left.manifest.display.name.localeCompare(right.manifest.display.name)
  );
}

export function exactProviderEntry(
  entries: readonly ProviderCatalogEntry[],
  providerId: string,
  providerVersion: string,
  artifactDigest: string,
): ProviderCatalogEntry | undefined {
  return entries.find((entry) =>
    entry.provider_id === providerId &&
    entry.provider_version === providerVersion &&
    entry.artifact_digest === artifactDigest
  );
}

/** Select the newest trusted release that is active on a connected Machine and
 * declares the requested authentication method. The presentation may still
 * come from a newer Catalog release; execution remains pinned to this exact
 * installed identity as required by the Service-auth contract. */
export function providerAuthenticationExecutorEntry(
  catalog: ProviderCatalogResponse,
  providerId: string,
  methodId: string,
  machineId?: string,
): (ProviderCatalogEntry & { machine_id?: string }) | undefined {
  const executors = catalog.authentication_executors.filter((executor) =>
    executor.provider_id === providerId &&
    (machineId === undefined || executor.machine_id === machineId)
  );
  const available = new Set(
    executors
      .map((executor) =>
        `${executor.provider_version}:${executor.generation_digest}`
      ),
  );
  const entry = catalog.providers
    .filter((entry) =>
      entry.provider_id === providerId &&
      entry.release_state === "ready" &&
      entry.artifact_digest !== null &&
      available.has(`${entry.provider_version}:${entry.artifact_digest}`) &&
      entry.manifest.authentication.methods.some((method) =>
        method.id === methodId
      )
    )
    .sort((left, right) =>
      compareProviderVersions(
        right.provider_version,
        left.provider_version,
      )
    )[0];
  if (!entry) return undefined;
  const executor = executors
    .filter((executor) =>
      executor.provider_version === entry.provider_version &&
      executor.generation_digest === entry.artifact_digest
    )
    .sort((left, right) =>
      (left.machine_id ?? "").localeCompare(right.machine_id ?? "")
    )[0];
  return executor?.machine_id
    ? { ...entry, machine_id: executor.machine_id }
    : entry;
}

export function providerEntryForIdentity(
  entries: readonly ProviderCatalogEntry[],
  providerId: string,
  providerVersion?: string,
  providerDigest?: string,
): ProviderCatalogEntry | undefined {
  if (providerVersion || providerDigest) {
    return entries.find((entry) =>
      entry.provider_id === providerId &&
      (!providerVersion || entry.provider_version === providerVersion) &&
      (!providerDigest || entry.artifact_digest === providerDigest)
    );
  }
  return latestProviderEntries(entries).find((entry) =>
    entry.provider_id === providerId
  );
}

/** Resolve presentation-only chrome for an existing session.
 *
 * Runtime behavior and lifecycle surfaces remain pinned to the session's exact
 * package. A session may adopt the latest compatible signed presentation from
 * the same Provider so corrected brand assets, activity, and Transcript
 * variants do not remain stale for the lifetime of that session. Schema
 * versions are compatibility floors, not presentation release identities.
 */
export function providerPresentationEntry(
  entries: readonly ProviderCatalogEntry[],
  providerId: string,
  providerVersion?: string,
  providerDigest?: string,
): ProviderCatalogEntry | undefined {
  const exact = providerEntryForIdentity(
    entries,
    providerId,
    providerVersion,
    providerDigest,
  );
  const latest = latestProviderEntries(entries).find((entry) =>
    entry.provider_id === providerId
  );
  const exactUiSchema = exact?.manifest.ui.schema_version ?? 0;
  const exactHostSchema = exact?.manifest.host.schema_version ?? 0;
  const latestUiSchema = latest?.manifest.ui.schema_version ?? 0;
  const latestHostSchema = latest?.manifest.host.schema_version ?? 0;
  // Historical sessions can remain pinned to a runtime package that the
  // current Catalog no longer carries. Runtime execution must keep that exact
  // identity, but presentation-only chrome still needs the validated manifest
  // for the same Provider; otherwise ProviderIcon renders nothing throughout
  // the session list. An unbound current entry is safe for this narrow fallback
  // because no lifecycle or execution path consumes this helper.
  if (!exact) return latest;
  if (
    latest?.release_state === "ready" &&
    latestUiSchema >= exactUiSchema &&
    latestHostSchema >= exactHostSchema
  ) {
    return latest;
  }
  return exact;
}

export function currentProviderEntry(
  providerId: string,
  providerVersion?: string,
  providerDigest?: string,
): ProviderCatalogEntry | undefined {
  return providerEntryForIdentity(
    cached?.providers ?? [],
    providerId,
    providerVersion,
    providerDigest,
  );
}

/** Presentation-only resolution against the loaded Catalog.
 *
 * Signed presentation a session merely *draws* — run configuration presets and
 * configuration option presentation — must not stay frozen at the generation a
 * Machine happens to have installed, or a corrected declaration never reaches
 * an existing session. Runtime behavior and every lifecycle surface keep using
 * {@link currentProviderEntry} and its exact package identity.
 */
export function currentProviderPresentationEntry(
  providerId: string,
  providerVersion?: string,
  providerDigest?: string,
): ProviderCatalogEntry | undefined {
  return providerPresentationEntry(
    cached?.providers ?? [],
    providerId,
    providerVersion,
    providerDigest,
  );
}

export interface ProviderInstallationCatalogJoin {
  providerId: string;
  latestEntry: ProviderCatalogEntry | undefined;
  latestCompatibleEntry: ProviderCatalogEntry | undefined;
  latestCompatibility: ProviderCompatibilityProblem | undefined;
  installed: MachineProviderInventory | undefined;
  installedEntry: ProviderCatalogEntry | undefined;
}

/** Join Catalog and Machine inventory without replacing an exact installed
 * package with a newer manifest. Missing Catalog history remains visible as a
 * host-owned recovery row instead of silently adopting unrelated UI. */
export function joinProviderInstallations(
  entries: readonly ProviderCatalogEntry[],
  inventory: readonly MachineProviderInventory[],
  target?: ProviderCompatibilityTarget,
): ProviderInstallationCatalogJoin[] {
  const latest = new Map(
    latestProviderEntries(entries).map((entry) => [entry.provider_id, entry]),
  );
  const latestCompatible = new Map(
    (target
      ? latestCompatibleProviderEntries(entries, target)
      : latestProviderEntries(entries)).map((entry) => [
        entry.provider_id,
        entry,
      ]),
  );
  const installed = new Map(
    inventory
      .filter((entry) => entry.state === "active")
      .map((entry) => [entry.provider_id, entry]),
  );
  const providerIds = new Set([...latest.keys(), ...installed.keys()]);
  return [...providerIds]
    .map((providerId) => {
      const installedProvider = installed.get(providerId);
      const installedEntry = installedProvider
        ? exactProviderEntry(
          entries,
          providerId,
          installedProvider.provider_version,
          installedProvider.generation_digest,
        )
        : undefined;
      return {
        providerId,
        latestEntry: latest.get(providerId),
        latestCompatibleEntry: latestCompatible.get(providerId),
        latestCompatibility: target && latest.get(providerId)
          ? providerCompatibilityProblem(latest.get(providerId)!, target)
          : undefined,
        installed: installedProvider,
        installedEntry,
      };
    })
    .sort((left, right) => {
      const leftName = left.latestEntry?.manifest.display.name ??
        left.providerId;
      const rightName = right.latestEntry?.manifest.display.name ??
        right.providerId;
      return leftName.localeCompare(rightName);
    });
}
