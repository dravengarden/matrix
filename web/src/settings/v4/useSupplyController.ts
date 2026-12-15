import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  fetchSupplyOverview,
  issueRelaceToolGrant,
  mapSupplyOverview,
  revokeRelaceToolGrant,
  saveCustomEndpoint,
  saveServingHostPin,
  SupplyApiError,
  type IssueToolGrantRequest,
  type MappedSupplyOverview,
  type SaveCustomEndpointRequest,
  type SaveServingHostPinRequest,
  type SupplyOverviewParams,
  type SupplyOverviewResponse,
} from "../../api/supplyApi";
import type { OfferingsServerPaging, SupplySetupPanelProps } from "../../supply/SupplySetupPanel";
import type {
  CustomEndpointDraft,
  CustomEndpointSummary,
  RelaceGrantDraft,
  ServingHostPinInput,
  SupplyFeedback,
  SupplyOffering,
} from "../../supply/supplyModel";

const DEFAULT_SERVER_PAGE_SIZE = 50;

export interface SupplyApiClient {
  readonly fetchOverview: (
    params?: SupplyOverviewParams,
    signal?: AbortSignal,
  ) => Promise<SupplyOverviewResponse>;
  readonly saveCustomEndpoint: (
    request: SaveCustomEndpointRequest,
    signal?: AbortSignal,
  ) => Promise<unknown>;
  readonly issueRelaceToolGrant: (
    request: IssueToolGrantRequest,
    signal?: AbortSignal,
  ) => Promise<unknown>;
  readonly revokeRelaceToolGrant: (
    grantId: string,
    ownerConfirmed?: boolean,
    signal?: AbortSignal,
  ) => Promise<unknown>;
  readonly saveServingHostPin: (
    request: SaveServingHostPinRequest,
    signal?: AbortSignal,
  ) => Promise<unknown>;
}

const DEFAULT_CLIENT: SupplyApiClient = {
  fetchOverview: fetchSupplyOverview,
  saveCustomEndpoint,
  issueRelaceToolGrant,
  revokeRelaceToolGrant,
  saveServingHostPin,
};

export function createGrantOperationId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return `grant-${crypto.randomUUID()}`;
  }
  return `grant-${Date.now()}-${Math.random().toString(36).slice(2, 12)}`;
}

export function buildCustomEndpointRequest(
  draft: CustomEndpointDraft,
  existingEndpoints: readonly CustomEndpointSummary[],
): SaveCustomEndpointRequest {
  const providerKey = draft.providerKey.trim();
  const existing = existingEndpoints.find((ep) => ep.providerKey === providerKey);
  const models = draft.modelsText
    .split(/[\n,]+/)
    .map((m) => m.trim())
    .filter(Boolean);
  return {
    provider_key: providerKey,
    label: draft.label.trim(),
    base_url: draft.baseUrl.trim(),
    protocol: draft.protocol,
    auth: "bearer",
    models,
    api_token: draft.apiKey.trim(),
    ...(existing
      ? {
          ...(existing.accountId ? { account_id: existing.accountId } : {}),
          expected_revision: existing.revision,
          provider_id: existing.providerId,
          provider_revision: existing.providerRevision,
          credential_generation: existing.credentialGeneration + 1,
        }
      : {
          expected_revision: 0,
          credential_generation: 1,
        }),
    owner_confirmed_origin_change: draft.ownerConfirmedOriginChange,
  };
}

export function buildRelaceGrantRequest(
  draft: RelaceGrantDraft,
  nowMs: number,
  operationId: string = createGrantOperationId(),
): IssueToolGrantRequest {
  return {
    owner_confirmed: draft.ownerConfirmed,
    operation_id: operationId,
    agent_id: draft.agentId,
    agent_revision: draft.agentRevision,
    task: draft.task,
    offering_id: draft.offeringId,
    offering_revision: draft.offeringRevision,
    ...(draft.accountId ? { account_id: draft.accountId } : {}),
    usd_cap_micros: Math.round(Number(draft.capUsd) * 1_000_000),
    expires_at_ms: nowMs + Math.round(draft.expiryHours * 3_600_000),
  };
}

export function isDefinitiveClientError(error: unknown): boolean {
  return error instanceof SupplyApiError && error.status >= 400 && error.status < 500;
}

export interface GrantRetryCache {
  readonly resolve: (draft: RelaceGrantDraft, nowMs: () => number) => IssueToolGrantRequest;
  readonly clear: () => void;
  readonly peek: () => IssueToolGrantRequest | null;
}

function grantDraftKey(draft: RelaceGrantDraft): string {
  return JSON.stringify([
    draft.task,
    draft.agentId,
    draft.agentRevision,
    draft.offeringId,
    draft.offeringRevision,
    draft.accountId ?? "",
    draft.capUsd.trim(),
    draft.expiryHours,
    draft.ownerConfirmed,
  ]);
}

/**
 * Cache the full built Relace grant request (including `operation_id` and
 * absolute `expires_at_ms`) across uncertain-failure retries until a definitive
 * success, a definitive 4xx error, or a draft edit.
 */
export function createGrantRetryCache(): GrantRetryCache {
  let entry: { readonly draftKey: string; readonly request: IssueToolGrantRequest } | null = null;
  return {
    resolve(draft, nowMs) {
      const key = grantDraftKey(draft);
      if (entry && entry.draftKey === key) {
        return entry.request;
      }
      const request = buildRelaceGrantRequest(draft, nowMs());
      entry = { draftKey: key, request };
      return request;
    },
    clear() {
      entry = null;
    },
    peek() {
      return entry ? entry.request : null;
    },
  };
}

export async function executeRelaceGrantAttempt(options: {
  readonly draft: RelaceGrantDraft;
  readonly nowMs: () => number;
  readonly cache: GrantRetryCache;
  readonly submit: (request: IssueToolGrantRequest) => Promise<unknown>;
  readonly refresh: () => Promise<boolean>;
}): Promise<SupplyFeedback> {
  const request = options.cache.resolve(options.draft, options.nowMs);
  try {
    await options.submit(request);
    options.cache.clear();
    const refreshed = await options.refresh();
    if (!refreshed) {
      return {
        tone: "error",
        message: "Specialized tool grant issued. Refresh failed; retry to load current state.",
      };
    }
    return { tone: "success", message: "Specialized tool grant issued." };
  } catch (error) {
    if (isDefinitiveClientError(error)) {
      options.cache.clear();
      return {
        tone: "error",
        message: errorMessage(error, "Could not issue specialized tool grant."),
      };
    }
    // Uncertain failure (network/5xx): keep cached request for idempotent retry and reconcile state.
    await options.refresh();
    return {
      tone: "error",
      message: `${errorMessage(error, "Could not issue specialized tool grant.")} Retry to safely reconcile the same operation.`,
    };
  }
}

function errorMessage(error: unknown, fallback: string): string {
  return error instanceof Error && error.message.trim() ? error.message : fallback;
}

export async function executeSupplyMutation(options: {
  readonly action: () => Promise<void>;
  readonly refresh: () => Promise<boolean>;
  readonly successMessage: string;
  readonly failureFallback: string;
}): Promise<SupplyFeedback> {
  try {
    await options.action();
    const refreshed = await options.refresh();
    if (!refreshed) {
      return {
        tone: "error",
        message: `${options.successMessage} Refresh failed; retry to load current state.`,
      };
    }
    return { tone: "success", message: options.successMessage };
  } catch (error) {
    return { tone: "error", message: errorMessage(error, options.failureFallback) };
  }
}

export interface SupplyPageSnapshot {
  readonly overview: SupplyOverviewResponse;
  readonly toolOfferings: readonly SupplyOffering[];
}

export async function loadPagedSupplySnapshot(
  client: SupplyApiClient,
  options: {
    readonly after?: string | undefined;
    readonly limit?: number | undefined;
    readonly signal?: AbortSignal | undefined;
  },
): Promise<SupplyPageSnapshot> {
  const pageLimit = options.limit ?? DEFAULT_SERVER_PAGE_SIZE;
  const [primary, applyRes, embedRes] = await Promise.all([
    client.fetchOverview(
      {
        task: "agentic",
        ...(options.after ? { after: options.after } : {}),
        limit: pageLimit,
      },
      options.signal,
    ),
    client.fetchOverview({ task: "apply", limit: 100 }, options.signal),
    client.fetchOverview({ task: "embed", limit: 100 }, options.signal),
  ]);
  const dedupedTools = new Map<string, SupplyOffering>();
  for (const res of [primary, applyRes, embedRes]) {
    const mapped = mapSupplyOverview(res);
    for (const offering of mapped.offerings) {
      if (offering.task === "agentic") continue;
      dedupedTools.set(`${offering.offeringId}@${offering.offeringRevision}`, offering);
    }
  }
  return {
    overview: primary,
    toolOfferings: [...dedupedTools.values()],
  };
}

export interface SupplyControllerState {
  readonly loading: boolean;
  readonly mutating: boolean;
  readonly loadError: string | null;
  readonly feedback: SupplyFeedback | null;
  readonly supplyProps: SupplySetupPanelProps | undefined;
  readonly refresh: () => Promise<boolean>;
}

function useSupplyMutations(
  client: SupplyApiClient,
  mapped: MappedSupplyOverview | null,
  nowMs: () => number,
  refresh: () => Promise<boolean>,
  mountedRef: { readonly current: boolean },
  staleRef: { readonly current: boolean },
) {
  const [mutating, setMutating] = useState(false);
  const [feedback, setFeedback] = useState<SupplyFeedback | null>(null);
  const inFlightRef = useRef(false);
  const grantRetryCacheRef = useRef<GrantRetryCache>(createGrantRetryCache());

  const runMutation = useCallback(
    async (action: () => Promise<void>, successMessage: string, failureFallback: string) => {
      if (inFlightRef.current || staleRef.current) return;
      inFlightRef.current = true;
      setMutating(true);
      setFeedback(null);
      try {
        const outcome = await executeSupplyMutation({
          action,
          refresh,
          successMessage,
          failureFallback,
        });
        if (mountedRef.current) {
          setFeedback(outcome);
        }
      } finally {
        inFlightRef.current = false;
        if (mountedRef.current) {
          setMutating(false);
        }
      }
    },
    [mountedRef, refresh, staleRef],
  );

  const onSaveServingHostPin = useCallback(
    async (offeringId: string, offeringRevision: number, pin: ServingHostPinInput) => {
      await runMutation(
        async () => {
          await client.saveServingHostPin({
            offering_id: offeringId,
            offering_revision: offeringRevision,
            pinned_hosts: pin.pinnedHosts,
            allow_fallbacks: pin.allowFallbacks,
            require_zdr: pin.requireZdr,
            data_collection_deny: pin.dataCollectionDeny,
          });
        },
        "Serving Host pin saved.",
        "Could not save Serving Host pin.",
      );
    },
    [client, runMutation],
  );

  const onIssueRelaceGrant = useCallback(
    async (draft: RelaceGrantDraft) => {
      if (inFlightRef.current || staleRef.current) return;
      inFlightRef.current = true;
      setMutating(true);
      setFeedback(null);
      try {
        const outcome = await executeRelaceGrantAttempt({
          draft,
          nowMs,
          cache: grantRetryCacheRef.current,
          submit: (req) => client.issueRelaceToolGrant(req),
          refresh,
        });
        if (mountedRef.current) {
          setFeedback(outcome);
        }
      } finally {
        inFlightRef.current = false;
        if (mountedRef.current) {
          setMutating(false);
        }
      }
    },
    [client, mountedRef, nowMs, refresh, staleRef],
  );

  const onRevokeRelaceGrant = useCallback(
    async (grantId: string) => {
      await runMutation(
        async () => {
          await client.revokeRelaceToolGrant(grantId, true);
        },
        "Specialized tool grant revoked.",
        "Could not revoke specialized tool grant.",
      );
    },
    [client, runMutation],
  );

  const onSaveCustomEndpoint = useCallback(
    async (draft: CustomEndpointDraft) => {
      const existing = mapped?.customEndpoints ?? [];
      await runMutation(
        async () => {
          await client.saveCustomEndpoint(buildCustomEndpointRequest(draft, existing));
        },
        "Custom Endpoint saved.",
        "Could not save Custom Endpoint.",
      );
    },
    [client, mapped, runMutation],
  );

  return {
    mutating,
    feedback,
    onSaveServingHostPin,
    onIssueRelaceGrant,
    onRevokeRelaceGrant,
    onSaveCustomEndpoint,
  };
}

export function useSupplyController(options?: {
  readonly enabled?: boolean | undefined;
  readonly client?: SupplyApiClient | undefined;
  readonly nowMs?: (() => number) | undefined;
  readonly pageSize?: number | undefined;
}): SupplyControllerState {
  const enabled = options?.enabled !== false;
  const client = options?.client ?? DEFAULT_CLIENT;
  const nowMs = options?.nowMs ?? Date.now;
  const pageSize = options?.pageSize ?? DEFAULT_SERVER_PAGE_SIZE;

  const [snapshot, setSnapshot] = useState<SupplyPageSnapshot | null>(null);
  const [cursorStack, setCursorStack] = useState<readonly string[]>([""]);
  const [pageIndex, setPageIndex] = useState(0);
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const mountedRef = useRef(true);
  const staleRef = useRef(false);
  staleRef.current = loadError !== null;

  const currentCursor = cursorStack[pageIndex] ?? "";

  const loadPage = useCallback(
    async (cursor: string, signal?: AbortSignal): Promise<boolean> => {
      setLoading(true);
      try {
        const next = await loadPagedSupplySnapshot(client, {
          after: cursor || undefined,
          limit: pageSize,
          signal,
        });
        if (!mountedRef.current || signal?.aborted) return false;
        setSnapshot(next);
        setLoadError(null);
        return true;
      } catch (error) {
        if (!mountedRef.current || signal?.aborted) return false;
        setLoadError(errorMessage(error, "Could not load model supply overview."));
        return false;
      } finally {
        if (mountedRef.current && !signal?.aborted) setLoading(false);
      }
    },
    [client, pageSize],
  );

  const refresh = useCallback(async () => loadPage(currentCursor), [currentCursor, loadPage]);

  useEffect(() => {
    mountedRef.current = true;
    if (!enabled) {
      return () => {
        mountedRef.current = false;
      };
    }
    const controller = new AbortController();
    void loadPage(currentCursor, controller.signal).catch((error: unknown) => {
      if (!mountedRef.current || controller.signal.aborted) return;
      setLoadError(errorMessage(error, "Could not load model supply overview."));
    });
    return () => {
      mountedRef.current = false;
      controller.abort();
    };
  }, [currentCursor, enabled, loadPage]);

  const mapped = useMemo(
    () => (snapshot ? mapSupplyOverview(snapshot.overview) : null),
    [snapshot],
  );
  const mutations = useSupplyMutations(client, mapped, nowMs, refresh, mountedRef, staleRef);

  const pageMeta = snapshot?.overview.offerings_page;
  const onNextPage = useCallback(() => {
    if (!pageMeta?.has_more || !pageMeta.next_cursor) return;
    const nextCursor = pageMeta.next_cursor;
    setCursorStack((prev) => {
      const next = prev.slice(0, pageIndex + 1);
      next.push(nextCursor);
      return next;
    });
    setPageIndex((prev) => prev + 1);
  }, [pageIndex, pageMeta]);

  const onPrevPage = useCallback(() => {
    setPageIndex((prev) => Math.max(0, prev - 1));
  }, []);

  const offeringsPaging = useMemo<OfferingsServerPaging | undefined>(() => {
    if (!pageMeta) return undefined;
    return {
      page: pageIndex + 1,
      hasPrev: pageIndex > 0,
      hasNext: Boolean(pageMeta.has_more && pageMeta.next_cursor),
      loading,
      onPrev: onPrevPage,
      onNext: onNextPage,
    };
  }, [loading, onNextPage, onPrevPage, pageIndex, pageMeta]);

  const supplyProps = useMemo<SupplySetupPanelProps | undefined>(() => {
    if (!mapped || !snapshot) return undefined;
    return {
      providers: mapped.providers,
      accounts: mapped.accounts,
      agents: mapped.agents,
      offerings: mapped.offerings,
      toolOfferings: snapshot.toolOfferings,
      offeringsPaging,
      grants: mapped.grants,
      customEndpoints: mapped.customEndpoints,
      feedback: mutations.feedback,
      busy: mutations.mutating,
      mutationsLocked: loadError !== null,
      pageSize,
      onSaveServingHostPin: mutations.onSaveServingHostPin,
      onIssueRelaceGrant: mutations.onIssueRelaceGrant,
      onRevokeRelaceGrant: mutations.onRevokeRelaceGrant,
      onSaveCustomEndpoint: mutations.onSaveCustomEndpoint,
    };
  }, [
    loadError,
    mapped,
    mutations.feedback,
    mutations.mutating,
    mutations.onIssueRelaceGrant,
    mutations.onRevokeRelaceGrant,
    mutations.onSaveCustomEndpoint,
    mutations.onSaveServingHostPin,
    offeringsPaging,
    pageSize,
    snapshot,
  ]);

  return {
    loading,
    mutating: mutations.mutating,
    loadError,
    feedback: mutations.feedback,
    supplyProps,
    refresh,
  };
}
