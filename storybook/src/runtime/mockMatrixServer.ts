import type { ProviderCatalogEntry, ProviderUiManifest } from "@cowboy/provider-ui";
import claudeRaw from "../../../plugins/claude-code/provider.json";
import codexRaw from "../../../plugins/codex/provider.json";
import { evalsFixtureAnswer } from "@cowboy/web/evals/fixtures/evalsFixture";
import { resetProviderCatalog } from "@cowboy/web/providerCatalogRegistry";
import { applyMutation } from "@cowboy/state-sync";
import type { SessionTasks } from "@cowboy/web/api/sessionTasks";
import type { PeerWatchSnapshot } from "@cowboy/web/api/peerWatchesApi";
import type {
  ArtifactFileResponse,
  ArtifactTreeEntry,
  ArtifactTreeResponse,
} from "@cowboy/web/api/artifactBrowserApi";
import type { AboutPreferences } from "@cowboy/web/aboutPreferences";
import type {
  AgentTools,
  AgentToolsList,
  SessionToolsView,
  ToolsCatalog,
} from "@cowboy/web/agentTools";
import type { ProductDevice, ProductSessionInventory } from "@cowboy/web/auth/authApi";
import type {
  AccountCacheMetricsResponse,
  CacheMetricsTotals,
  SessionCacheMetricsResponse,
} from "@cowboy/web/cacheMetricsApi";
import type { DeepseekCacheProtectionStatus } from "@cowboy/web/ComposerSheet";
import type { ConfigRevert } from "@cowboy/web/configRevert";
import type { ContextRolloverPreferencesPayload } from "@cowboy/web/contextRolloverPreferences";
import type { DeliveryOptions } from "@cowboy/web/deliveryPolicy";
import type { DiagnosticLogPage } from "@cowboy/web/diagnosticLogs";
import {
  draftMetadata,
  expectedRevision,
  projectDraft,
  type DraftDocument,
  type DraftMetadata,
  type DraftMutationArgs,
} from "@cowboy/web/documents/model";
import type {
  ExperimentsListResponse,
  SessionExperimentsResponse,
} from "@cowboy/web/experimentsApi";
import type {
  QuestionPageSummary,
  useQuestionPageIndex,
} from "@cowboy/web/explore/useExplorePages";
import type { extensionRequest } from "@cowboy/web/extensions/api";
import type { HistoryPage } from "@cowboy/web/historyFetch";
import type { SkillDirectory } from "@cowboy/web/integration/cowboySkillsModel";
import {
  projectCallSummaryFromDetail,
  type fetchCalls,
  type ManagedCallDetail,
} from "@cowboy/web/managedCalls";
import { mobileReviewMutators, type MobileReviewState } from "@cowboy/web/mobileReviewState";
import type { NativeAccountUsage } from "@cowboy/web/nativeAccountUsage";
import { PRODUCT_SYNC_SUBPROTOCOL, type SyncDataset } from "@cowboy/web/productSyncDatabase";
import type { ProjectPolicies } from "@cowboy/web/projectPlacement";
import type {
  ContentBlock,
  ConfigOption,
  TurnUsage,
  Envelope,
  Event as ProtocolEvent,
  Inbound,
  Outbound,
  SessionBootstrapResponse,
  SessionMeta,
  WireQueued,
} from "@cowboy/web/protocol";
import type {
  CodeBufferLease,
  CodeCheckRun,
  CodeChecks,
  CodeLanguage,
  CodeOutline,
  CodeSearchResults,
  fetchCodeDiff,
  GitCommitDetail,
} from "@cowboy/web/review/codeApi";
import type { SessionContext } from "@cowboy/web/sessionContext";
import type { SessionForkReceipt } from "@cowboy/web/sessionFork";
import type { SessionInfoPayload } from "@cowboy/web/sessionOverview";
import type { SessionReloadPlan } from "@cowboy/web/sessionReload";
import type { CreateSessionResponse } from "@cowboy/web/sessions/createSessionSubmit";
import type { SubscriptionSnapshot } from "@cowboy/web/subscriptionAccounts";
import type { SuperagentConfig } from "@cowboy/web/superagentPreferences";
import type { BindingStatus } from "@cowboy/web/telemetryBinding";
import type { UsageExecutionSettings } from "@cowboy/web/usageApi";
import type { ContextRolloverView } from "@cowboy/web/useContextRolloverController";
import type { ServiceMetrics } from "@cowboy/web/useServiceMetricsController";
import type { SubscriptionLoginsPage } from "@cowboy/web/useSubscriptionLoginsController";
import type {
  MaintenanceMachine,
  MaintenancePolicy,
} from "@cowboy/web/useSessionMaintenanceController";
import {
  buildCodeChanges,
  buildCodeDocument,
  buildCodeManifest,
  buildCodeRepository,
  buildCodeTree,
  createLiveScenario,
  defaultConfigOptionsFor,
  PALETTE_DRAFT,
  STORYBOOK_DATASET_ID,
  STORYBOOK_USER_ID,
  type LiveScenarioId,
  type LiveScenarioState,
  type MockQueueWire,
  machinesWithSessions,
} from "./mockMatrixFixtures";
import { DEMO_SUBSCRIPTIONS, DEMO_PROVIDERS, DEMO_PROVIDER_IDS } from "../fixtures/providerFacts";
import { MockStreamClock, type StreamHandle, type StreamSpeed } from "./mockStreamClock";

/** Tools settings as a Controller with calls and memory enabled reports them. */
const MOCK_AGENT_TOOLS: AgentTools = {
  schema: 1,
  memory: { tools: true, recall: true },
  calls: {
    enabled: true,
    targets: [],
    default: "auto",
    max_concurrent: 4,
    max_per_turn: 32,
    review: { claude: ["opus"], gpt: ["sol"], claude_effort: "max", gpt_effort: "max" },
    images: true,
    self_images: false,
  },
};

const MOCK_TOOLS_CATALOG: ToolsCatalog = {
  call_targets: [
    { agent: "codex", presets: [] },
    { agent: "claude-code", presets: [] },
  ],
};

function mockSkillDirectory(): SkillDirectory {
  const candidate = { provider: "codex", family: "sol", effort: "high" };
  const configs: SkillDirectory["configs"] = {
    review: {
      tiers: {
        routine: [candidate],
        high: [candidate],
        design: [candidate],
        analysis: [candidate],
      },
      quota_conserve_threshold_percent: 10,
      quota_conserve_tiers: { routine: [] },
      avoid_same_family: true,
      explicit_only: [],
      availability_fallback_order: [],
      rounds: { high_max: 3 },
      default_skip_categories: [],
      default_high_risk_areas: [],
    },
    delegation: {
      executors: { simple: [candidate], standard: [candidate], complex: [candidate] },
      explicit_only: [],
      keep_in_planner: [],
      quota_min_remaining_percent: 10,
      default_max_parallel: 3,
      availability_fallback: "next",
      post_delivery_review: "routine",
    },
  };
  return {
    dataset: STORYBOOK_DATASET_ID,
    revision: 0,
    migrated: { review: true, delegation: true },
    routing_source: { review: "skills" },
    skills: [],
    configs,
    defaults: structuredClone(configs),
    choices: {
      providers: ["codex"],
      efforts: ["high"],
      families: {
        review: { codex: ["sol"] },
        analysis: { codex: ["sol"] },
        delegation: { codex: ["sol"] },
      },
      availability_fallback: ["next"],
      post_delivery_review: ["routine"],
    },
  };
}

const MOCK_SUBSCRIPTIONS = DEMO_SUBSCRIPTIONS;

const MOCK_CACHE_TOTALS: CacheMetricsTotals = {
  total_turns: 4,
  eligible_turns: 4,
  observed_usage_turns: 4,
  observed_cache_turns: 3,
  observed_cache_write_turns: 1,
  renewed_turns: 0,
  compacted_turns: 0,
  inclusive_input_tokens: 182_400,
  observed_cache_input_tokens: 182_400,
  cached_read_tokens: 151_200,
  cache_write_tokens: 18_600,
  uncached_input_tokens: 12_600,
  other_uncached_input_tokens: 0,
  output_tokens: 9_800,
  reasoning_tokens: 3_200,
  cached_input_share: 0.829,
  uncached_input_share: 0.069,
};

function cacheObservations(
  now: number,
): Pick<SessionCacheMetricsResponse, "coverage" | "capabilities"> {
  return {
    coverage: {
      accounting_source: "provider",
      granularity: "turn",
      backfill_complete: true,
      oldest_fact_ms: now - 3_600_000,
      newest_fact_ms: now - 60_000,
      usage_coverage_ratio: 1,
      cache_coverage_ratio: 1,
    },
    capabilities: {
      telemetry_level: "exact",
      observed_cache_read: true,
      observed_cache_write: true,
      supports_idle_rollover: true,
      supports_gateway_keepalive: null,
      keepalive_capability_status: "unsupported",
    },
  };
}

const EMPTY_REVIEW: MobileReviewState = { mode: "git", tabs: [], progress: {}, positions: {} };
type QuestionPageIndex = NonNullable<ReturnType<typeof useQuestionPageIndex>["data"]>;

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json; charset=utf-8" },
  });
}

/** Desktop LiveApp uses the API-validated public catalog, not Draft-only
 * projections. Preserve the actual Provider compaction declarations; the
 * digests/compatibility are synthetic Controller fixture identities. */
function desktopLiveProviders(): ProviderCatalogEntry[] {
  return DEMO_PROVIDER_IDS.map((id, index) => {
    const manifest: ProviderUiManifest = structuredClone(DEMO_PROVIDERS[id].manifest);
    const digest = `sha256:${(index + 10).toString(16).repeat(64)}`;
    manifest.compatibility = {
      ...manifest.compatibility,
      max_machine_contract: 4,
      ui_component_fingerprint: digest,
      auth_contract_fingerprint: digest,
    };
    manifest.ui.assets = manifest.ui.assets.map((asset) => ({ ...asset, digest }));
    const mark = manifest.ui.assets.find((asset) => asset.id === manifest.display.icon_asset)!;
    manifest.ui.assets.push(
      { ...mark, id: "logo", role: "logo" },
      { ...mark, id: "loading", role: "loading" },
    );
    manifest.display.logo_asset = "logo";
    if (id === "claude-code")
      manifest.host.conversation_compaction = claudeRaw.host.conversation_compaction;
    if (id === "codex")
      manifest.host.conversation_compaction = codexRaw.host.conversation_compaction;
    return {
      provider_id: id,
      provider_version: manifest.version,
      publisher: manifest.publisher,
      package_digest: digest,
      artifact_digest: digest,
      contract_fingerprint: digest,
      authentication_scope: id,
      release_state: "ready",
      supported_platforms: [
        { os: "linux", architecture: "x86_64" },
        { os: "macos", architecture: "aarch64" },
      ],
      manifest,
    };
  });
}

/** Compose with the Storybook-installed HTTP interceptor only while the
 * Desktop LiveApp is mounted. Preserve its plugin-host/auth fixture data. */
export function installDesktopLiveCatalog(): () => void {
  const previous = globalThis.fetch;
  const providers = desktopLiveProviders();
  const fetchWithCatalog: typeof fetch = async (input, init) => {
    const response = await previous(input, init);
    const raw = input instanceof Request ? input.url : String(input);
    const url = new URL(raw, location.href);
    const method = (
      init?.method ?? (input instanceof Request ? input.method : "GET")
    ).toUpperCase();
    if (
      url.origin !== location.origin ||
      url.pathname !== "/api/plugins" ||
      method !== "GET" ||
      !response.ok
    )
      return response;
    return jsonResponse({ ...(await response.json()), providers });
  };
  globalThis.fetch = fetchWithCatalog;
  resetProviderCatalog();
  return () => {
    if (globalThis.fetch === fetchWithCatalog) globalThis.fetch = previous;
    resetProviderCatalog();
  };
}

/** Synthetic workspace artifacts served through the same typed read API as
 * the production Machine. Session identity is explicit; no host files are read. */
function mockArtifactResponse(
  session: SessionMeta,
  endpoint: string,
  query: URLSearchParams,
): Response {
  const files = [
    {
      path: "plan.md",
      mime_hint: "text/markdown",
      text: `# ${session.title}\n\n## Verification\n- [x] Inspect production Desktop.\n- [ ] Verify keyboard and layout.\n\n## Evidence\nReview the attached results before staging notes.`,
    },
    {
      path: "item.ts",
      mime_hint: "text/typescript",
      text: `export default { title: ${JSON.stringify(session.title)}, id: ${JSON.stringify(session.id)}, recipe: "review", projects: ["cowboy"] };\n`,
    },
    {
      path: "evidence/results.json",
      mime_hint: "application/json",
      text: '{"checks": ["keyboard", "layout"], "ready": true}\n',
    },
    {
      path: "evidence/check.log",
      mime_hint: "text/plain",
      text: "Preparing workspace\nVerification complete\n",
    },
    {
      path: "evidence/change.diff",
      mime_hint: "text/x-diff",
      text: "--- a/plan.md\n+++ b/plan.md\n@@ -1 +1 @@\n-# Plan\n+# Verified plan\n",
    },
  ];
  const metadata = (
    file: (typeof files)[number],
  ): ArtifactTreeEntry & { kind: "file"; mime_hint: string } => ({
    path: file.path,
    name: file.path.split("/").at(-1)!,
    kind: "file",
    size: new TextEncoder().encode(file.text).length,
    mtime_ms: 1_786_000_000_000,
    mime_hint: file.mime_hint,
  });
  const missing = () => jsonResponse({ code: "not_found", error: "Artifact not found" }, 404);
  if (endpoint === "tree") {
    const root = query.get("root") ?? "";
    if (root !== "" && root !== "evidence") return missing();
    const entries: ArtifactTreeEntry[] = files
      .filter((file) => file.path.split("/").slice(0, -1).join("/") === root)
      .map(metadata);
    if (!root)
      entries.push({
        path: "evidence",
        name: "evidence",
        kind: "dir",
        size: null,
        mtime_ms: null,
        mime_hint: null,
      });
    return jsonResponse({
      root,
      entries,
      truncated: false,
      total_count: entries.length,
    } satisfies ArtifactTreeResponse);
  }
  const file = files.find((item) => item.path === query.get("path"));
  if (!file) return missing();
  const bytes = new TextEncoder().encode(file.text);
  const cap = Number(query.get("max_bytes") ?? bytes.length);
  const limit = Number.isFinite(cap) && cap > 0 ? Math.floor(cap) : bytes.length;
  return jsonResponse({
    ...metadata(file),
    encoding: "utf8",
    text: new TextDecoder().decode(bytes.slice(0, limit)),
    truncated: bytes.length > limit,
  } satisfies ArtifactFileResponse);
}

function promptTextFrom(text?: string, content?: ContentBlock[]): string {
  if (typeof text === "string" && text.trim()) return text.trim();
  if (Array.isArray(content)) {
    return content
      .map((b) => (typeof b.text === "string" ? b.text : ""))
      .join("\n")
      .trim();
  }
  return "";
}

interface ActiveTurn {
  timers: StreamHandle[];
  waitingRequestId: string | undefined;
  resumeAfterPermission: ((approved: boolean) => void) | undefined;
}

class MockMatrixWebSocket extends EventTarget {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;

  readonly CONNECTING = 0;
  readonly OPEN = 1;
  readonly CLOSING = 2;
  readonly CLOSED = 3;

  readonly url: string;
  readonly protocol: string;
  readonly extensions = "";
  binaryType: BinaryType = "blob";
  bufferedAmount = 0;
  readyState: number = MockMatrixWebSocket.CONNECTING;

  onopen: ((ev: Event) => void) | null = null;
  onmessage: ((ev: MessageEvent<string>) => void) | null = null;
  onerror: ((ev: Event) => void) | null = null;
  onclose: ((ev: CloseEvent) => void) | null = null;

  private readonly server: MockMatrixServer;

  constructor(url: string, protocols: string | string[] | undefined, server: MockMatrixServer) {
    super();
    this.url = url;
    const list = Array.isArray(protocols) ? protocols : protocols ? [protocols] : [];
    this.protocol = list.includes(PRODUCT_SYNC_SUBPROTOCOL)
      ? PRODUCT_SYNC_SUBPROTOCOL
      : (list[0] ?? "");
    this.server = server;
    queueMicrotask(() => {
      if (this.readyState !== MockMatrixWebSocket.CONNECTING) return;
      if (this.server.isRefusingConnections()) {
        this.readyState = MockMatrixWebSocket.CLOSED;
        const errorEv = new Event("error");
        this.onerror?.(errorEv);
        this.dispatchEvent(errorEv);
        const closeEv = new CloseEvent("close", { code: 1006, reason: "", wasClean: false });
        this.onclose?.(closeEv);
        this.dispatchEvent(closeEv);
        return;
      }
      this.readyState = MockMatrixWebSocket.OPEN;
      const openEv = new Event("open");
      this.onopen?.(openEv);
      this.dispatchEvent(openEv);
      this.server.attachSocket(this);
    });
  }

  send(data: string | ArrayBufferLike | Blob | ArrayBufferView): void {
    if (this.readyState !== MockMatrixWebSocket.OPEN) return;
    if (typeof data !== "string") return;
    try {
      const msg = JSON.parse(data) as Inbound;
      this.server.handleInbound(this, msg);
    } catch {
      /* ignore malformed frames */
    }
  }

  close(code = 1000, reason = ""): void {
    if (this.readyState === MockMatrixWebSocket.CLOSED) return;
    this.readyState = MockMatrixWebSocket.CLOSED;
    this.server.detachSocket(this);
    const ev = new CloseEvent("close", { code, reason, wasClean: code === 1000 });
    this.onclose?.(ev);
    this.dispatchEvent(ev);
  }

  deliver(msg: Outbound): void {
    if (this.readyState !== MockMatrixWebSocket.OPEN) return;
    const ev = new MessageEvent("message", { data: JSON.stringify(msg) });
    this.onmessage?.(ev);
    this.dispatchEvent(ev);
  }
}

/** Optional vocabulary for a draft's protocol-only preview. The same turn
 * scheduler and permission/tool events serve both the live app and drafts. */
export interface MockReviewProfile {
  verifyCommand: string;
  verifyOutput: string;
  failureOutput: string;
  approvalCommand: string;
  followUpPrompt: string;
  reply: string;
}

export class MockMatrixServer {
  private state: LiveScenarioState;
  private initialSessionId: string;
  private readonly previewListeners = new Set<() => void>();
  private previewRevision = 0;
  constructor(
    initial = createLiveScenario("workspace"),
    private readonly profile?: MockReviewProfile,
  ) {
    this.state = initial;
    this.initialSessionId = initial.activeSessionId;
  }

  /** Headless subscribers observe the same records that are broadcast on WS.
   * Snapshots are copies, so derive's timeline identity cache cannot go stale. */
  readonly subscribePreview = (listener: () => void): (() => void) => {
    this.previewListeners.add(listener);
    return () => {
      this.previewListeners.delete(listener);
    };
  };
  readonly previewVersion = (): number => this.previewRevision;
  nextPreviewId(prefix: string): string {
    return `${prefix}-fixture-${this.idSeq++}`;
  }
  snapshotPreview(): LiveScenarioState {
    return structuredClone(this.state);
  }
  private notifyPreview(): void {
    this.previewRevision += 1;
    for (const listener of this.previewListeners) listener();
  }

  focusPreviewSession(sessionId: string): void {
    if (this.state.sessions.some((session) => session.id === sessionId)) {
      this.lastOpenedSessionId = sessionId;
      this.state.activeSessionId = sessionId;
    }
  }

  disposePreview(): void {
    for (const sid of [...this.activeTurns.keys()]) this.clearTurnTimers(sid);
  }

  resetPreview(next: LiveScenarioState): void {
    this.disposePreview();
    this.state = next;
    this.initialSessionId = next.activeSessionId;
    this.lastOpenedSessionId = next.activeSessionId;
    this.idSeq = 1;
    this.stream.pause();
    this.notifyPreview();
  }

  /** An already-busy seed may have a held tail; stepping releases precisely
   * one of its protocol envelopes, not a new unrelated demo exchange. */
  holdPreviewTurn(
    sessionId: string,
    tail: readonly { delayMs: number; event: ProtocolEvent }[],
  ): void {
    this.stream.pause();
    const turn = this.beginTurn(sessionId);
    for (const { delayMs, event } of tail) {
      this.later(sessionId, turn, delayMs, () => {
        if (event.kind === "turn_end")
          this.endTurn(sessionId, turn, event.stop_reason, event.usage);
        else this.appendEvent(sessionId, event);
      });
    }
  }

  submitPreviewPrompt(sessionId: string, text: string, queue: boolean): void {
    const session = this.state.sessions.find((candidate) => candidate.id === sessionId);
    if (!session || !text.trim()) return;
    const cmid = `cmid-preview-${this.idSeq++}`;
    if (queue && session.status === "busy") {
      this.queueFor(sessionId).queue.push({
        id: cmid,
        cmid,
        text,
        content: [{ type: "text", text }],
        origin: { kind: "owner" },
      });
      this.emitQueuePatch(sessionId);
    } else {
      const turn = this.activeTurns.get(sessionId);
      if (session.status === "busy" && turn && !turn.waitingRequestId) {
        this.appendEvent(sessionId, {
          kind: "update",
          cmid,
          update: {
            sessionUpdate: "user_message_chunk",
            content: { type: "text", text },
            promptOrigin: { actor: "human", source: "composer" },
          },
        });
      } else {
        if (session.status === "busy") this.cancelPreviewTurn(sessionId);
        this.startSimulatedTurn(sessionId, text, cmid);
      }
    }
  }

  cancelPreviewTurn(sessionId: string): void {
    this.clearTurnTimers(sessionId);
    const events = this.state.timelines.get(sessionId) ?? [];
    const resolved = new Set(
      events.flatMap((event) => (event.kind === "permission_resolved" ? [event.request_id] : [])),
    );
    for (const event of events) {
      if (event.kind === "permission_request" && !resolved.has(event.request_id)) {
        this.appendEvent(sessionId, {
          kind: "permission_resolved",
          request_id: event.request_id,
          option_id: null,
        });
      }
    }
    this.appendEvent(sessionId, { kind: "turn_end", stop_reason: "cancelled" });
    this.updateSession(sessionId, { status: "running" }, ["attention"]);
  }

  replacePreviewQueue(sessionId: string, kind: "queue" | "drafts", items: WireQueued[]): void {
    this.queueFor(sessionId)[kind] = items;
    this.emitQueuePatch(sessionId);
  }

  setPreviewConfig(sessionId: string, options: ConfigOption[]): void {
    this.state.configOptions.set(sessionId, options);
    this.broadcast({ type: "config_options", session_id: sessionId, options });
  }

  applyPreviewProviderUpdate(sessionId: string): void {
    const session = this.state.sessions.find((s) => s.id === sessionId);
    if (!session?.provider_update_available) return;
    const { provider_update_available: update, ...rest } = session;
    const idx = this.state.sessions.findIndex((s) => s.id === sessionId);
    this.state.sessions[idx] = {
      ...rest,
      provider_version: update.version,
      provider_generation_digest: update.digest,
    };
    this.broadcast({ type: "session_updated", session: this.state.sessions[idx]! });
  }

  restorePreviewSession(sessionId: string): void {
    this.updateSession(sessionId, {}, ["trashed_at_ms"]);
  }

  setPreviewContext(sessionId: string, used: number): void {
    const session = this.state.sessions.find((s) => s.id === sessionId);
    if (!session) return;
    const size = session.context_size ?? 0;
    this.updateSession(sessionId, {
      context_used: used,
      usage: { used, size, raw: null, observed_at_ms: this.state.usage.refreshed_at_ms },
    });
  }

  clearPreviewContext(sessionId: string): void {
    this.cancelPreviewTurn(sessionId);
    this.appendEvent(sessionId, {
      kind: "update",
      update: { sessionUpdate: "context_cleared", at: this.state.usage.refreshed_at_ms },
    });
    this.setPreviewContext(sessionId, 0);
  }

  resolvePreviewPermission(sessionId: string, requestId: string, optionId: string | null): void {
    const events = this.state.timelines.get(sessionId) ?? [];
    const request = events.find(
      (event) => event.kind === "permission_request" && event.request_id === requestId,
    );
    if (
      !request ||
      request.kind !== "permission_request" ||
      events.some((event) => event.kind === "permission_resolved" && event.request_id === requestId)
    )
      return;
    const approved = optionId === "allow_once" || optionId === "allow_always";
    this.appendEvent(sessionId, {
      kind: "permission_resolved",
      request_id: requestId,
      option_id: optionId,
    });
    const turn = this.activeTurns.get(sessionId);
    if (turn?.waitingRequestId === requestId && turn.resumeAfterPermission) {
      const resume = turn.resumeAfterPermission;
      turn.waitingRequestId = undefined;
      turn.resumeAfterPermission = undefined;
      resume(approved);
      return;
    }
    const toolId = (request.tool_call as { toolCallId?: string }).toolCallId;
    if (toolId)
      this.appendEvent(sessionId, {
        kind: "update",
        update: {
          sessionUpdate: "tool_call_update",
          toolCallId: toolId,
          status: approved ? "completed" : "failed",
          rawOutput: {
            stdout: approved
              ? "Staging dry-run complete. No publish performed."
              : "Skipped by operator.",
            exitCode: approved ? 0 : 1,
            duration_ms: 640,
          },
        },
      });
    this.appendEvent(sessionId, {
      kind: "update",
      update: {
        sessionUpdate: "agent_message_chunk",
        content: {
          type: "text",
          text: approved
            ? "Staging dry-run finished; no production changes were made."
            : "Skipped the staging dry-run after your denial.",
        },
      },
    });
    this.appendEvent(sessionId, { kind: "turn_end", stop_reason: "end_turn" });
    this.updateSession(sessionId, { status: "running" }, ["attention"]);
  }

  private readonly sockets = new Set<MockMatrixWebSocket>();
  private readonly activeTurns = new Map<string, ActiveTurn>();
  /** Every delayed stream event is scheduled here (speed, pause, step). */
  readonly stream = new MockStreamClock();
  private refusingConnections = false;
  /** Survives scenario resets so review controls follow the open session. */
  private lastOpenedSessionId = "";
  private readonly scenarioListeners = new Set<(scenario: LiveScenarioId) => void>();
  private syncVersion = 10;
  private machineRevision = 1;
  private idSeq = 1;
  private trashRetentionDays = 30;
  private superagentEnabled = true;
  private readonly drafts = new Map<string, DraftDocument>();
  private readonly draftReceipts = new Map<string, DraftDocument>();
  private readonly review = new Map<string, MobileReviewState>();
  private readonly confirmedReviewMutations = new Set<string>();
  private readonly automaticUpdates = new Map<string, boolean>();
  private rolloverOverrides = new Map<string, boolean | null>();
  private machineMaintenance = new Map<string, MaintenancePolicy>();
  private sessionChecksRuns: CodeCheckRun[] = [
    {
      runId: "run-story-1",
      check: "check-compact",
      state: "passed",
      outputTruncated: false,
      diagnostics: [],
      truncated: false,
      exitCode: 0,
      startedAtMs: Date.UTC(2026, 11, 2, 9, 18, 0),
      finishedAtMs: Date.UTC(2026, 11, 2, 9, 20, 42),
    },
    {
      runId: "run-story-2",
      check: "web-lint",
      state: "passed",
      outputTruncated: false,
      diagnostics: [],
      truncated: false,
      exitCode: 0,
      startedAtMs: Date.UTC(2026, 11, 2, 9, 21, 0),
      finishedAtMs: Date.UTC(2026, 11, 2, 9, 21, 14),
    },
  ];

  getScenario(): LiveScenarioId {
    return this.state.scenario;
  }

  getActiveSessionId(): string {
    return this.state.activeSessionId;
  }

  getInitialSessionId(): string {
    return this.initialSessionId;
  }

  activateScenario(scenario: LiveScenarioId): void {
    for (const sid of [...this.activeTurns.keys()]) {
      this.clearTurnTimers(sid);
    }
    this.state = createLiveScenario(scenario);
    this.initialSessionId = this.state.activeSessionId;
    this.drafts.clear();
    if (scenario === "palette") this.drafts.set(PALETTE_DRAFT.id, { ...PALETTE_DRAFT });
    this.draftReceipts.clear();
    this.automaticUpdates.clear();
    this.review.clear();
    this.confirmedReviewMutations.clear();
    this.rolloverOverrides.clear();
    this.syncVersion += 10;
    this.machineRevision += 1;
    for (const sock of this.sockets) {
      this.sendBootstrap(sock, true);
    }
    for (const listener of this.scenarioListeners) listener(scenario);
    this.notifyPreview();
  }

  /** Notified after every scenario activation (fresh mock state). */
  onScenarioActivated(listener: (scenario: LiveScenarioId) => void): () => void {
    this.scenarioListeners.add(listener);
    return () => {
      this.scenarioListeners.delete(listener);
    };
  }

  isRefusingConnections(): boolean {
    return this.refusingConnections;
  }

  attachSocket(sock: MockMatrixWebSocket): void {
    this.sockets.add(sock);
    this.sendBootstrap(sock, true);
  }

  detachSocket(sock: MockMatrixWebSocket): void {
    this.sockets.delete(sock);
  }

  private broadcast(msg: Outbound): void {
    for (const sock of this.sockets) {
      sock.deliver(msg);
    }
    this.notifyPreview();
  }

  private nextSeq(sessionId: string): number {
    const list = this.state.timelines.get(sessionId) ?? [];
    const last = list[list.length - 1];
    return (last?.seq ?? 0) + 1;
  }

  private appendEvent(sessionId: string, event: ProtocolEvent & { cmid?: string }): Envelope {
    const seq = this.nextSeq(sessionId);
    const envelope = { ...event, session_id: sessionId, seq } as Envelope;
    const list = this.state.timelines.get(sessionId) ?? [];
    list.push(envelope);
    this.state.timelines.set(sessionId, list);
    this.broadcast({ type: "event", envelope });
    return envelope;
  }

  private updateSession(
    sessionId: string,
    patch: Partial<SessionMeta>,
    clearKeys: readonly ("attention" | "trashed_at_ms")[] = [],
  ): SessionMeta | undefined {
    const idx = this.state.sessions.findIndex((s) => s.id === sessionId);
    if (idx < 0) return undefined;
    const updated: SessionMeta = {
      ...this.state.sessions[idx]!,
      ...patch,
    };
    for (const k of clearKeys) {
      delete updated[k];
    }
    this.state.sessions[idx] = updated;
    if (this.profile)
      this.state.machines = machinesWithSessions(this.state.machines, this.state.sessions);
    this.broadcast({ type: "session_updated", session: updated });
    return updated;
  }

  private queueFor(sessionId: string): MockQueueWire {
    let q = this.state.queues.get(sessionId);
    if (!q) {
      q = { queue: [], drafts: [], editing: null };
      this.state.queues.set(sessionId, q);
    }
    return q;
  }

  private emitQueuePatch(sessionId: string, confirmed: string[] = [], resync = false): void {
    const q = this.queueFor(sessionId);
    this.syncVersion += 1;
    this.broadcast({
      type: "sync_patch",
      state: `queue:${sessionId}`,
      version: this.syncVersion,
      value: {
        queue: q.queue,
        drafts: q.drafts,
        editing: q.editing,
      },
      confirmed,
      resync,
    });
  }

  private sendBootstrap(sock: MockMatrixWebSocket, resync: boolean): void {
    sock.deliver({
      type: "auth_session",
      session: {
        id: "psess-story-1",
        account: "draven",
        user_id: STORYBOOK_USER_ID,
      },
    });
    sock.deliver({
      type: "client_capacity",
      capacity: {
        status: "active",
        channels: 1,
        channel_limit: 12,
        active_for_user: 1,
        active_for_service: 1,
        per_user_limit: 12,
        service_limit: 64,
      },
    });
    sock.deliver({
      type: "machines",
      revision: this.machineRevision,
      machines: this.state.machines,
      resync,
    });
    sock.deliver({
      type: "sessions",
      sessions: this.state.sessions,
    });
    this.syncVersion += 1;
    const v = this.syncVersion;
    sock.deliver({
      type: "sync_patch",
      state: "title",
      version: v,
      value: this.state.titles,
      confirmed: [],
      resync,
    });
    sock.deliver({
      type: "sync_patch",
      state: "order",
      version: v,
      value: this.state.order,
      confirmed: [],
      resync,
    });
    sock.deliver({
      type: "sync_patch",
      state: "folders",
      version: v,
      value: this.state.folders,
      confirmed: [],
      resync,
    });
    sock.deliver({
      type: "sync_patch",
      state: "workspace-order",
      version: v,
      value: this.state.workspaceOrder,
      confirmed: [],
      resync,
    });
    for (const s of this.state.sessions) {
      const opts = this.state.configOptions.get(s.id);
      if (opts) sock.deliver({ type: "config_options", session_id: s.id, options: opts });
      const events = this.state.timelines.get(s.id) ?? [];
      sock.deliver({ type: "snapshot", session_id: s.id, events, reached_start: true });
      sock.deliver({
        type: "sync_patch",
        state: `mobile-review:${s.id}`,
        version: v,
        value: this.review.get(s.id) ?? EMPTY_REVIEW,
        confirmed: [],
        resync,
      });
      const q = this.state.queues.get(s.id);
      if (q) {
        sock.deliver({
          type: "sync_patch",
          state: `queue:${s.id}`,
          version: v,
          value: q,
          confirmed: [],
          resync,
        });
      }
      const approval = this.state.callApprovals.get(s.id) ?? null;
      if (approval) {
        sock.deliver({ type: "call_approval", session_id: s.id, approval });
      }
    }
    sock.deliver({ type: "usage", snapshot: this.state.usage });
    sock.deliver({ type: "bootstrap_complete" });
  }

  private clearTurnTimers(sessionId: string): void {
    const turn = this.activeTurns.get(sessionId);
    if (!turn) return;
    for (const t of turn.timers) this.stream.cancel(t);
    this.activeTurns.delete(sessionId);
  }

  private beginTurn(sessionId: string): ActiveTurn {
    this.clearTurnTimers(sessionId);
    const turn: ActiveTurn = {
      timers: [],
      waitingRequestId: undefined,
      resumeAfterPermission: undefined,
    };
    this.activeTurns.set(sessionId, turn);
    this.updateSession(sessionId, { status: "busy" });
    return turn;
  }

  /** Schedule a stream event that only fires while `turn` is still current. */
  private later(sessionId: string, turn: ActiveTurn, delayMs: number, fn: () => void): void {
    const handle = this.stream.schedule(delayMs, () => {
      if (this.activeTurns.get(sessionId) !== turn) return;
      fn();
    });
    turn.timers.push(handle);
  }

  private endTurn(
    sessionId: string,
    turn: ActiveTurn,
    stopReason = "end_turn",
    recordedUsage?: TurnUsage,
  ): void {
    if (this.activeTurns.get(sessionId) === turn) this.activeTurns.delete(sessionId);
    const session = this.state.sessions.find((s) => s.id === sessionId);
    this.appendEvent(sessionId, {
      kind: "turn_end",
      stop_reason: stopReason,
      ...(stopReason === "end_turn"
        ? {
            usage: recordedUsage ?? {
              total_tokens: 4_820,
              input_tokens: 3_910,
              output_tokens: 910,
              cached_input_tokens: 3_120,
              uncached_input_tokens: 790,
              cache_write_tokens: 180,
              reasoning_tokens: 210,
            },
          }
        : {}),
    });
    this.updateSession(
      sessionId,
      {
        status: this.profile && stopReason.startsWith("error:") ? "interrupted" : "running",
        context_used: Math.min(
          session?.context_size ?? 1_000_000,
          (session?.context_used ?? 20_000) + 1_400,
        ),
        ...(this.profile && session?.context_size
          ? {
              usage: {
                used: Math.min(session.context_size, (session.context_used ?? 0) + 1400),
                size: session.context_size,
                raw: null,
                observed_at_ms: this.state.usage.refreshed_at_ms,
              },
            }
          : {}),
      },
      ["attention"],
    );
    this.drainQueueIfIdle(sessionId);
  }

  private finishReply(sessionId: string, turn: ActiveTurn, text: string): void {
    this.later(sessionId, turn, 260, () => {
      this.appendEvent(sessionId, {
        kind: "update",
        update: {
          sessionUpdate: "agent_message_chunk",
          content: { type: "text", text },
        },
      });
      this.later(sessionId, turn, 220, () => this.endTurn(sessionId, turn));
    });
  }

  /** Emit a gated tool call plus its permission request; the reply resumes the turn. */
  private requestPermission(
    sessionId: string,
    turn: ActiveTurn,
    toolCallId: string,
    command: string,
    onResolved: (approved: boolean) => void,
  ): void {
    const requestId = `perm-live-${this.idSeq++}`;
    turn.waitingRequestId = requestId;
    turn.resumeAfterPermission = (approved: boolean) => {
      this.appendEvent(sessionId, {
        kind: "update",
        update: {
          sessionUpdate: "tool_call_update",
          toolCallId,
          status: approved ? "completed" : "failed",
          rawOutput: {
            stdout: approved
              ? this.profile
                ? "Staging dry-run complete. No publish performed."
                : "Approved and executed cleanly."
              : "Denied by operator.",
            exitCode: approved ? 0 : 1,
            duration_ms: 640,
          },
        },
      });
      this.updateSession(sessionId, {}, ["attention"]);
      onResolved(approved);
    };
    this.updateSession(sessionId, { attention: { approvals: 1, questions: 0 } });
    this.appendEvent(sessionId, {
      kind: "permission_request",
      request_id: requestId,
      tool_call: {
        toolCallId,
        title: command,
        kind: "execute",
        rawInput: { command },
      },
      options: [
        { optionId: "allow_once", name: "Allow once", kind: "allow_once" },
        { optionId: "allow_always", name: "Always allow", kind: "allow_always" },
        { optionId: "reject_once", name: "Deny", kind: "reject_once" },
      ],
    });
  }

  private startSimulatedTurn(sessionId: string, prompt: string, cmid?: string): void {
    const session = this.state.sessions.find((s) => s.id === sessionId);
    if (!session) return;

    const turn = this.beginTurn(sessionId);
    this.appendEvent(sessionId, {
      ...(cmid ? { cmid } : {}),
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        content: { type: "text", text: prompt },
      },
    });

    const needsApproval = this.profile
      ? /staging dry.run|request approval|prepare staging/i.test(prompt)
      : /\b(approve|deploy|delete|push|permission|release)\b/i.test(prompt);
    const toolCallId = `tc-live-${this.idSeq++}`;

    const replyFor = (approved: boolean): string =>
      approved && this.profile
        ? this.profile.reply
        : approved
          ? [
              `Completed your request in **${session.title}** (\`${session.provider}\` on \`${session.machine_id ?? "hawk"}\`):`,
              "",
              `> ${prompt}`,
              "",
              "- Verified live Storybook Mock Matrix Server state & WebSocket sync.",
              "- All UI boundaries remain green (`tsxApiImports = 0`, `tsxStoreImports = 66`).",
              "",
              "You can keep chatting, switch sessions/tabs, open **Code Review**, or create a new session anytime.",
            ].join("\n")
          : "Understood — I cancelled the gated action after your denial. Tell me how you'd like to proceed.";

    this.later(sessionId, turn, 180, () => {
      this.appendEvent(sessionId, {
        kind: "update",
        update: {
          sessionUpdate: "agent_thought_chunk",
          content: {
            type: "text",
            text: `Analyzing "${prompt.slice(0, 100)}" against workspace ${session.cwd}…`,
          },
        },
      });
    });

    this.later(sessionId, turn, 420, () => {
      this.appendEvent(sessionId, {
        kind: "update",
        update: {
          sessionUpdate: "tool_call",
          toolCallId,
          name: "Bash",
          title: needsApproval
            ? (this.profile?.approvalCommand ?? "Run gated workspace action (requires approval)")
            : (this.profile?.verifyCommand ?? "Inspect workspace & run verification check"),
          kind: "execute",
          status: needsApproval ? "pending" : "in_progress",
          rawInput: {
            command: needsApproval
              ? (this.profile?.approvalCommand ?? "just deploy-preview")
              : (this.profile?.verifyCommand ?? "bun tools/check-ui-boundaries.ts"),
            cwd: session.cwd,
          },
        },
      });
    });

    this.later(sessionId, turn, 780, () => {
      if (needsApproval) {
        this.requestPermission(
          sessionId,
          turn,
          toolCallId,
          this.profile?.approvalCommand ?? `execute: ${prompt}`,
          (approved) => this.finishReply(sessionId, turn, replyFor(approved)),
        );
        return;
      }

      this.appendEvent(sessionId, {
        kind: "update",
        update: {
          sessionUpdate: "tool_call_update",
          toolCallId,
          status: "completed",
          rawOutput: {
            stdout:
              this.profile?.verifyOutput ??
              "ui boundaries ok (0 ui fetch, 0 impure barrel exports, tsxStore=66, tsxApi=0)",
            exitCode: 0,
            duration_ms: 2942,
          },
        },
      });
      this.finishReply(sessionId, turn, replyFor(true));
    });
  }

  private drainQueueIfIdle(sessionId: string): void {
    const session = this.state.sessions.find((s) => s.id === sessionId);
    if (!session || session.status === "busy" || session.paused) return;
    const q = this.queueFor(sessionId);
    if (q.queue.length === 0) return;
    const next = q.queue.shift()!;
    this.emitQueuePatch(sessionId);
    this.startSimulatedTurn(sessionId, next.text ?? "", next.id);
  }

  // ---------------------------------------------------------------------------
  // Review controls (Storybook Review runtime). Each one drives the app only
  // through the protocol events a real Matrix server would send.

  /** Session the review controls act on: the one the app opened last. */
  reviewSessionId(): string | null {
    for (const id of [this.lastOpenedSessionId, this.getInitialSessionId()]) {
      if (id && this.state.sessions.some((s) => s.id === id && s.trashed_at_ms === undefined))
        return id;
    }
    return null;
  }

  setStreamSpeed(speed: StreamSpeed): void {
    this.stream.setSpeed(speed);
  }

  streamPause(): void {
    this.stream.pause();
  }

  /** Resume a paused stream; with nothing pending, start a demo turn. */
  streamPlay(): void {
    this.stream.play();
    if (this.stream.pendingCount === 0) this.startDemoTurn();
  }

  /** Release exactly one held stream event (pausing the stream first). */
  streamStep(): void {
    this.stream.pause();
    if (this.stream.pendingCount === 0) this.startDemoTurn();
    this.stream.step();
  }

  private startDemoTurn(): void {
    const sid = this.reviewSessionId();
    if (!sid || this.activeTurns.has(sid)) return;
    if (this.state.sessions.find((s) => s.id === sid)?.attention?.approvals) return;
    this.startSimulatedTurn(
      sid,
      this.profile?.followUpPrompt ?? "Summarize the open review findings and run the web gate.",
    );
  }

  /** Drop every client socket as a network failure would (the app reconnects). */
  disconnectClients(): void {
    for (const sock of [...this.sockets]) sock.close(1006, "storybook review disconnect");
  }

  setConnection(connection: "online" | "offline" | "machine-offline"): void {
    const offline = connection === "offline";
    if (offline !== this.refusingConnections) {
      this.refusingConnections = offline;
      if (offline) this.disconnectClients();
    }
    const sid = this.reviewSessionId();
    const machineId = this.state.sessions.find((s) => s.id === sid)?.machine_id;
    let changed = false;
    this.state.machines = this.state.machines.map((m) => {
      const down = connection === "machine-offline" && m.id === machineId;
      const status = down ? "offline" : "online";
      if (m.status === status && m.connected === !down) return m;
      changed = true;
      return { ...m, status, connected: !down };
    });
    if (changed) {
      this.machineRevision += 1;
      this.broadcast({
        type: "machines",
        revision: this.machineRevision,
        machines: this.state.machines,
        resync: true,
      });
    }
  }

  setRunState(runState: "idle" | "running" | "awaiting-approval" | "error" | "interrupted"): void {
    const sid = this.reviewSessionId();
    if (!sid) return;
    const turn = this.activeTurns.get(sid);
    if (turn?.waitingRequestId) {
      this.appendEvent(sid, {
        kind: "permission_resolved",
        request_id: turn.waitingRequestId,
        option_id: null,
      });
    }
    const session = this.state.sessions.find((s) => s.id === sid);
    const wasBusy = session?.status === "busy";
    this.clearTurnTimers(sid);
    switch (runState) {
      case "idle": {
        if (session && session.status !== "running" && session.status !== "busy") {
          this.appendEvent(sid, { kind: "lifecycle", status: "running", detail: null });
        }
        if (wasBusy) this.appendEvent(sid, { kind: "turn_end", stop_reason: "cancelled" });
        this.updateSession(sid, { status: "running" }, ["attention"]);
        break;
      }
      case "running": {
        // Held: the turn stays busy until another control ends it.
        this.beginTurn(sid);
        this.appendEvent(sid, {
          kind: "update",
          update: {
            sessionUpdate: "agent_thought_chunk",
            content: { type: "text", text: "Running the full web gate before answering…" },
          },
        });
        this.appendEvent(sid, {
          kind: "update",
          update: {
            sessionUpdate: "tool_call",
            toolCallId: `tc-live-${this.idSeq++}`,
            title: "nix develop -c just check-compact",
            kind: "execute",
            status: "in_progress",
            rawInput: { command: "nix develop -c just check-compact" },
          },
        });
        break;
      }
      case "awaiting-approval": {
        this.injectApproval();
        break;
      }
      case "error": {
        if (wasBusy)
          this.appendEvent(sid, {
            kind: "turn_end",
            stop_reason: "error: worker exited with status 1",
          });
        this.appendEvent(sid, {
          kind: "lifecycle",
          status: "crashed",
          detail: "agent process exited with status 1 (signal: SIGKILL)",
        });
        this.updateSession(sid, { status: "crashed" }, ["attention"]);
        break;
      }
      case "interrupted": {
        this.appendEvent(sid, { kind: "lifecycle", status: "interrupted", detail: null });
        this.updateSession(sid, { status: "interrupted" }, ["attention"]);
        break;
      }
    }
  }

  /** A gated tool call waiting for the user's decision. */
  injectApproval(): void {
    const sid = this.reviewSessionId();
    if (!sid) return;
    if (this.state.sessions.find((s) => s.id === sid)?.attention?.approvals) return;
    const turn = this.activeTurns.get(sid) ?? this.beginTurn(sid);
    if (
      turn.waitingRequestId ||
      this.state.sessions.find((s) => s.id === sid)?.attention?.approvals
    )
      return;
    this.updateSession(sid, { status: "busy" });
    const toolCallId = `tc-live-${this.idSeq++}`;
    this.appendEvent(sid, {
      kind: "update",
      update: {
        sessionUpdate: "tool_call",
        toolCallId,
        name: "Bash",
        title: this.profile?.approvalCommand ?? "Promote the preview route (requires approval)",
        kind: "execute",
        status: "pending",
        rawInput: {
          command:
            this.profile?.approvalCommand ?? "hawk route add review.columbus.stormbird.xyz 6006",
        },
      },
    });
    this.requestPermission(
      sid,
      turn,
      toolCallId,
      this.profile?.approvalCommand ?? "hawk route add review.columbus.stormbird.xyz 6006",
      (approved) =>
        this.finishReply(
          sid,
          turn,
          approved
            ? this.profile
              ? "Staging dry-run finished; no production changes were made."
              : "Preview route promoted."
            : "Skipped the requested command after your denial.",
        ),
    );
  }

  /** A tool call that streams to completion (or failure) inside a turn. */
  injectToolCall(failed: boolean, instant = false): void {
    const sid = this.reviewSessionId();
    if (!sid) return;
    const existing = this.activeTurns.get(sid);
    const turn = existing ?? this.beginTurn(sid);
    const toolCallId = `tc-live-${this.idSeq++}`;
    const command =
      this.profile?.verifyCommand ??
      (failed ? "bun test web/src/keyboardGeometry.test.ts" : "rg -n useAppLayoutHooks web/src");
    this.appendEvent(sid, {
      kind: "update",
      update: {
        sessionUpdate: "tool_call",
        toolCallId,
        title: command,
        name: "Bash",
        kind: "execute",
        status: "in_progress",
        rawInput: { command },
      },
    });
    const complete = () => {
      this.appendEvent(sid, {
        kind: "update",
        update: {
          sessionUpdate: "tool_call_update",
          toolCallId,
          status: failed ? "failed" : "completed",
          rawOutput: failed
            ? {
                stderr:
                  this.profile?.failureOutput ??
                  "error: expect(received).toBe(expected)\n  Expected: 0.55\n  Received: 0.5\n1 fail",
                exitCode: this.profile ? 101 : 1,
                duration_ms: 3821,
              }
            : {
                stdout: this.profile?.verifyOutput ?? "web/src/main.tsx:88:  useAppLayoutHooks();",
                exitCode: 0,
                duration_ms: 2942,
              },
        },
      });
      if (!existing) this.later(sid, turn, 240, () => this.endTurn(sid, turn));
    };
    if (instant) complete();
    else this.later(sid, turn, 900, complete);
  }

  /** End the current turn with a provider error. */
  injectTurnError(): void {
    const sid = this.reviewSessionId();
    if (!sid) return;
    const turn = this.activeTurns.get(sid) ?? this.beginTurn(sid);
    if (turn.waitingRequestId) {
      this.appendEvent(sid, {
        kind: "permission_resolved",
        request_id: turn.waitingRequestId,
        option_id: null,
      });
    }
    this.clearTurnTimers(sid);
    this.endTurn(sid, turn, "error: Provider returned 529 overloaded_error: Overloaded");
  }

  private reviewItems(count: number, prefix: string, texts: readonly string[]): WireQueued[] {
    return Array.from({ length: count }, (_, i) => {
      const text = texts[i % texts.length]!;
      return {
        id: `${prefix}-review-${i + 1}`,
        text,
        content: [{ type: "text", text }],
      } as unknown as WireQueued;
    });
  }

  setQueuedCount(count: number): void {
    const sid = this.reviewSessionId();
    if (!sid) return;
    this.queueFor(sid).queue = this.reviewItems(count, "queued", [
      "Then rerun the Storybook build with the review addon.",
      "Check the landscape iPhone layout after that.",
      "Finally summarize what changed for the PR description.",
    ]);
    this.emitQueuePatch(sid);
  }

  setDraftCount(count: number): void {
    const sid = this.reviewSessionId();
    if (!sid) return;
    this.queueFor(sid).drafts = this.reviewItems(count, "draft", [
      "Ask about the keyboard detect ratio once the gate is green.",
      "Follow up: does the iPad standalone shell keep its safe area?",
      "Draft: compare Desktop leader chords with the review chord.",
    ]);
    this.emitQueuePatch(sid);
  }

  /** Publish an ACP plan with `count` entries (0 publishes an empty plan). */
  setPlanSteps(count: number): void {
    const sid = this.reviewSessionId();
    if (!sid) return;
    const steps = [
      "Repair the Storybook main config",
      "Extract useAppLayoutHooks from the app root",
      "Adapt the live app story to review mode",
      "Register review runtime settings and actions",
      "Mirror standalone and hover CSS for review",
      "Pin the keyboard detect ratio in a test",
      "Run the web gate and the Storybook build",
      "Smoke-test review mode over CDP",
    ];
    const done = Math.floor(count / 2);
    this.appendEvent(sid, {
      kind: "update",
      update: {
        sessionUpdate: "plan",
        entries: Array.from({ length: count }, (_, i) => ({
          content: steps[i % steps.length]!,
          priority: i < 3 ? "high" : "medium",
          status: i < done ? "completed" : i === done ? "in_progress" : "pending",
        })),
      },
    });
  }

  handleInbound(sock: MockMatrixWebSocket, msg: Inbound): void {
    switch (msg.type) {
      case "connection_probe": {
        sock.deliver({ type: "connection_probe", nonce: msg.nonce });
        break;
      }
      case "auth_activity":
        break;
      case "open_session": {
        this.state.activeSessionId = msg.session_id;
        this.lastOpenedSessionId = msg.session_id;
        const events = this.state.timelines.get(msg.session_id) ?? [];
        const opts = this.state.configOptions.get(msg.session_id);
        if (opts)
          sock.deliver({ type: "config_options", session_id: msg.session_id, options: opts });
        sock.deliver({ type: "snapshot", session_id: msg.session_id, events, reached_start: true });
        break;
      }
      case "prompt": {
        const text = promptTextFrom(msg.text, msg.content);
        if (text) this.startSimulatedTurn(msg.session_id, text);
        break;
      }
      case "submit": {
        const text = promptTextFrom(msg.text, msg.content);
        const session = this.state.sessions.find((s) => s.id === msg.session_id);
        if (!text || !session) break;
        const cmid = msg.cmid ?? `cmid-${this.idSeq++}`;
        if (session.status === "busy" && !msg.force) {
          const q = this.queueFor(msg.session_id);
          const item: WireQueued = {
            id: cmid,
            text,
            content: [{ type: "text", text }],
          } as unknown as WireQueued;
          if (msg.front) q.queue.unshift(item);
          else q.queue.push(item);
          this.emitQueuePatch(msg.session_id, [cmid]);
        } else {
          if (msg.force) this.clearTurnTimers(msg.session_id);
          this.emitQueuePatch(msg.session_id, [cmid]);
          this.startSimulatedTurn(msg.session_id, text, cmid);
        }
        break;
      }
      case "cancel": {
        this.clearTurnTimers(msg.session_id);
        this.appendEvent(msg.session_id, { kind: "turn_end", stop_reason: "cancelled" });
        this.updateSession(msg.session_id, { status: "running" }, ["attention"]);
        break;
      }
      case "permission": {
        const approved = msg.option_id !== "reject_once" && msg.option_id !== "reject_always";
        this.appendEvent(msg.session_id, {
          kind: "permission_resolved",
          request_id: msg.request_id,
          option_id: msg.option_id ?? null,
        });
        const turn = this.activeTurns.get(msg.session_id);
        if (turn?.waitingRequestId === msg.request_id && turn.resumeAfterPermission) {
          const resume = turn.resumeAfterPermission;
          turn.waitingRequestId = undefined;
          turn.resumeAfterPermission = undefined;
          resume(approved);
        } else {
          // Resolving a pre-seeded approval scenario permission request.
          this.updateSession(msg.session_id, { status: "running" }, ["attention"]);
          this.appendEvent(msg.session_id, {
            kind: "update",
            update: {
              sessionUpdate: "agent_message_chunk",
              content: {
                type: "text",
                text: approved
                  ? "Permission granted — Storybook preview route promoted cleanly on `hawk`."
                  : "Permission denied — skipped promoting the preview route.",
              },
            },
          });
          this.appendEvent(msg.session_id, { kind: "turn_end", stop_reason: "end_turn" });
        }
        break;
      }
      case "set_config_option": {
        const current = this.state.configOptions.get(msg.session_id) ?? [];
        const updated = current.map((o) =>
          o.id === msg.config_id ? { ...o, currentValue: String(msg.value) } : o,
        );
        this.state.configOptions.set(msg.session_id, updated);
        this.broadcast({ type: "config_options", session_id: msg.session_id, options: updated });
        break;
      }
      case "add_draft": {
        const text = promptTextFrom(msg.text, msg.content);
        const q = this.queueFor(msg.session_id);
        const id = msg.cmid ?? `draft-${this.idSeq++}`;
        q.drafts.push({ id, text, content: [{ type: "text", text }] } as unknown as WireQueued);
        this.emitQueuePatch(msg.session_id, msg.cmid ? [msg.cmid] : []);
        break;
      }
      case "edit_draft": {
        const text = promptTextFrom(msg.text, msg.content);
        const q = this.queueFor(msg.session_id);
        q.drafts = q.drafts.map((d) =>
          d.id === msg.id ? { ...d, text, content: [{ type: "text", text }] } : d,
        );
        this.emitQueuePatch(msg.session_id, msg.cmid ? [msg.cmid] : []);
        break;
      }
      case "remove_draft": {
        const q = this.queueFor(msg.session_id);
        q.drafts = q.drafts.filter((d) => d.id !== msg.id);
        this.emitQueuePatch(msg.session_id, msg.cmid ? [msg.cmid] : []);
        break;
      }
      case "clear_drafts": {
        const q = this.queueFor(msg.session_id);
        q.drafts = [];
        this.emitQueuePatch(msg.session_id);
        break;
      }
      case "activate_draft": {
        const q = this.queueFor(msg.session_id);
        const found = q.drafts.find((d) => d.id === msg.id);
        q.drafts = q.drafts.filter((d) => d.id !== msg.id);
        this.emitQueuePatch(msg.session_id, msg.cmid ? [msg.cmid] : []);
        if (found?.text) {
          this.handleInbound(sock, {
            type: "submit",
            session_id: msg.session_id,
            text: found.text,
            ...(msg.front !== undefined ? { front: msg.front } : {}),
          });
        }
        break;
      }
      case "remove_queued": {
        const q = this.queueFor(msg.session_id);
        q.queue = q.queue.filter((d) => d.id !== msg.id);
        this.emitQueuePatch(msg.session_id, msg.cmid ? [msg.cmid] : []);
        break;
      }
      case "edit_queued": {
        const text = promptTextFrom(msg.text, msg.content);
        const q = this.queueFor(msg.session_id);
        q.queue = q.queue.map((d) =>
          d.id === msg.id ? { ...d, text, content: [{ type: "text", text }] } : d,
        );
        this.emitQueuePatch(msg.session_id, msg.cmid ? [msg.cmid] : []);
        break;
      }
      case "clear_queue": {
        const q = this.queueFor(msg.session_id);
        q.queue = [];
        this.emitQueuePatch(msg.session_id);
        break;
      }
      case "queued_to_draft": {
        const q = this.queueFor(msg.session_id);
        const found = q.queue.find((d) => d.id === msg.id);
        if (found) {
          q.queue = q.queue.filter((d) => d.id !== msg.id);
          q.drafts.push(found);
          this.emitQueuePatch(msg.session_id);
        }
        break;
      }
      case "request_send_queued":
      case "force_push_queued": {
        const q = this.queueFor(msg.session_id);
        const found = q.queue.find((d) => d.id === msg.id);
        if (found) {
          q.queue = q.queue.filter((d) => d.id !== msg.id);
          this.emitQueuePatch(msg.session_id, msg.cmid ? [msg.cmid] : []);
          this.startSimulatedTurn(msg.session_id, found.text ?? "", found.id);
        }
        break;
      }
      case "rename_session": {
        this.state.titles = { ...this.state.titles, [msg.session_id]: msg.title };
        this.updateSession(msg.session_id, { title: msg.title });
        this.syncVersion += 1;
        this.broadcast({
          type: "sync_patch",
          state: "title",
          version: this.syncVersion,
          value: this.state.titles,
          confirmed: [],
        });
        break;
      }
      case "delete_session": {
        this.state.sessions = this.state.sessions.filter((s) => s.id !== msg.session_id);
        this.broadcast({ type: "session_removed", session_id: msg.session_id });
        this.broadcast({ type: "sessions", sessions: this.state.sessions });
        break;
      }
      case "trash_items": {
        const now = Date.now();
        for (const sid of msg.session_ids) {
          this.updateSession(sid, { trashed_at_ms: now });
        }
        if (msg.folder_ids.length > 0) {
          const set = new Set(msg.folder_ids);
          this.state.folders = {
            ...this.state.folders,
            folders: this.state.folders.folders.map((f) =>
              set.has(f.id) ? { ...f, trashed_at_ms: now } : f,
            ),
          };
          this.syncVersion += 1;
          this.broadcast({
            type: "sync_patch",
            state: "folders",
            version: this.syncVersion,
            value: this.state.folders,
            confirmed: [],
          });
        }
        break;
      }
      case "restore_items": {
        for (const sid of msg.session_ids) {
          this.updateSession(sid, {}, ["trashed_at_ms"]);
        }
        if (msg.folder_ids.length > 0) {
          const set = new Set(msg.folder_ids);
          this.state.folders = {
            ...this.state.folders,
            folders: this.state.folders.folders.map((f) => {
              if (!set.has(f.id)) return f;
              const { trashed_at_ms: _removed, ...rest } = f;
              return rest;
            }),
          };
          this.syncVersion += 1;
          this.broadcast({
            type: "sync_patch",
            state: "folders",
            version: this.syncVersion,
            value: this.state.folders,
            confirmed: [],
          });
        }
        break;
      }
      case "purge_items": {
        const drop = new Set(msg.session_ids);
        this.state.sessions = this.state.sessions.filter((s) => !drop.has(s.id));
        for (const sid of drop) {
          this.broadcast({ type: "session_removed", session_id: sid });
        }
        this.broadcast({ type: "sessions", sessions: this.state.sessions });
        break;
      }
      case "reset_session": {
        this.state.timelines.set(msg.session_id, []);
        this.broadcast({
          type: "snapshot",
          session_id: msg.session_id,
          events: [],
          reached_start: true,
        });
        break;
      }
      case "sync": {
        this.applySyncMutation(msg.state, msg.id, msg.name, msg.args);
        break;
      }
      default:
        break;
    }
  }

  private applySyncMutation(stateKey: string, id: string, name: string, args: unknown): void {
    const a = (args ?? {}) as Record<string, unknown>;
    this.syncVersion += 1;
    if (stateKey === "title") {
      if (name === "set" && typeof a.id === "string" && typeof a.title === "string") {
        this.state.titles = { ...this.state.titles, [a.id]: a.title };
        this.updateSession(a.id, { title: a.title });
      }
      this.broadcast({
        type: "sync_patch",
        state: "title",
        version: this.syncVersion,
        value: this.state.titles,
        confirmed: [id],
      });
      return;
    }
    if (stateKey === "order") {
      if (Array.isArray(a.order)) {
        this.state.order = a.order.filter((x): x is string => typeof x === "string");
      }
      this.broadcast({
        type: "sync_patch",
        state: "order",
        version: this.syncVersion,
        value: this.state.order,
        confirmed: [id],
      });
      return;
    }
    if (stateKey === "folders") {
      if (name === "create" && typeof a.id === "string" && typeof a.name === "string") {
        this.state.folders = {
          ...this.state.folders,
          folders: [
            ...this.state.folders.folders,
            {
              id: a.id,
              name: a.name,
              parent: typeof a.parent === "string" ? a.parent : null,
              position: this.state.folders.folders.length,
              project: typeof a.project === "string" ? a.project : null,
            },
          ],
        };
      } else if (name === "rename" && typeof a.id === "string" && typeof a.name === "string") {
        this.state.folders = {
          ...this.state.folders,
          folders: this.state.folders.folders.map((f) =>
            f.id === a.id ? { ...f, name: a.name as string } : f,
          ),
        };
      } else if (
        name === "place" &&
        typeof a.sessionId === "string" &&
        typeof a.folderId === "string"
      ) {
        this.state.folders = {
          ...this.state.folders,
          placement: { ...this.state.folders.placement, [a.sessionId]: a.folderId },
        };
      }
      this.broadcast({
        type: "sync_patch",
        state: "folders",
        version: this.syncVersion,
        value: this.state.folders,
        confirmed: [id],
      });
      return;
    }
    if (stateKey === "workspace-order") {
      this.broadcast({
        type: "sync_patch",
        state: "workspace-order",
        version: this.syncVersion,
        value: this.state.workspaceOrder,
        confirmed: [id],
      });
      return;
    }
    if (stateKey.startsWith("mobile-review:")) {
      const sessionId = stateKey.slice("mobile-review:".length);
      const current = this.review.get(sessionId) ?? EMPTY_REVIEW;
      const value = this.confirmedReviewMutations.has(id)
        ? current
        : applyMutation(mobileReviewMutators, current, { name, args });
      this.review.set(sessionId, value);
      this.confirmedReviewMutations.add(id);
      this.broadcast({
        type: "sync_patch",
        state: stateKey,
        version: this.syncVersion,
        value,
        confirmed: [id],
      });
    }
  }

  private questionPages(id: string, endpoint: string, query: URLSearchParams): Response {
    const events = this.state.timelines.get(id) ?? [];
    const roots = events.flatMap((event, index) => {
      if (event.kind !== "update" || event.update.sessionUpdate !== "user_message_chunk") return [];
      const previous = events[index - 1];
      if (previous?.kind === "update" && previous.update.sessionUpdate === "user_message_chunk")
        return [];
      const title = event.update.content?.type === "text" ? (event.update.content.text ?? "") : "";
      return [{ id: event.seq, title: title.split("\n")[0] ?? "", index }];
    });
    if (endpoint !== "question-pages") {
      const root = roots.findIndex((entry) => String(entry.id) === endpoint.split("/")[1]);
      if (root < 0) return new Response(null, { status: 404 });
      return jsonResponse({
        events: events.slice(roots[root]!.index, roots[root + 1]?.index),
        next_before_seq: null,
        reached_start: false,
      } satisfies HistoryPage);
    }
    const before = Number(query.get("before") ?? Infinity);
    const limit = Math.max(1, Math.min(100, Number(query.get("limit") ?? 64)));
    const earlier = roots.filter((entry) => entry.id < before);
    const start = Math.max(0, earlier.length - limit);
    const pages = earlier.slice(start).map(
      ({ id, title }, index) =>
        ({
          id,
          title,
          ordinal: start + index + 1,
        }) satisfies Omit<QuestionPageSummary, "id"> & { id: number },
    );
    return jsonResponse({
      total: roots.length,
      exact: true,
      pages,
      next_before_seq: start > 0 ? earlier[start]!.id : null,
    } satisfies Pick<QuestionPageIndex, "total" | "exact"> & {
      pages: (Omit<QuestionPageSummary, "id"> & { id: number })[];
      next_before_seq: QuestionPageIndex["nextBeforeSeq"];
    });
  }

  async handleHttp(url: URL, init?: RequestInit): Promise<Response | null> {
    const pathname = url.pathname;
    const method = (init?.method ?? "GET").toUpperCase();

    // Read-only Evals reads (spec chg-7c77sv §5), from the shared web fixture.
    if (pathname.startsWith("/api/evals/") && method === "GET") {
      const answer = evalsFixtureAnswer(pathname, url.searchParams);
      if (answer) return jsonResponse(answer.body, answer.status);
    }

    // 1. Product sync dataset contract (exact 5 keys required by decodeSyncDataset)
    if (pathname === "/api/sync/dataset" && method === "GET") {
      return jsonResponse({
        schema: "dravengarden.cowboy.product-sync-dataset/v1",
        dataset_id: STORYBOOK_DATASET_ID,
        user_id: STORYBOOK_USER_ID,
        database_version: 2,
        outbox_contract: "atomic-delta-v1",
      } satisfies SyncDataset);
    }

    // 2. Create session / execution session
    if (
      (pathname === "/api/sessions" || pathname === "/api/execution-sessions") &&
      method === "POST"
    ) {
      const body = init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : {};
      const id = `sess-created-${this.idSeq++}`;
      const provider = typeof body.provider === "string" ? body.provider : "claude-code";
      const machineId = typeof body.machine_id === "string" ? body.machine_id : "hawk";
      const cwd =
        typeof body.cwd === "string" && body.cwd.trim()
          ? body.cwd.trim()
          : "/srv/storage/fast0/agent/worktrees/cowboy/storybook-11";
      const initialPrompt =
        typeof body.initial_prompt === "string" ? body.initial_prompt.trim() : "";
      const folderId = typeof body.folder_id === "string" ? body.folder_id : "";

      const session: SessionMeta = {
        id,
        provider,
        provider_version: "2.1.48",
        machine_id: machineId,
        cwd,
        title: initialPrompt ? initialPrompt.slice(0, 48) : `New ${provider} session`,
        status: "running",
        origin: "web",
        supports_current_turn: true,
        context_used: 0,
        context_size: 200_000,
      };
      this.state.sessions = [session, ...this.state.sessions];
      this.state.order = [id, ...this.state.order];
      this.state.timelines.set(id, []);
      this.state.configOptions.set(id, defaultConfigOptionsFor(provider));
      if (folderId) {
        this.state.folders = {
          ...this.state.folders,
          placement: { ...this.state.folders.placement, [id]: folderId },
        };
      }
      this.broadcast({ type: "session_updated", session });
      this.broadcast({
        type: "config_options",
        session_id: id,
        options: this.state.configOptions.get(id)!,
      });
      this.broadcast({ type: "snapshot", session_id: id, events: [], reached_start: true });
      this.syncVersion += 1;
      this.broadcast({
        type: "sync_patch",
        state: `mobile-review:${id}`,
        version: this.syncVersion,
        value: EMPTY_REVIEW,
        confirmed: [],
        resync: true,
      });
      if (initialPrompt) {
        queueMicrotask(() => this.startSimulatedTurn(id, initialPrompt));
      }
      return jsonResponse({
        session_id: id,
        provider_version: "2.1.48",
        machine_id: machineId,
        cwd,
      } satisfies CreateSessionResponse);
    }

    // 3. Session bootstrap / history / info / calls / tools / fork
    const bootstrapMatch = pathname.match(/^\/api\/sessions\/([^/]+)\/bootstrap$/u);
    if (bootstrapMatch && method === "GET") {
      const sid = decodeURIComponent(bootstrapMatch[1]!);
      const events = this.state.timelines.get(sid) ?? [];
      const opts = this.state.configOptions.get(sid) ?? defaultConfigOptionsFor("claude-code");
      const messages: Outbound[] = [
        { type: "config_options", session_id: sid, options: opts },
        { type: "snapshot", session_id: sid, events, reached_start: true },
      ];
      return jsonResponse({
        messages,
        task_acknowledgements: [],
      } satisfies SessionBootstrapResponse);
    }

    const historyMatch = pathname.match(/^\/api\/history\/([^/]+)$/u);
    if (historyMatch && method === "GET") {
      return jsonResponse({
        events: [],
        reached_start: true,
        next_before_seq: null,
      } satisfies HistoryPage);
    }

    const sessionInfoMatch = pathname.match(/^\/api\/sessions\/([^/]+)\/info$/u);
    if (sessionInfoMatch && method === "GET") {
      const sid = decodeURIComponent(sessionInfoMatch[1]!);
      const s = this.state.sessions.find((x) => x.id === sid);
      if (!s) return new Response("unknown session", { status: 404 });
      const queue = this.queueFor(sid);
      return jsonResponse({
        ...s,
        event_count: this.state.timelines.get(sid)?.length ?? 0,
        queue_count: queue.queue.length,
        drafts_count: queue.drafts.length,
      } satisfies SessionInfoPayload);
    }

    const cacheProtMatch = pathname.match(/^\/api\/sessions\/([^/]+)\/cache-protection$/u);
    if (cacheProtMatch && (method === "GET" || method === "POST")) {
      return jsonResponse({
        state: "inactive",
      } satisfies DeepseekCacheProtectionStatus);
    }

    const forkMatch = pathname.match(/^\/api\/sessions\/([^/]+)\/fork$/u);
    if (forkMatch && method === "POST") {
      const parentId = decodeURIComponent(forkMatch[1]!);
      const parent = this.state.sessions.find((s) => s.id === parentId);
      const id = `sess-fork-${this.idSeq++}`;
      const forked: SessionMeta = {
        id,
        provider: parent?.provider ?? "claude-code",
        provider_version: parent?.provider_version ?? "2.1.48",
        machine_id: parent?.machine_id ?? "hawk",
        cwd: parent?.cwd ?? "/srv/storage/fast0/agent/worktrees/cowboy/storybook-11",
        title: `${parent?.title ?? "Session"} (Fork)`,
        status: "running",
        origin: "web",
        forked_from: parentId,
        supports_current_turn: true,
      };
      this.state.sessions = [forked, ...this.state.sessions];
      this.state.timelines.set(id, [...(this.state.timelines.get(parentId) ?? [])]);
      this.state.configOptions.set(id, [
        ...(this.state.configOptions.get(parentId) ?? defaultConfigOptionsFor(forked.provider)),
      ]);
      this.broadcast({ type: "session_updated", session: forked });
      return jsonResponse({ session_id: id, session: forked } satisfies SessionForkReceipt);
    }

    if (/^\/api\/sessions\/[^/]+\/watches$/u.test(pathname) && method === "GET") {
      return jsonResponse({ watches: [], child_inputs: [] } satisfies PeerWatchSnapshot);
    }
    const taskMatch = pathname.match(/^\/api\/sessions\/([^/]+)\/tasks$/u);
    if (taskMatch && method === "GET") {
      // The mock has a timeline, not a separate authoritative task ledger.
      return jsonResponse({
        session_id: decodeURIComponent(taskMatch[1]!),
        controller_boot_epoch: "storybook",
        controller_watermark_seq: 0,
        complete: false,
        active_count: 0,
        unobserved_extra_count: 0,
        items: [],
      } satisfies SessionTasks);
    }
    const artifactMatch = pathname.match(/^\/api\/sessions\/([^/]+)\/artifacts\/(tree|file)$/u);
    if (artifactMatch && method === "GET") {
      const session = this.state.sessions.find(
        (item) => item.id === decodeURIComponent(artifactMatch[1]!),
      );
      return session
        ? mockArtifactResponse(session, artifactMatch[2]!, url.searchParams)
        : jsonResponse({ code: "not_found", error: "Session not found" }, 404);
    }

    const callsMatch = pathname.match(/^\/api\/sessions\/([^/]+)\/calls(?:\/([^/]+))?$/u);
    if (callsMatch && method === "GET") {
      const calls = (this.state.managedCalls ?? []).filter(
        (call) => call.placement.parent_session_id === decodeURIComponent(callsMatch[1]!),
      );
      if (callsMatch[2]) {
        const call = calls.find((item) => item.call_id === decodeURIComponent(callsMatch[2]!));
        return call
          ? jsonResponse({ call } satisfies { call: ManagedCallDetail })
          : jsonResponse({ error: "Call not found" }, 404);
      }
      return jsonResponse({ calls: calls.map(projectCallSummaryFromDetail) } satisfies {
        calls: Awaited<ReturnType<typeof fetchCalls>>;
      });
    }
    const toolsMatch = pathname.match(/^\/api\/sessions\/([^/]+)\/tools$/u);
    if (toolsMatch) {
      const sessionId = decodeURIComponent(toolsMatch[1]!);
      const agent = this.state.sessions.find((x) => x.id === sessionId)?.provider ?? "codex";
      // Typed against the web client so shape drift fails typecheck.
      const view: SessionToolsView = {
        session_id: sessionId,
        agent,
        defaults: MOCK_AGENT_TOOLS,
        defaults_customized: false,
        override: { schema: 1 },
        effective: MOCK_AGENT_TOOLS,
        catalog: MOCK_TOOLS_CATALOG,
      };
      return jsonResponse(view);
    }

    // 4. Code Review APIs (/api/code/sessions/:id/*)
    const codeMatch = pathname.match(/^\/api\/code\/sessions\/([^/]+)\/(.+)$/u);
    if (codeMatch) {
      const endpoint = codeMatch[2]!;
      const files = this.state.codeFiles;
      if (endpoint === "manifest" && method === "GET") {
        return jsonResponse(buildCodeManifest(files));
      }
      if (endpoint === "changes" && method === "GET") {
        return jsonResponse(buildCodeChanges(files));
      }
      if (endpoint === "repository" && method === "GET") {
        return jsonResponse(buildCodeRepository(files));
      }
      if (endpoint === "tree" && method === "GET") {
        const dirPath = url.searchParams.get("path") ?? "";
        return jsonResponse(buildCodeTree(files, dirPath));
      }
      if (endpoint === "file" && method === "GET") {
        const filePath = url.searchParams.get("path") ?? "web/src/App.tsx";
        return jsonResponse(buildCodeDocument(files.get(filePath), filePath));
      }
      if ((endpoint === "diff" || endpoint === "commit-diff") && method === "GET") {
        const filePath = url.searchParams.get("path") ?? "web/src/App.tsx";
        const file = files.get(filePath);
        return jsonResponse({
          apiVersion: 1,
          path: filePath,
          revision: url.searchParams.get("oid") ?? "rev-story-live-1",
          text: file?.diff ?? "",
          truncated: false,
          added: file?.additions ?? 0,
          removed: file?.deletions ?? 0,
        } satisfies Awaited<ReturnType<typeof fetchCodeDiff>>);
      }
      if (endpoint === "search" && method === "GET") {
        const q = (url.searchParams.get("q") ?? "").toLowerCase();
        const matching = [...files.keys()].filter((p) => !q || p.toLowerCase().includes(q));
        return jsonResponse({ apiVersion: 1, files: matching } satisfies CodeSearchResults);
      }
      if (endpoint === "commit" && method === "GET") {
        const commit = buildCodeRepository(files).commits.find(
          (entry) => entry.oid === url.searchParams.get("oid"),
        );
        if (!commit) return new Response(null, { status: 404 });
        const { oid, parents, author, authoredAt, subject } = commit;
        return jsonResponse({
          apiVersion: 1,
          oid,
          parents,
          author,
          authorEmail: "draven@example.test",
          authoredAt,
          message: subject,
          files: [...files.values()].map((file) => ({ path: file.path, status: file.status })),
          filesTruncated: false,
        } satisfies GitCommitDetail);
      }
      if (endpoint === "buffer" && (method === "PUT" || method === "DELETE")) {
        const { path } = JSON.parse(String(init?.body)) as { path: string };
        return jsonResponse({
          apiVersion: 1,
          path,
          leases: method === "PUT" ? 1 : 0,
        } satisfies CodeBufferLease);
      }
      if (endpoint === "language" && method === "GET") {
        return jsonResponse({
          apiVersion: 1,
          path: url.searchParams.get("path") ?? "",
          version: [],
          diagnostics: [],
          inlayHints: [],
          semanticTokens: [],
        } satisfies CodeLanguage);
      }
      if (endpoint === "intelligence/outline" && method === "GET") {
        return jsonResponse({
          apiVersion: 1,
          path: url.searchParams.get("path") ?? "",
          symbols: [],
        } satisfies CodeOutline);
      }
      if (endpoint === "checks" && method === "POST") {
        const body = JSON.parse(String(init?.body)) as { check: string };
        const newRun: CodeCheckRun = {
          runId: `run-story-${this.idSeq++}`,
          check: body.check,
          state: "passed",
          startedAtMs: Date.now() - 800,
          finishedAtMs: Date.now(),
          outputTruncated: false,
          diagnostics: [],
          truncated: false,
          exitCode: 0,
        };
        this.sessionChecksRuns = [
          newRun,
          ...this.sessionChecksRuns.filter((run) => run.check !== newRun.check),
        ];
        return jsonResponse({ status: "accepted", run: newRun } satisfies {
          status: "accepted";
          run: CodeCheckRun;
        });
      }
      if (endpoint === "checks" && method === "GET") {
        return jsonResponse({
          apiVersion: 1,
          allowed: true,
          runnable: true,
          epoch: "story-epoch-1",
          declared: [
            {
              id: "check-compact",
              title: "just check-compact",
              format: "text",
              timeoutSeconds: 300,
            },
            { id: "web-lint", title: "web typecheck & lint", format: "text", timeoutSeconds: 120 },
          ],
          runs: this.sessionChecksRuns,
        } satisfies CodeChecks);
      }
    }

    // 5. Preferences, Maintenance, Metrics, Provider Accounts, Usage, Logs
    if (pathname === "/api/preferences/trash") {
      return jsonResponse({
        dataset: { dataset_id: STORYBOOK_DATASET_ID, user_id: STORYBOOK_USER_ID },
        preferences: {
          revision: 1,
          values: { retention_days: this.trashRetentionDays },
        },
      });
    }
    if (pathname === "/api/preferences/superagent") {
      return jsonResponse({
        dataset: { dataset_id: STORYBOOK_DATASET_ID, user_id: STORYBOOK_USER_ID },
        preferences: {
          revision: 1,
          values: {
            configuration: { sources: [], projects: {}, sessions: {} } satisfies SuperagentConfig,
          },
        },
      });
    }
    if (pathname === "/api/preferences/about") {
      return jsonResponse({
        dataset: { dataset_id: STORYBOOK_DATASET_ID, user_id: STORYBOOK_USER_ID },
        // Shape of web/src/aboutPreferences.ts AboutPreferences.
        choices: {
          usage_order: [
            { id: "claude-code", name: "Claude Code" },
            { id: "codex", name: "Codex" },
          ],
          machine_order: this.state.machines.map((m) => ({ id: m.id, name: m.display_name })),
        },
        preferences: {
          scope: "about",
          revision: 1,
          values: {
            usage_order: ["claude-code", "codex"],
            machine_order: this.state.machines.map((m) => m.id),
            usage_top_bar_hidden: [],
          },
        },
      } satisfies AboutPreferences);
    }
    // The client uses `context_rollover`; the hyphenated path is kept for older callers.
    if (
      pathname === "/api/preferences/context_rollover" ||
      pathname === "/api/preferences/context-rollover"
    ) {
      return jsonResponse({
        dataset: { dataset_id: STORYBOOK_DATASET_ID, user_id: STORYBOOK_USER_ID },
        providers: [
          { id: "claude-code", name: "Claude Code" },
          { id: "codex", name: "Codex" },
          { id: "antigravity", name: "Antigravity" },
        ].map((provider) => ({
          ...provider,
          builtin_idle_minutes: 60,
          recommended_idle_minutes: 60,
          policy_restricted: false,
          restriction: null,
          keepalive_independent: false,
        })),
        preferences: {
          scope: "context_rollover",
          revision: 1,
          values: {
            enabled: true,
            min_context_tokens: 48_000,
            idle_minutes: {},
          },
        },
      } satisfies ContextRolloverPreferencesPayload);
    }
    if (pathname === "/api/preferences") {
      if (method === "PUT" && init?.body) {
        const body = JSON.parse(String(init.body)) as {
          changes?: Record<string, unknown>;
          expected_revision?: number;
        };
        const changes = body.changes ?? {};
        if (typeof changes.retention_days === "number")
          this.trashRetentionDays = changes.retention_days;
        if (typeof changes.enabled === "boolean") this.superagentEnabled = changes.enabled;
        return jsonResponse({
          status: "committed",
          preferences: {
            revision: (body.expected_revision ?? 1) + 1,
            values: {
              retention_days: this.trashRetentionDays,
              enabled: this.superagentEnabled,
              ...changes,
            },
          },
        });
      }
      return jsonResponse({
        dataset: { dataset_id: STORYBOOK_DATASET_ID, user_id: STORYBOOK_USER_ID },
        preferences: {
          revision: 1,
          values: {
            retention_days: this.trashRetentionDays,
            enabled: this.superagentEnabled,
          },
        },
      });
    }
    const sessionRoute = pathname.match(/^\/api\/sessions\/([^/]+)\/(.+)$/u);
    if (sessionRoute) {
      const id = decodeURIComponent(sessionRoute[1]!);
      const endpoint = sessionRoute[2];
      if (endpoint === "context-rollover" && (method === "GET" || method === "PUT")) {
        if (method === "PUT" && init?.body) {
          const body = JSON.parse(String(init.body)) as { enabled: boolean | null };
          this.rolloverOverrides.set(id, body.enabled);
        }
        const override = this.rolloverOverrides.get(id) ?? null;
        const session = this.state.sessions.find((entry) => entry.id === id);
        return jsonResponse({
          policy: {
            enabled: override ?? true,
            session_override: override,
            idle_minutes: 60,
            min_context_tokens: 48_000,
          },
          context_used: session?.context_used ?? 0,
          idle_ms: null,
          due: false,
        } satisfies ContextRolloverView);
      }
      if (endpoint === "config-revert" && method === "GET") {
        return jsonResponse({ revision: 0, values: {} } satisfies ConfigRevert);
      }
      if (endpoint === "context" && method === "GET") {
        return jsonResponse({
          revision: 0,
          applied_revision: 0,
          sources: [],
          next_agent: null,
          source_sessions: [],
          delivery: null,
          max_sources: 32,
        } satisfies SessionContext);
      }
      if (endpoint === "experiments" && method === "GET") {
        return jsonResponse({
          session_id: id,
          assignments: [],
        } satisfies SessionExperimentsResponse);
      }
      if (
        method === "GET" &&
        (endpoint === "question-pages" || endpoint?.startsWith("question-pages/"))
      ) {
        return this.questionPages(id, endpoint, url.searchParams);
      }
      if (endpoint === "files" && method === "GET") {
        const query = (url.searchParams.get("q") ?? "").toLowerCase();
        const limit = Number(url.searchParams.get("limit") ?? 20);
        const files = [...this.state.codeFiles.keys()]
          .filter((path) => path.toLowerCase().includes(query))
          .slice(0, limit);
        return jsonResponse({ files } satisfies Pick<CodeSearchResults, "files">);
      }
      if (endpoint === "reload" && method === "GET") {
        return jsonResponse({
          current_version:
            this.state.sessions.find((session) => session.id === id)?.provider_version ?? "",
          automatic_updates: this.automaticUpdates.get(id) ?? false,
          upgrade_available: false,
        } satisfies SessionReloadPlan);
      }
      if (endpoint === "reload" && method === "PUT") {
        const { enabled } = JSON.parse(String(init?.body)) as { enabled: boolean };
        this.automaticUpdates.set(id, enabled);
        return jsonResponse({ enabled, when_idle: false });
      }
      if (endpoint === "reload" && method === "POST") {
        return new Response("reloading", { status: 202 });
      }
      if (endpoint === "hibernate" && method === "POST") {
        this.updateSession(id, { status: "exited" });
        return new Response("hibernating", { status: 202 });
      }
    }
    if (pathname === "/api/session-maintenance" && method === "GET") {
      // One MaintenanceMachine row per Machine (web/src/SessionMaintenancePanel).
      const now = Date.now();
      return jsonResponse(
        this.state.machines.map((m, i) => {
          const sessions = this.state.sessions.filter(
            (x) => x.machine_id === m.id && !x.trashed_at_ms,
          ).length;
          return {
            can_configure: true,
            machine: {
              id: m.id,
              display_name: m.display_name,
              capacity: { max_sessions: 8, draining: false },
              active_sessions: Math.min(sessions, 8),
              local: i === 0,
              connected: m.connected,
              resources: {
                memory_total_bytes: 64 * 2 ** 30,
                memory_available_bytes: 41 * 2 ** 30,
                memory_headroom_bytes: 24 * 2 ** 30,
                agent_memory_bytes: 6 * 2 ** 30,
                swap_total_bytes: 16 * 2 ** 30,
                swap_free_bytes: 16 * 2 ** 30,
                load_1m_milli: 1400 + i * 300,
                cpu_count: 16,
                disk_total_bytes: 2 * 2 ** 40,
                disk_available_bytes: 1.2 * 2 ** 40,
                uptime_seconds: 86_420,
                observed_at_ms: now,
              },
            },
            policy: {
              memory_reclaim: true,
              reclaim_on_capacity: true,
              auto_update_idle_sessions: true,
              ...(this.machineMaintenance.get(m.id) ?? {}),
            },
            sessions,
            working: Math.min(1, sessions),
            warm: Math.max(0, sessions - 1),
            sleeping: 0,
            starting: 0,
            updating: 0,
            waiting: [],
            crashed_workers: [],
          } satisfies MaintenanceMachine;
        }),
      );
    }
    const maintMatch = pathname.match(/^\/api\/machines\/([^/]+)\/maintenance$/u);
    if (maintMatch && method === "PUT") {
      const mid = decodeURIComponent(maintMatch[1]!);
      const body = init?.body ? (JSON.parse(String(init.body)) as Partial<MaintenancePolicy>) : {};
      const policy: MaintenancePolicy = {
        memory_reclaim: true,
        reclaim_on_capacity: true,
        auto_update_idle_sessions: true,
        ...this.machineMaintenance.get(mid),
        ...body,
      };
      this.machineMaintenance.set(mid, policy);
      return jsonResponse(policy);
    }
    if (pathname === "/api/metrics" && method === "GET") {
      const live = this.state.sessions.filter((s) => !s.trashed_at_ms).length;
      return jsonResponse({
        db_bytes: 8_388_608,
        events_rows: [...this.state.timelines.values()].reduce(
          (count, events) => count + events.length,
          0,
        ),
        sessions_live: live,
        sessions_deleted: this.state.sessions.length - live,
        daemon_rss_bytes: 184_549_376,
        observability_pending: 0,
        observability_accepted_batches: 0,
        observability_dropped_batches: 0,
        observability_failed_log_batches: 0,
        observability_failed_metric_batches: 0,
        observability_failed_trace_batches: 0,
      } satisfies ServiceMetrics);
    }
    if (pathname === "/api/provider-accounts" && method === "GET") {
      return jsonResponse({
        dataset: { dataset_id: STORYBOOK_DATASET_ID, user_id: STORYBOOK_USER_ID },
        registry: MOCK_SUBSCRIPTIONS,
        session_admission: "not_enabled",
      } satisfies SubscriptionSnapshot);
    }
    if (pathname === "/api/usage" && method === "GET") {
      return jsonResponse(this.state.usage);
    }
    if (/^\/api\/usage(?:\/[^/]+)?$/u.test(pathname) && method === "POST") {
      return jsonResponse(this.state.usage);
    }
    if (pathname === "/api/agent-tools" && method === "GET") {
      const list: AgentToolsList = {
        agents: ["codex", "claude-code"].map((agent) => ({
          agent,
          settings: MOCK_AGENT_TOOLS,
          customized: false,
        })),
        catalog: MOCK_TOOLS_CATALOG,
      };
      return jsonResponse(list);
    }
    if (pathname === "/api/cowboy-integration/skills" && method === "GET") {
      return jsonResponse(mockSkillDirectory());
    }
    if (pathname === "/api/logs" && method === "GET") {
      return jsonResponse({ items: [] } satisfies DiagnosticLogPage);
    }

    // Routes the live app calls on every load (found by Storybook Canvas'
    // unmocked-API report). Shapes follow the web client's types.
    if (pathname === "/api/usage/executors" && method === "GET") {
      return jsonResponse({
        providers: {},
        machines: this.state.machines.map((m) => ({
          id: m.id,
          name: m.display_name,
          status: m.connected ? "online" : "offline",
        })),
      } satisfies UsageExecutionSettings);
    }
    if (pathname === "/api/provider-accounts/usage" && method === "GET") {
      return jsonResponse({ accounts: [] } satisfies { accounts: NativeAccountUsage[] });
    }
    if (pathname === "/api/drafts" && method === "GET") {
      return jsonResponse({
        entries: [...this.drafts.values()].map(draftMetadata),
      } satisfies { entries: DraftMetadata[] });
    }
    if (pathname === "/api/drafts/mutations" && method === "POST") {
      const args = JSON.parse(String(init?.body)) as Omit<DraftMutationArgs, "authored_at_ms"> & {
        operation_id: string;
      };
      const receipt = this.draftReceipts.get(args.operation_id);
      if (receipt) return jsonResponse(receipt);
      const current = this.drafts.get(args.document_id) ?? null;
      if (!current && args.change.type !== "create") return new Response(null, { status: 404 });
      if (current && args.expected_revision !== expectedRevision(current, args.change)) {
        return jsonResponse({ error: "This draft changed elsewhere.", current }, 409);
      }
      const document = projectDraft(current, { ...args, authored_at_ms: Date.now() });
      if (!document) return new Response(null, { status: 404 });
      this.drafts.set(document.id, document);
      this.draftReceipts.set(args.operation_id, document);
      return jsonResponse(document);
    }
    const draft = pathname.match(/^\/api\/drafts\/([^/]+)$/u);
    if (draft && method === "GET") {
      const document = this.drafts.get(decodeURIComponent(draft[1]!));
      return document ? jsonResponse(document) : new Response(null, { status: 404 });
    }
    if (pathname === "/api/notifications/presence" && (method === "PUT" || method === "DELETE")) {
      return new Response(null, { status: 204 });
    }
    if (/^\/api\/machines\/[^/]+\/refresh$/u.test(pathname) && method === "POST") {
      return jsonResponse({ request_id: `refresh-story-${this.idSeq++}` } satisfies {
        request_id: string;
      });
    }
    if (pathname === "/api/telemetry/ui-logs" && method === "POST") {
      return new Response(null, { status: 204 });
    }
    if (/^\/api\/telemetry\/v1\/(traces|logs|metrics)$/u.test(pathname) && method === "POST") {
      return new Response(null, { headers: { "content-type": "application/x-protobuf" } });
    }
    if (pathname === "/api/experiments" && method === "GET") {
      return jsonResponse({
        experiments: [],
        next_cursor: null,
        pending_proposals_total: 0,
        policy: {
          enabled: false,
          ai_control_policy: "disabled",
          max_active_experiments: 0,
          hard_min_sessions_per_arm: 30,
          hard_min_days: 7,
          hard_srm_alpha: 0.001,
        },
      } satisfies ExperimentsListResponse);
    }
    if (pathname === "/api/auth/devices" && method === "GET") {
      return jsonResponse({ devices: [] } satisfies { devices: ProductDevice[] });
    }
    if (pathname === "/api/auth/sessions" && method === "GET") {
      return jsonResponse({
        sessions: [],
        active_clients: [],
        authorized_clients: 0,
        limit: 12,
        active_limit: 12,
        enforcement: "enforce",
      } satisfies ProductSessionInventory);
    }
    if (pathname === "/api/telemetry/binding" && method === "GET") {
      return jsonResponse({
        schema: 1,
        resolution_admission: "closed",
        journal: { state: "absent" },
      } satisfies BindingStatus);
    }
    if (/^\/api\/code\/sessions\/[^/]+\/extensions$/u.test(pathname) && method === "GET") {
      return jsonResponse({ type: "inventory", remotes: [], extensions: [] } satisfies Awaited<
        ReturnType<typeof extensionRequest>
      >);
    }
    if (/^\/api\/sessions\/[^/]+\/delivery-options$/u.test(pathname) && method === "GET") {
      return jsonResponse({
        target: null,
        steer: false,
        controls: { version: 1, next_checkpoint: false },
        status: "idle",
        paused: false,
        hold: null,
        policy: { mode: "next_turn", revision: 1 },
      } satisfies DeliveryOptions);
    }
    const accountLogins = pathname.match(/^\/api\/provider-accounts\/([^/]+)\/logins$/u);
    if (accountLogins && method === "GET") {
      const id = decodeURIComponent(accountLogins[1]!);
      const account = MOCK_SUBSCRIPTIONS.accounts.find((entry) => entry.id === id);
      if (!account) return new Response(null, { status: 404 });
      return jsonResponse({
        account_id: id,
        provider_id: account.provider_id,
        logins: [],
        next_after_machine: null,
      } satisfies SubscriptionLoginsPage &
        Pick<SubscriptionSnapshot["registry"]["accounts"][number], "provider_id"> & {
          account_id: string;
        });
    }
    const accountCache = pathname.match(/^\/api\/provider-accounts\/([^/]+)\/cache-metrics$/u);
    if (accountCache && method === "GET") {
      const id = decodeURIComponent(accountCache[1]!);
      const account = MOCK_SUBSCRIPTIONS.accounts.find((entry) => entry.id === id);
      if (!account) return new Response(null, { status: 404 });
      const window = url.searchParams.get("window") ?? "24h";
      const days = window === "30d" ? 30 : window === "7d" ? 7 : 1;
      const now = Date.now();
      return jsonResponse({
        account_id: id,
        account_label: account.label,
        provider: account.provider_id,
        provider_account_id: id,
        window,
        from_ms: now - days * 86_400_000,
        to_ms: now,
        totals: MOCK_CACHE_TOTALS,
        by_model: [],
        ...cacheObservations(now),
      } satisfies AccountCacheMetricsResponse);
    }
    const cacheMatch = pathname.match(/^\/api\/sessions\/([^/]+)\/cache-metrics$/u);
    if (cacheMatch && method === "GET") {
      const sessionId = decodeURIComponent(cacheMatch[1]!);
      const session = this.state.sessions.find((x) => x.id === sessionId);
      const now = Date.now();

      return jsonResponse({
        session_id: sessionId,
        provider: session?.provider ?? "claude-code",
        provider_account_id: "acct-storybook",
        totals: MOCK_CACHE_TOTALS,
        by_model: [{ model: "claude-opus-4-6", totals: MOCK_CACHE_TOTALS }],
        recent_turns: [],
        ...cacheObservations(now),
        strategy: {
          effective_mode: "auto",
          rollover: {
            availability: "available",
            supported: true,
            enabled: null,
            inherited: true,
            session_override: null,
            idle_minutes: 60,
            min_context_tokens: 40_000,
            due: false,
          },
          gateway_keepalive: { supported: null, enabled: null },
        },
        idle_ms: 60_000,
        context_used: 182_400,
        context_stale: false,
        active_turn: false,
        pending_work: false,
      } satisfies SessionCacheMetricsResponse);
    }

    // New-session placement: every fixture Machine hosts projects and runs
    // its providers locally (the shape web/src/projectPlacement.ts expects).
    if (pathname === "/api/project-policies" && method === "GET") {
      return jsonResponse({
        schema: 1,
        revision: `story-${this.machineRevision}`,
        default_runtime_machine_id: this.state.machines[0]?.id ?? null,
        machines: Object.fromEntries(
          this.state.machines.map((m) => [
            m.id,
            { agent_mode: "either", hosts_projects: true, remote_targets: null },
          ]),
        ),
      } satisfies ProjectPolicies);
    }
    if (pathname === "/api/project-placements" && method === "GET") {
      const machineId = url.searchParams.get("machine_id") ?? this.state.machines[0]?.id ?? "";
      const machine = this.state.machines.find((m) => m.id === machineId);
      const providers = (machine?.components ?? []).flatMap(({ id }) =>
        id.kind === "provider" && id.slot ? [id.slot] : [],
      );
      return jsonResponse({
        machine_id: machineId,
        default_runtime_machine_id: machineId || null,
        placements: providers.map((provider) => ({
          runtime_machine_id: machineId,
          provider,
          mode: "local",
        })),
      });
    }

    return null;
  }

  installWebSocketBridge(): void {
    const g = globalThis as unknown as {
      WebSocket?: typeof WebSocket;
      __cowboyNativeWebSocket__?: typeof WebSocket;
    };
    if (!g.WebSocket || g.__cowboyNativeWebSocket__) return;
    const NativeWS = g.WebSocket;
    g.__cowboyNativeWebSocket__ = NativeWS;
    const server = this;

    const BridgedWebSocket = function (
      this: unknown,
      url: string | URL,
      protocols?: string | string[],
    ) {
      const urlStr = typeof url === "string" ? url : url.href;
      const list = Array.isArray(protocols) ? protocols : protocols ? [protocols] : [];
      const isCowboySync =
        list.includes(PRODUCT_SYNC_SUBPROTOCOL) ||
        (() => {
          try {
            const parsed = new URL(urlStr, globalThis.location?.href ?? "http://localhost");
            return parsed.pathname === "/ws" || parsed.pathname.endsWith("/ws");
          } catch {
            return false;
          }
        })();
      if (isCowboySync) {
        return new MockMatrixWebSocket(urlStr, protocols, server);
      }
      return protocols !== undefined ? new NativeWS(url, protocols) : new NativeWS(url);
    } as unknown as typeof WebSocket;

    Object.assign(BridgedWebSocket, {
      CONNECTING: NativeWS.CONNECTING,
      OPEN: NativeWS.OPEN,
      CLOSING: NativeWS.CLOSING,
      CLOSED: NativeWS.CLOSED,
    });
    BridgedWebSocket.prototype = NativeWS.prototype;
    g.WebSocket = BridgedWebSocket;
  }
}

export const mockMatrixServer = new MockMatrixServer();
(globalThis as Record<string, unknown>).__matrixMockServer = mockMatrixServer;
(globalThis as Record<string, unknown>).__cowboyMockServer = mockMatrixServer;
