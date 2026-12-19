import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import type { ProviderCatalogEntry, ProviderCatalogResponse } from "@cowboy/provider-ui";
import type { OptionCacheImpactPolicy } from "./cacheMetricsApi";
import {
  loadProviderCatalog,
  peekCacheImpactPolicy,
  peekProviderCatalog,
  providerPresentationEntry,
  subscribeProviderCatalog,
} from "./providerCatalogRegistry";

export {
  currentProviderEntry,
  exactProviderEntry,
  joinProviderInstallations,
  latestProviderEntries,
  loadProviderCatalog,
  peekCacheImpactPolicy,
  providerEntryForIdentity,
  providerAuthenticationExecutorEntry,
  providerPresentationEntry,
  serviceAuthenticationProviderEntries,
  syncCacheImpactPolicy,
} from "./providerCatalogRegistry";

const presentationCache = new WeakMap<
  readonly ProviderCatalogEntry[],
  Map<string, ProviderCatalogEntry | null>
>();

export function cachedProviderPresentationEntry(
  entries: readonly ProviderCatalogEntry[],
  provider: string,
  providerVersion?: string,
  providerDigest?: string,
): ProviderCatalogEntry | undefined {
  let byKey = presentationCache.get(entries);
  if (!byKey) {
    byKey = new Map();
    presentationCache.set(entries, byKey);
  }
  const key = `${provider}\0${providerVersion ?? ""}\0${providerDigest ?? ""}`;
  if (byKey.has(key)) return byKey.get(key) ?? undefined;
  const found = providerPresentationEntry(entries, provider, providerVersion, providerDigest);
  byKey.set(key, found ?? null);
  return found;
}

export function useProviderCatalogSnapshot(): ProviderCatalogResponse | null {
  const catalog = useSyncExternalStore(
    subscribeProviderCatalog,
    peekProviderCatalog,
    peekProviderCatalog,
  );
  useEffect(() => {
    if (catalog === null) {
      void loadProviderCatalog().catch((cause: unknown) => {
        globalThis.reportError(cause);
      });
    }
  }, [catalog]);
  return catalog;
}

export function useCacheImpactPolicy(): OptionCacheImpactPolicy | null {
  return useSyncExternalStore(
    subscribeProviderCatalog,
    peekCacheImpactPolicy,
    () => null,
  );
}

export function useProviderCatalog(enabled = true): {
  catalog: ProviderCatalogResponse | null;
  error: string;
  refresh: () => Promise<void>;
} {
  const [, rerender] = useState(0);
  const [error, setError] = useState("");
  const refresh = useCallback(async (): Promise<void> => {
    try {
      await loadProviderCatalog(true);
      setError("");
    } catch (cause) {
      setError(
        cause instanceof Error ? cause.message : "Could not load Providers",
      );
    }
  }, []);
  useEffect(() => {
    if (!enabled) return undefined;
    const unsubscribe = subscribeProviderCatalog(() =>
      rerender((value) => value + 1)
    );
    void loadProviderCatalog().catch((cause: unknown) => {
      setError(
        cause instanceof Error ? cause.message : "Could not load Providers",
      );
    });
    return unsubscribe;
  }, [enabled]);
  return { catalog: peekProviderCatalog(), error, refresh };
}
