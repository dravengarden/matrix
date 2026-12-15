import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  fetchSupplyOverview,
  issueRelaceToolGrant,
  mapSupplyOverview,
  revokeRelaceToolGrant,
  saveCustomEndpoint,
  saveServingHostPin,
  type IssueToolGrantRequest,
  type MappedSupplyOverview,
  type SaveCustomEndpointRequest,
  type SaveServingHostPinRequest,
  type SupplyOverviewParams,
  type SupplyOverviewResponse,
} from "../../api/supplyApi";
import type { SupplySetupPanelProps } from "../../supply/SupplySetupPanel";
import type {
  CustomEndpointDraft,
  CustomEndpointSummary,
  RelaceGrantDraft,
  ServingHostPinInput,
  SupplyFeedback,
} from "../../supply/supplyModel";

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
): IssueToolGrantRequest {
  return {
    owner_confirmed: draft.ownerConfirmed,
    agent_id: draft.agentId,
    agent_revision: draft.agentRevision,
    task: draft.task,
    offering_id: draft.offeringId,
    offering_revision: draft.offeringRevision,
    usd_cap_micros: Math.round(Number(draft.capUsd) * 1_000_000),
    expires_at_ms: nowMs + Math.round(draft.expiryHours * 3_600_000),
  };
}

function errorMessage(error: unknown, fallback: string): string {
  return error instanceof Error && error.message.trim() ? error.message : fallback;
}

export async function executeSupplyMutation(options: {
  readonly action: () => Promise<void>;
  readonly refresh: () => Promise<void>;
  readonly successMessage: string;
  readonly failureFallback: string;
}): Promise<SupplyFeedback> {
  try {
    await options.action();
    await options.refresh();
    return { tone: "success", message: options.successMessage };
  } catch (error) {
    return { tone: "error", message: errorMessage(error, options.failureFallback) };
  }
}

export interface SupplyControllerState {
  readonly loading: boolean;
  readonly mutating: boolean;
  readonly loadError: string | null;
  readonly feedback: SupplyFeedback | null;
  readonly supplyProps: SupplySetupPanelProps | undefined;
  readonly refresh: () => Promise<void>;
}

function useSupplyMutations(
  client: SupplyApiClient,
  mapped: MappedSupplyOverview | null,
  nowMs: () => number,
  refresh: () => Promise<void>,
  mountedRef: { readonly current: boolean },
) {
  const [mutating, setMutating] = useState(false);
  const [feedback, setFeedback] = useState<SupplyFeedback | null>(null);

  const runMutation = useCallback(
    async (action: () => Promise<void>, successMessage: string, failureFallback: string) => {
      setMutating(true);
      setFeedback(null);
      const outcome = await executeSupplyMutation({
        action,
        refresh,
        successMessage,
        failureFallback,
      });
      if (mountedRef.current) {
        setFeedback(outcome);
        setMutating(false);
      }
    },
    [mountedRef, refresh],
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
      await runMutation(
        async () => {
          await client.issueRelaceToolGrant(buildRelaceGrantRequest(draft, nowMs()));
        },
        "Specialized tool grant issued.",
        "Could not issue specialized tool grant.",
      );
    },
    [client, nowMs, runMutation],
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
}): SupplyControllerState {
  const enabled = options?.enabled !== false;
  const client = options?.client ?? DEFAULT_CLIENT;
  const nowMs = options?.nowMs ?? Date.now;

  const [overview, setOverview] = useState<SupplyOverviewResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const mountedRef = useRef(true);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      const next = await client.fetchOverview();
      if (!mountedRef.current) return;
      setOverview(next);
      setLoadError(null);
    } catch (error) {
      if (!mountedRef.current) return;
      setLoadError(errorMessage(error, "Could not load model supply overview."));
    } finally {
      if (mountedRef.current) setLoading(false);
    }
  }, [client]);

  useEffect(() => {
    mountedRef.current = true;
    if (!enabled) {
      return () => {
        mountedRef.current = false;
      };
    }
    const controller = new AbortController();
    setLoading(true);
    void client
      .fetchOverview(undefined, controller.signal)
      .then((next) => {
        if (!mountedRef.current || controller.signal.aborted) return;
        setOverview(next);
        setLoadError(null);
      })
      .catch((error: unknown) => {
        if (!mountedRef.current || controller.signal.aborted) return;
        setLoadError(errorMessage(error, "Could not load model supply overview."));
      })
      .finally(() => {
        if (mountedRef.current && !controller.signal.aborted) setLoading(false);
      });
    return () => {
      mountedRef.current = false;
      controller.abort();
    };
  }, [client, enabled]);

  const mapped = useMemo(() => (overview ? mapSupplyOverview(overview) : null), [overview]);
  const mutations = useSupplyMutations(client, mapped, nowMs, refresh, mountedRef);

  const supplyProps = useMemo<SupplySetupPanelProps | undefined>(() => {
    if (!mapped) return undefined;
    return {
      providers: mapped.providers,
      accounts: mapped.accounts,
      agents: mapped.agents,
      offerings: mapped.offerings,
      grants: mapped.grants,
      customEndpoints: mapped.customEndpoints,
      feedback: mutations.feedback,
      busy: mutations.mutating,
      onSaveServingHostPin: mutations.onSaveServingHostPin,
      onIssueRelaceGrant: mutations.onIssueRelaceGrant,
      onRevokeRelaceGrant: mutations.onRevokeRelaceGrant,
      onSaveCustomEndpoint: mutations.onSaveCustomEndpoint,
    };
  }, [
    mapped,
    mutations.feedback,
    mutations.mutating,
    mutations.onSaveServingHostPin,
    mutations.onIssueRelaceGrant,
    mutations.onRevokeRelaceGrant,
    mutations.onSaveCustomEndpoint,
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
