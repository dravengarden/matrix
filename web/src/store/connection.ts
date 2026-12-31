import { recordActionFailure, recordActionCompleted, clientCause, type ClientAction } from "../clientFailure";
import { apiFetch, apiReadBody, onServerReached } from "../api/httpClient";
import { sealUiTelemetry } from "../uiTelemetry";
import { noteStallMessage } from "../stallContext";
import { resetCallApprovals } from "../callApproval";
import { directDispatch, wireMutation } from "../deliveryUiTelemetry";
import { networkDiagnostic } from "../networkUiTelemetry";
import { acknowledgedCommand } from "../acknowledgedCommand";
import { createBootstrapPresentation } from "../bootstrapPresentation";
import { browserDeviceProtocol, clearBrowserDeviceChallengeCooldown, resetBrowserDeviceChallenge } from "../browserDevice";
import { conn } from "../clientConnection";
import {
  checkReconnectAdmission,
  classifySocketClose,
  nextGoingAwayCloseStreak,
  reconnectDelayAfterClose,
  shouldStartImmediateReconnect,
} from "../connectionRecovery.ts";
import { clearDeliveryOptionsCache } from "../deliveryPolicy";
import { newServiceOnly } from "../auth/probeLater";
import { createEarlyReconnect, earlyReconnectDelay, returnDelay } from "../earlyReconnect";
import { retryDraftRestore } from "../draftStore";
import { legacyRecordsAnnouncement } from "../legacyRecordsNotice";
import { classifyReadFailure, isTransientFailure } from "../networkRecovery";
import { reportClientLog, reportClientMetric, startClientSpan } from "../observability";
import { retryPendingEditRestore } from "../pendingEditStore";
import { interactiveClientKind, stableInteractiveClientId } from "../productSocketClient";
import { PRODUCT_SYNC_SUBPROTOCOL, ProductSyncDatasetChangedError, type SyncDataset, productSyncDatabase as syncDatabase } from "../productSyncDatabase";
import { productSyncPrincipal } from "../productSyncIdentity";
import { type Inbound, type Outbound } from "../protocol";
import { refreshProviderCatalog } from "../providerCatalogRegistry";
import { markQueueEditHoldsUnconfirmed, replayQueueEditHolds } from "../queueEditingHold";
import { setRemovalFenceDataset } from "../removedSessionFence";
import { type SessionActionOwner, SessionActionCancelled, waitForSessionAction } from "../sessionActionWait";
import { boundSocketUrl } from "../sessionDelta";
import { SOCKET_BOOTSTRAP_TIMEOUT_MS, SOCKET_UPGRADE_TIMEOUT_MS, createSocketGuards } from "../socketGuards.ts";
import { IdbPersistenceError } from "@cowboy/state-sync-idb";
import { type AbandonReason, FOREGROUND_PROBE_MS, type MeHandshake, PRODUCT_AUTH_LOST_EVENT, STALE_MS, type State } from "./types";
import { adoptSocket, closeProductSync, ensurePeeked, foregroundProbe, isConnected, liveness, notify, outage, peekedSessions, qClients, reconnect, replica, replicaTails, rt, seededCreatedLineage, setState, syncClients, telemetryOperations, waitForState } from "./state";
import { hydrateReplica, prefetch, publishSyncStatus, reportSyncStorageFailure } from "./replica";
import { hydrateSession } from "./history";
import { hydrateCachedQueues, reconcileStallWatchdogsForEverySession, restoreQueue } from "./queueCore";
import { handle } from "./inbound";

// A failed admission's asynchronous dataset/auth check owns the next retry
// until it settles. Automatic recovery hints cannot start a competing socket.
let reconnectAdmission: object | undefined;
let consecutiveGoingAwayCloses = 0;
const early = createEarlyReconnect();

function clearReconnectWork(): void {
  reconnect.cancel();
  reconnectAdmission = undefined;
}

export function abandonProductSocket(reason: AbandonReason): Promise<void> {
  rt.productSessionAbandoned = true;
  syncDatabase.stopAdmission();
  rt.productSessionPausedForAuth = false;
  if (reason === "dataset_changed") rt.datasetFenced = true;
  replicaTails.clear();
  seededCreatedLineage.clear();
  rt.lastAuthoritativeLinkMeta = null;
  rt.retainedReplicaKey = undefined;
  clearReconnectWork();
  stopLiveness();
  const current = rt.socket;
  rt.socket = undefined;
  resetCallApprovals();
  rt.socketReady = false;
  // Sign-out ends these local sync writers, not the Machine's sessions. Seal
  // synchronously so late IDB hydration / durable-send continuations cannot
  // publish into an abandoned product session. Existing outboxes are retained.
  // The replica joins the same barrier: it is discarded (sign-out) or sealed
  // before the shared database closes, never written afterwards.
  const replicaShutdown = {
    dispose: (): Promise<void> =>
      reason === "sign_out"
        ? replica.discardAll().catch((error: unknown) => console.warn("replica discard failed", error))
        : Promise.resolve(replica.seal()),
  };
  const closing = closeProductSync([...syncClients.values(), ...qClients.values(), replicaShutdown, { dispose: () => sealUiTelemetry(reason === "sign_out") }]);
  void closing.catch(() => console.warn("sync owner cleanup failed"));
  if (rt.state.connected) setState({ ...rt.state, connected: false });
  reconcileStallWatchdogsForEverySession();
  current?.close();
  publishSyncStatus();
  return closing;
}

function pauseProductSocketForAuth(): void {
  rt.productSessionPausedForAuth = true;
  clearReconnectWork();
  stopLiveness();
  const current = rt.socket;
  rt.socket = undefined;
  resetCallApprovals();
  rt.socketReady = false;
  if (rt.state.connected) setState({ ...rt.state, connected: false });
  reconcileStallWatchdogsForEverySession();
  current?.close();
  publishSyncStatus();
  globalThis.dispatchEvent(new Event(PRODUCT_AUTH_LOST_EVENT));
}

export function resumeProductSocketAfterAuthCookieChange(): void {
  if (rt.productSessionAbandoned) return;
  rt.productSessionPausedForAuth = false;
  reconnectNow("auth_cookie_changed");
}

function markAlive(): void {
  liveness.markAlive();
}

function stopLiveness(): void {
  foregroundProbe.cancel();
  liveness.stop();
}

function startLiveness(ws: WebSocket): void {
  stopLiveness();
  liveness.start({
    isOpen: () => rt.socket === ws && ws.readyState === WebSocket.OPEN,
    onStale: () => {
      // Background tabs throttle timers and socket delivery; tearing down an
      // OPEN socket while hidden causes false half_open_recovery churn. Let
      // visibilitychange/pageshow probe the socket when the user returns.
      if (globalThis.document?.visibilityState === "hidden") {
        publishSyncStatus();
        return;
      }
      // Frozen watchdog timers can run just before visibilitychange on resume.
      // Let the foreground probe own recovery instead of replacing its socket.
      recoverSocket("liveness_stale");
    },
    onCheck: publishSyncStatus, // silence may have crossed the degraded threshold
  });
}

// A suspended mobile WebSocket can remain OPEN in JS while its underlying TCP
// connection is already gone. Calling close() and waiting for onclose makes
// foreground recovery depend on the browser's close-handshake timeout. Detach
// the zombie first so its eventual callbacks cannot affect the replacement,
// then recover without waiting for its close handshake. A pending outage
// retry survives automatic recovery hints; explicit user/auth recovery may
// still replace it immediately.
function reconnectNow(reason: string): void {
  if (!productSyncPrincipal() || rt.productSessionAbandoned || rt.productSessionPausedForAuth) return;
  const stale = rt.socket;
  const silenceMs = liveness.lastMessageAt > 0 ? Math.max(0, Date.now() - liveness.lastMessageAt) : 0;
  const forced = reason === "user_retry" || reason === "auth_cookie_changed";
  if (!forced && reconnect.pending) return early.takeResumed() ? retryEarly(reason) : undefined;
  if (!forced && reconnectAdmission) return;
  if (reason === "user_retry" || reason === "auth_cookie_changed" || reason === "network_online") {
    clearBrowserDeviceChallengeCooldown();
  }
  const recoveryStale = reason === "liveness_stale" && silenceMs > STALE_MS;
  if (!forced && !shouldStartImmediateReconnect(stale?.readyState, rt.socketReady, rt.openingDataset, recoveryStale)) {
    networkDiagnostic(rt.openedSessionId, "ws.lifecycle", { action: "reconnect_coalesced" }, "breadcrumb");
    reportClientLog("info", "websocket_reconnect_coalesced", "Matrix WebSocket reconnect coalesced", {
      reason,
      ready_state: stale?.readyState ?? -1,
      visibility: document.visibilityState,
      network_online: navigator.onLine,
    });
    clearReconnectWork();
    return;
  }
  networkDiagnostic(rt.openedSessionId, "ws.lifecycle", { action: "reconnect_triggered", silence_ms: silenceMs }, "info");
  if (recoveryStale || reason === "foreground_probe_timeout") networkDiagnostic(rt.openedSessionId, "anomaly.half_open_recovery", {}, "anomaly");
  reportClientLog("warn", "websocket_reconnect_triggered", "Matrix WebSocket reconnect triggered", {
    reason,
    ready_state: stale?.readyState ?? -1,
    silence_ms: silenceMs,
    visibility: document.visibilityState,
    network_online: navigator.onLine,
  });
  outage.begin();
  const timedOut = reason === "liveness_stale" || reason === "foreground_probe_timeout";
  // Claim the loss before notifying subscribers or calling close. The
  // bound close handler only counts a socket that still owns rt.socket.
  rt.socket = undefined;
  if (timedOut && stale) outage.countFailure();
  resetCallApprovals();
  rt.socketReady = false;
  clearReconnectWork();
  const recoveryTicket = {};
  reconnectAdmission = recoveryTicket;
  stopLiveness();
  if (rt.state.connected) setState({ ...rt.state, connected: false });
  reconcileStallWatchdogsForEverySession();
  stale?.close();
  if (reconnectAdmission !== recoveryTicket) return;
  reconnectAdmission = undefined;
  if (timedOut) {
    scheduleReconnect(conn.connectionLost());
  } else {
    rt.nextConnectReason = reason;
    connect();
  }
  publishSyncStatus();
}

export function recoverSocket(reason: string): void {
  if (!productSyncPrincipal() || rt.productSessionAbandoned || rt.productSessionPausedForAuth) return;
  if (!newServiceOnly() || document.visibilityState !== "hidden") early.hint(reason);
  const current = rt.socket;
  if (current?.readyState !== WebSocket.OPEN || !rt.socketReady) {
    reconnectNow(reason);
    return;
  }
  const startedAt = performance.now();
  foregroundProbe.start(
    (nonce) => {
      rt.foregroundProbeStartedAt = startedAt;
      networkDiagnostic(rt.openedSessionId, "ws.lifecycle", { action: "probe_start" }, "breadcrumb");
      reportClientLog("info", "websocket_probe_started", "Checking the existing Matrix connection", { reason, nonce });
      current.send(JSON.stringify({ type: "connection_probe", nonce } satisfies Inbound));
    },
    () => {
      if (rt.socket !== current) return;
      networkDiagnostic(rt.openedSessionId, "anomaly.ws_probe_timeout", {}, "anomaly");
      reportClientLog("warn", "websocket_probe_timeout", "Matrix foreground probe timed out", {
        reason,
        duration_ms: performance.now() - startedAt,
        timeout_ms: FOREGROUND_PROBE_MS,
      });
      reconnectNow("foreground_probe_timeout");
    },
  );
}

/** User-driven retry from the sync status pill / status line. */
export function retrySyncNow(): void {
  reconnectNow("user_retry");
}

export function sendWithAck(
  command: Inbound,
  predicate: (snapshot: State) => boolean,
  label: string,
  prepare?: () => void,
  owner?: SessionActionOwner,
): Promise<void> {
  const action: ClientAction | undefined = command.type === "reset_session" ? "clear" :
    command.type === "delete_session" || command.type === "trash_items" ? "delete" :
    command.type === "rename_session" ? "rename" : undefined;
  const report = (work: Promise<void>): Promise<void> => action === undefined ? work : work.then(() => {
    recordActionCompleted(action, "ack");
  }, (error: unknown) => {
    if (!(error instanceof SessionActionCancelled)) recordActionFailure(action, "ack", clientCause(error));
    throw error;
  });
  if (!["reset_session", "delete_session", "trash_items"].includes(command.type)) return report(sendWithAckNow(command, predicate, label));
  const sessionId = command.type === "reset_session" ? command.session_id : undefined;
  const fingerprint = (): string => sessionId === undefined ? "" : JSON.stringify([
    rt.state.timelines.get(sessionId)?.at(-1)?.seq,
    rt.state.queues.get(sessionId), rt.state.sessions.find((session) => session.id === sessionId)?.status,
  ]);
  const before = fingerprint();
  const previousSocket = rt.socket, previousProbe = rt.confirmedActionProbe;
  const ready = (): boolean => {
    if (!isConnected()) return false;
    if (rt.socket === previousSocket && rt.confirmedActionProbe === previousProbe) return false;
    const machine = rt.state.sessions.find((session) => session.id === sessionId)?.machine_id;
    return !machine || machine === "local" || rt.state.machines.some((item) => item.id === machine && item.connected);
  };
  return report(waitForSessionAction({ label, owner, ready, reconnect: () => recoverSocket("session_action"),
    prepare: async () => {
      const connection = rt.socket;
      if (sessionId) await hydrateSession(sessionId, true, 0, true);
      if (rt.socket !== connection) throw new Error("Connection changed during sync; nothing was changed. Please try again.");
    },
    unchanged: () => fingerprint() === before,
    execute: () => { prepare?.(); return sendWithAckNow(command, predicate, label); } }));
}

function sendWithAckNow(
  command: Inbound,
  predicate: (snapshot: State) => boolean,
  label: string,
): Promise<void> {
  return acknowledgedCommand(command, predicate, label, send, waitForState);
}

/** Apply one atomic UI intent that may span several ACP options. The Controller
 * serializes the individual mutations; the UI resolves only when its projected
 * session snapshot contains every requested value. The shared acknowledgement
 * deadline restores the control if that projection is lost or normalized. */
function classifyMeHandshake(status: number | "network"): MeHandshake {
  if (status === 200) return "reconnect";
  if (status === 401 || status === 403) return "logout";
  return "keep";
}

async function probeProductAuth(): Promise<MeHandshake> {
  try {
    const response = await apiFetch("/api/auth/me", {
      expectedStatuses: [401, 403],
      signal: AbortSignal.timeout(FOREGROUND_PROBE_MS), cache: "no-store", credentials: "same-origin", headers: { accept: "application/json" },
    });
    if (response.status === 200) globalThis.dispatchEvent(new Event(PRODUCT_AUTH_LOST_EVENT));
    await apiReadBody(response, async () => { await response.body?.cancel(); }, true, "http");
    return classifyMeHandshake(response.status);
  } catch { return classifyMeHandshake("network"); }
}

function logoutProductSession(): void {
  void abandonProductSocket("auth_lost");
  globalThis.dispatchEvent(new Event(PRODUCT_AUTH_LOST_EVENT));
}

/** Replace the pending wait. The backoff keeps its pressure for the next one. */
function retryEarly(reason: string): void {
  reconnect.cancel();
  scheduleReconnect(earlyReconnectDelay(), reason);
}

// The adapter answers many legacy requests locally. Only a real response
// tells us the network is back. A tap never probes a healthy connection.
if (newServiceOnly()) {
  const wake = (): void => {
    if (!reconnect.pending || document.visibilityState === "hidden") return;
    if (early.takeActivity()) retryEarly("page_active");
  };
  globalThis.addEventListener("matrix:server-reached", wake);
  document.addEventListener("pointerdown", wake, { capture: true, passive: true });
  document.addEventListener("visibilitychange", wake);
} else onServerReached((requestStartedAt) => {
  if (!reconnect.pending || globalThis.document?.visibilityState === "hidden") return;
  if (early.takeReached(requestStartedAt)) retryEarly("server_reached");
});

function scheduleReconnect(delay: number, reason = "backoff"): void {
  if (rt.productSessionAbandoned || rt.productSessionPausedForAuth) return;
  if (reconnect.pending) return;
  if (reason === "backoff" && newServiceOnly()) {
    delay = returnDelay(outage.attempts, document.visibilityState === "hidden");
  }
  early.waiting(reason === "capacity");
  if (reason === "backoff" && early.takeResumed()) delay = Math.min(delay, earlyReconnectDelay());
  networkDiagnostic(rt.openedSessionId, "ws.lifecycle", { action: "reconnect_scheduled" }, "breadcrumb");
  reportClientLog("info", "websocket_reconnect_scheduled", "Matrix WebSocket reconnect scheduled", {
    delay_ms: delay,
    attempt: outage.attempts + 1,
  });
  reconnect.schedule(delay, () => {
    rt.nextConnectReason = reason;
    connect();
  });
  publishSyncStatus();
}

function inspectLegacyRecordsOnce(): void {
  if (rt.legacyRecordsInspected) return;
  rt.legacyRecordsInspected = true;
  void syncDatabase.legacyRecords().then((keys) => {
    if (rt.productSessionAbandoned) return;
    const announcement = legacyRecordsAnnouncement(keys);
    // Logged on every load, warned on at most one: when this notice was
    // repeating on an iPad there was no way to tell from the outside WHY, so
    // the decision is now visible in VictoriaLogs
    // (`event_name:legacy_records_notice`) even when nothing is shown.
    reportClientLog("info", "legacy_records_notice", "Legacy record notice decided", {
      reason: announcement.reason,
      retained: announcement.count,
      announced: announcement.announce,
    });
    if (announcement.announce) {
      notify("Legacy browser records were retained separately and will not be sent. Review local recovery in Settings → Info.", "warning");
    }
  }).catch((error: unknown) => {
    if (rt.productSessionAbandoned) return;
    reportClientLog("warn", "legacy_records_inspection_failed", "Legacy record inspection failed", {
      error_name: error instanceof Error ? error.name : typeof error,
      error_code: error instanceof IdbPersistenceError ? error.code : "",
    });
    notify("Local data inspection failed. Existing browser records have not been deleted.", "warning");
  });
}

export function connect(): void {
  // The module and its foreground listeners can load before ProductAuthGate
  // binds the principal. Neither the socket nor its outboxes may start then.
  if (!productSyncPrincipal() || rt.productSessionAbandoned || rt.productSessionPausedForAuth) return;
  if (rt.didHydrate) {
    openSocket();
    return;
  }
  rt.didHydrate = true;
  openSocket();
  const states = [...syncClients.keys()];
  const restorations = [...syncClients.values()].map((entry) => entry.hydrate());
  // The cached list and its presentation overlays form one screen. Waiting
  // only for these local reads keeps boot independent of the network and of
  // unrelated queue outboxes; failed reads still settle and allow the list.
  const layoutRestored = Promise.allSettled(restorations.filter((_, index) =>
    ["title", "order", "folders", "workspace-order"].includes(states[index] ?? "")
  ));
  void hydrateReplica(layoutRestored);
  void (async (): Promise<void> => {
    try {
      // Queue outboxes carry authored prompts and must not wait behind an
      // unrelated title/order cache whose IndexedDB read is blocked. Hydrate
      // both classes concurrently; each client merges safely if live state
      // arrives before its cached snapshot.
      const [restored] = await Promise.all([
        Promise.allSettled(restorations),
        Promise.allSettled([...qClients.keys()].map((session) => restoreQueue(session))),
        hydrateCachedQueues().catch((error: unknown) => {
          if (!rt.productSessionAbandoned) reportSyncStorageFailure("sync_outbox_hydrate_failed", "queue", "enumerate", error);
        }),
      ]);
      if (rt.productSessionAbandoned) return;
      // A service outbox cannot write until it adopts its baseline. Name the
      // state and storage code now, even if a later edit can retry the read.
      restored.forEach((outcome, index) => {
        if (outcome.status !== "rejected") return;
        reportSyncStorageFailure("sync_outbox_hydrate_failed", states[index] ?? "", "hydrate", outcome.reason);
      });
      // If the socket opened before a slow IndexedDB read completed, its
      // readiness callback could not see the restored outbox. Re-send now as
      // well. Mutation ids make the overlap with a simultaneous onopen safe and
      // idempotent; this closes the visible-pending-but-never-runs window.
      if (rt.socketReady && rt.socket?.readyState === WebSocket.OPEN) {
        for (const entry of syncClients.values()) entry.resend();
        clearDeliveryOptionsCache(); for (const store of qClients.values()) store.resend();
      }
    } catch (err) {
      console.warn("sync hydrate failed", err);
    }
  })();
}

function openSocket(): void {
  if (rt.productSessionAbandoned || rt.productSessionPausedForAuth || rt.openingDataset ||
      reconnect.pending || reconnectAdmission) return;
  rt.openingDataset = true;
  // The negotiated /ws handshake validates the frozen dataset against the
  // actual Service and authenticated principal. An HTTP preflight repeats that
  // check and adds a round trip to every foreground recovery. No command is
  // sent until that protocol is selected and bootstrap_complete arrives.
  void Promise.resolve().then(() => syncDatabase.ready()).then(async (dataset) => {
    setRemovalFenceDataset(dataset.dataset_id);
    // This module loads before a reloaded page has bound its account, so the
    // first read of the drafts' attachment bytes failed. The dataset is known
    // now: read them before anything can mistake the wait for a loss.
    retryDraftRestore();
    retryPendingEditRestore();
    await openBoundSocket(dataset);
    rt.openingDataset = false;
  }).catch((error) => {
    rt.openingDataset = false;
    if (!rt.productSessionAbandoned && !rt.productSessionPausedForAuth) {
      if (error instanceof ProductSyncDatasetChangedError) {
        void abandonProductSocket("dataset_changed");
        notify("The Service dataset changed. Reload before sending; existing local records are retained.", "error");
        return;
      }
      outage.countFailure();
      // A challenge/transport outage does not imply lost authentication.
      // Keep the existing connection backoff, without starting another
      // competing auth-status read on every transient failure.
      if (!isTransientFailure(classifyReadFailure(error, "Connection failed"))) {
        globalThis.dispatchEvent(new Event(PRODUCT_AUTH_LOST_EVENT));
      }
      scheduleReconnect(conn.connectionLost());
    }
  });
}

interface BoundSocketContext {
  ws: WebSocket;
  connectStartedAt: number;
  connectReason: string;
  reconnecting: boolean;
  connectionSpan: ReturnType<typeof startClientSpan>;
  guards: ReturnType<typeof createSocketGuards>;
  isReady: () => boolean;
  setReady: () => void;
  openedAt: () => number | undefined;
}

function handleBoundSocketReady(ctx: BoundSocketContext): void {
    if (ctx.isReady() || rt.socket !== ctx.ws || ctx.ws.readyState !== WebSocket.OPEN) return;
    ctx.setReady();
    rt.socketReady = true;
    rt.socketGeneration += 1; rt.socketReadyAt = Date.now();
    ctx.connectionSpan?.end();
    const readyAt = performance.now();
    const connectDurationMs = readyAt - ctx.connectStartedAt;
    const outageDurationMs = outage.durationMs();
    reportClientMetric("websocket_connect_duration_ms", connectDurationMs, {
      connection: ctx.reconnecting ? "reconnect" : "initial",
    });
    if (ctx.reconnecting) {
      reportClientMetric("websocket_reconnect_duration_ms", outageDurationMs);
      reportClientMetric("websocket_reconnect_success", 1, { reason: ctx.connectReason });
    }
    networkDiagnostic(rt.openedSessionId, "ws.lifecycle", { action: "ready" }, "info");
    reportClientLog("info", "websocket_ready", "Matrix WebSocket admitted and ready", {
      reason: ctx.connectReason,
      attempt: ctx.reconnecting ? outage.attempts : 0,
      reconnecting: ctx.reconnecting,
      connect_duration_ms: connectDurationMs,
      outage_duration_ms: outageDurationMs,
    });
    outage.recovered();
    setState({ ...rt.state, connected: true });
    conn.connectionReady();
    inspectLegacyRecordsOnce();
    // Agent options arrive over WS, while recommended presets come from the
    // Catalog. Refresh both after an upgrade even when the app stayed open.
    refreshProviderCatalog();
    if (rt.openedSessionId) {
      send({ type: "open_session", session_id: rt.openedSessionId });
      void hydrateSession(rt.openedSessionId, true);
    }
    for (const peeked of peekedSessions.keys()) ensurePeeked(peeked, true);
    replayQueueEditHolds(send);
    for (const entry of syncClients.values()) entry.resend();
    for (const store of qClients.values()) store.resend();
    reconcileStallWatchdogsForEverySession();
    ctx.guards.admitted(rt.state.sessionsLoaded);
}

function handleBoundSocketClose(ctx: BoundSocketContext, event?: Pick<CloseEvent, "code" | "wasClean">): void {
    ctx.guards.closed();
    ctx.connectionSpan?.end(event ? "error" : "timeout");
    // A superseded socket may close after its replacement has opened. It no
    // longer owns global connection state and must not raise the red banner or
    // schedule another reconnect.
    if (rt.socket !== ctx.ws) return;
    const admissionTicket = {};
    reconnectAdmission = admissionTicket;
    early.lost();
    // An admitted socket proved this epoch already. A transport disconnect
    // does not invalidate it; refreshing here inserts an HTTP request before
    // every reconnect, outside the WebSocket upgrade watchdog. Failed
    // admission still refreshes (including a Controller epoch change).
    if (!ctx.isReady()) resetBrowserDeviceChallenge();
    telemetryOperations.clear();
    rt.socket = undefined;
    resetCallApprovals();
    rt.socketReady = false;
    rt.liveBootstrapped = false;
    prefetch.cancel();
    stopLiveness();
    if (ctx.isReady()) outage.markLive();
    outage.countFailure();
    setState({ ...rt.state, connected: false });
    markQueueEditHoldsUnconfirmed();
    reconcileStallWatchdogsForEverySession();
    outage.begin();
    const socketLifetimeMs = (() => {
      const t = ctx.openedAt();
      return t === undefined ? 0 : Math.max(0, performance.now() - t);
    })();
    consecutiveGoingAwayCloses = nextGoingAwayCloseStreak(
      consecutiveGoingAwayCloses,
      event,
      socketLifetimeMs,
    );
    const goingAwayStreak = consecutiveGoingAwayCloses;
    if (event) {
      networkDiagnostic(rt.openedSessionId, "ws.lifecycle", { action: "close", status: event.code, clean: event.wasClean }, "info");
      if (!event.wasClean) networkDiagnostic(rt.openedSessionId, "anomaly.ws_close_abnormal", { status: event.code }, "anomaly");
      reportClientLog("warn", "websocket_close", "Matrix WebSocket disconnected", {
        code: event.code,
        clean: event.wasClean,
        socket_lifetime_ms: socketLifetimeMs,
        visibility: document.visibilityState,
        network_online: navigator.onLine,
      });
    }
    const closeAction = event ? classifySocketClose(event.code, rt.state.activeCapacity?.retry_after_ms) : { kind: "check_admission" } as const;
    if (closeAction.kind === "pause_for_auth") return pauseProductSocketForAuth();
    if (reconnectAdmission !== admissionTicket) return;
    if (closeAction.kind === "wait_for_capacity") {
      reconnectAdmission = undefined;
      return scheduleReconnect(closeAction.delayMs, "capacity");
    }
    void (async () => {
      // Do not put an HTTP auth probe in front of an admitted socket's retry.
      // The replacement handshake still validates the cookie and frozen dataset.
      const admission = await checkReconnectAdmission(ctx.isReady(), {
        dataset: () => syncDatabase.connection(),
        auth: probeProductAuth,
        isDatasetChanged: (error) => error instanceof ProductSyncDatasetChangedError,
      });
      const ownsRetry = reconnectAdmission === admissionTicket;
      if (ownsRetry) reconnectAdmission = undefined;
      if (admission === "dataset_changed") {
        void abandonProductSocket("dataset_changed");
        notify("The Service dataset changed. Reload before sending; existing local records are retained.", "error");
        return;
      }
      if (
        !ownsRetry || rt.productSessionAbandoned || rt.productSessionPausedForAuth ||
        rt.socket !== undefined
      ) return;
      if (admission === "logout") {
        logoutProductSession();
        return;
      }
      // 200 reconnects; 5xx / network / 404 keep the cookie and retry.
      scheduleReconnect(reconnectDelayAfterClose(conn.connectionLost(), {
        code: event?.code,
        wasClean: event?.wasClean,
        admitted: ctx.isReady(),
        online: globalThis.navigator?.onLine !== false,
        consecutiveGoingAway: goingAwayStreak,
      }));
    })();
}

function reportDeviceProofFailure(error: unknown, startedAt: number, reason: string): void {
  const failure = classifyReadFailure(error, "Device proof preparation failed");
  reportClientLog("warn", "websocket_device_proof_failed", "Matrix WebSocket device proof preparation failed", {
    duration_ms: performance.now() - startedAt,
    reason,
    failure_kind: failure.kind,
    failure_reason: failure.diagnostic,
  });
}

async function openBoundSocket(dataset: SyncDataset): Promise<void> {
  if (rt.productSessionAbandoned || rt.productSessionPausedForAuth) return;
  // A reconnect can be triggered by several independent recovery paths
  // (backoff timer, foreground watchdog, connect guard). Never let them create
  // parallel sockets: a late close from an older socket would otherwise mark a
  // newer healthy connection as down and start an endless reconnect fan-out.
  if (
    rt.socket?.readyState === WebSocket.OPEN ||
    rt.socket?.readyState === WebSocket.CONNECTING
  ) {
    return;
  }
  const connectStartedAt = performance.now();
  const connectReason = rt.nextConnectReason;
  const reconnecting = outage.active;
  const connectionSpan = startClientSpan("connect", { connection: reconnecting ? "reconnect" : "initial", reason: connectReason });
  if (reconnecting) outage.countAttempt();
  networkDiagnostic(rt.openedSessionId, "ws.lifecycle", { action: "connect_attempt" }, "breadcrumb"); reportClientLog("info", "websocket_connect_attempt", "Matrix WebSocket connection attempt", {
    reason: connectReason,
    attempt: reconnecting ? outage.attempts : 0,
    reconnecting,
    network_online: navigator.onLine,
    visibility: document.visibilityState,
  });
  rt.nextConnectReason = "unspecified";
  const socketUrl = boundSocketUrl(
    globalThis.location,
    dataset.dataset_id,
    stableInteractiveClientId(),
    interactiveClientKind(),
  );
  let deviceProtocol: string;
  try {
    deviceProtocol = await browserDeviceProtocol(socketUrl);
  } catch (error) {
    connectionSpan?.end("error");
    reportDeviceProofFailure(error, connectStartedAt, connectReason);
    throw error;
  }
  networkDiagnostic(rt.openedSessionId, "ws.lifecycle", { action: "device_proof_ready" }, "breadcrumb"); reportClientLog("info", "websocket_device_proof_ready", "Matrix WebSocket device proof prepared", {
    duration_ms: performance.now() - connectStartedAt,
    reason: connectReason,
  });
  if (rt.productSessionAbandoned || rt.productSessionPausedForAuth) return;
  const transportStartedAt = performance.now();
  const attempt = reconnecting ? Math.max(1, outage.attempts) : 1;
  const ws = new WebSocket(socketUrl, [PRODUCT_SYNC_SUBPROTOCOL, deviceProtocol]);
  // Clear the previous connection before any bootstrap replay can arrive.
  resetCallApprovals();
  adoptSocket(ws);
  let openedAt: number | undefined;
  let ready = false;
  // A socket wedged in CONNECTING would strand the UI on "Connecting…" with no
  // reconnect. Retire it before close so a stuck handshake cannot block the
  // backoff scheduler or emit a second failure through its eventual onclose.
  const guards = createSocketGuards({
    onUpgradeTimeout: () => {
      if (rt.socket !== ws || ws.readyState !== WebSocket.CONNECTING) return;
      networkDiagnostic(rt.openedSessionId, "anomaly.ws_connect_timeout", { attempt, elapsed_ms: performance.now() - connectStartedAt, phase: "upgrade", error_kind: "TimeoutError" }, "anomaly"); reportClientLog("warn", "websocket_connect_timeout", "Matrix WebSocket upgrade timed out", {
        reason: connectReason,
        attempt: reconnecting ? outage.attempts : 0,
        timeout_ms: SOCKET_UPGRADE_TIMEOUT_MS,
      });
      handleBoundSocketClose(socketCtx);
      ws.close();
    },
    onBootstrapTimeout: () => {
      if (rt.socket !== ws || ready || ws.readyState !== WebSocket.OPEN) return;
      networkDiagnostic(rt.openedSessionId, "anomaly.ws_bootstrap_timeout", { attempt, elapsed_ms: performance.now() - (openedAt ?? connectStartedAt), phase: "bootstrap", error_kind: "TimeoutError" }, "anomaly"); reportClientLog("warn", "websocket_bootstrap_timeout", "Matrix WebSocket bootstrap timed out", {
        timeout_ms: SOCKET_BOOTSTRAP_TIMEOUT_MS,
      });
      handleBoundSocketClose(socketCtx);
      ws.close();
    },
    onSessionsTimeout: () => {
      if (
        rt.socket === ws && rt.socketReady && ws.readyState === WebSocket.OPEN &&
        !rt.state.sessionsLoaded
      ) {
        ws.close();
      }
    },
  });
  const socketCtx: BoundSocketContext = {
    ws,
    connectStartedAt,
    connectReason,
    reconnecting,
    connectionSpan,
    guards,
    isReady: () => ready,
    setReady: () => { ready = true; },
    openedAt: () => openedAt,
  };
  const markSocketReady = (): void => handleBoundSocketReady(socketCtx);
  ws.onopen = (): void => {
    guards.upgraded();
    if (ws.protocol !== PRODUCT_SYNC_SUBPROTOCOL) {
      ws.close();
      return;
    }
    if (rt.socket !== ws) {
      ws.close();
      return;
    }
    clearReconnectWork();
    openedAt = performance.now();
    networkDiagnostic(rt.openedSessionId, "ws.lifecycle", { action: "open" }, "info"); reportClientLog("info", "websocket_transport_open", "Matrix WebSocket transport opened", {
      reason: connectReason,
      attempt: reconnecting ? outage.attempts : 0,
      reconnecting,
      transport_duration_ms: openedAt - transportStartedAt,
    });
    markAlive();
    startLiveness(ws);
    guards.awaitBootstrap();
  };
  const presentBootstrap = createBootstrapPresentation<Outbound>(handle);
  ws.onmessage = (e: MessageEvent<string>): void => {
    if (rt.socket !== ws || ws.protocol !== PRODUCT_SYNC_SUBPROTOCOL) return;
    markAlive(); // any frame (incl. the heartbeat) proves the socket is alive
    try {
      const message = JSON.parse(e.data) as Outbound;
      noteStallMessage();
      presentBootstrap(message);
      if (message.type === "bootstrap_complete") markSocketReady();
      else if (!ready) {
        // Capacity waiting is intentional admission, not a wedged bootstrap.
        // Re-arm when admission becomes active rather than killing its queue.
        if (message.type === "client_capacity" && message.capacity.status === "waiting") {
          guards.waitForCapacity();
        } else guards.awaitBootstrap();
      }
    } catch (err) { reportBadSocketMessage(err); }
  };
  ws.onclose = (event): void => handleBoundSocketClose(socketCtx, event);
  ws.onerror = (): void => {
    // Closing a superseded socket can emit an error after its replacement has
    // already connected. It no longer owns global state and is not an outage.
    if (rt.socket !== ws) return;
    networkDiagnostic(rt.openedSessionId, "anomaly.ws_error", { attempt, elapsed_ms: performance.now() - connectStartedAt, phase: ready ? "active" : openedAt === undefined ? "upgrade" : "bootstrap", error_kind: "WebSocketError" }, "anomaly"); reportClientLog("error", "websocket_error", "Matrix WebSocket failed", {
      reason: connectReason,
      attempt: reconnecting ? outage.attempts : 0,
      ready_state: ws.readyState,
      network_online: navigator.onLine,
    });
    if (rt.socket === ws) ws.close();
  };
}
function reportBadSocketMessage(error: unknown): void {
  recordActionFailure("socket", "parse", clientCause(error));
  console.warn("bad message", error);
}

/** Returns whether the command actually went out (socket OPEN). Durable queue
 *  mutations remain pending on `false`; ephemeral transcript sends fail. */
export function send(cmd: Inbound): boolean {
  const reorder = cmd.type === "reorder_queue" || cmd.type === "reorder_drafts" ? cmd : undefined;
  if (rt.socketReady && rt.socket && rt.socket.readyState === WebSocket.OPEN) {
    const traceparent = (cmd.type === "submit" || cmd.type === "activate_draft") && cmd.cmid
      ? telemetryOperations.submit(cmd.session_id, cmd.cmid)
      : undefined;
    rt.socket.send(JSON.stringify(cmd.type === "submit" && traceparent ? { ...cmd, traceparent } : cmd));
    if (reorder) wireMutation(reorder.session_id, reorder.type === "reorder_queue" ? "reorderQueue" : "reorderDrafts", true, reorder.order.length);
    if ("session_id" in cmd) directDispatch(cmd, true, rt.socket);
    return true;
  }
  if (reorder) wireMutation(reorder.session_id, reorder.type === "reorder_queue" ? "reorderQueue" : "reorderDrafts", false, reorder.order.length);
  if ("session_id" in cmd) directDispatch(cmd, false, rt.socket);
  return false;
}

export function reportAuthActivity(event: Event): void {
  if ("isTrusted" in event && !event.isTrusted) return;
  const now = Date.now();
  if (now - rt.lastAuthActivityAt < 60_000) return;
  if (globalThis.document?.visibilityState === "hidden") return;
  if (send({ type: "auth_activity" })) rt.lastAuthActivityAt = now;
}

// Tell the daemon the user opened/selected `id` so it revives that session's
// agent before the user types — design §7 "revive on open". Remembered so the
// id is re-asserted on every reconnect (see connect's onopen). Cheap + a
// server-side no-op when the agent is already alive, so it's fine to call on
// every navigation.
