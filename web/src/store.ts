// Single WebSocket store shared by the whole app — barrel & runtime wiring.
// Domain slices live under ./store/* in strict acyclic topological order.

import { isAppleTouchWebView, shouldReconnectOnForeground } from "./connectionRecovery.ts";
import { attachDraftDatabase } from "./draftStore";
import { STARTS_HELD } from "./ownStarts";
import { bindPendingEditRecovery } from "./pendingEditRecovery";
import { attachPendingEditDatabase } from "./pendingEditStore";
import { PRODUCT_AUTH_COOKIE_CHANGED_EVENT } from "./productAuthEvents";
import { ProductSessionEndEvent } from "./productSessionEnd";
import { productSyncDatabase as syncDatabase } from "./productSyncDatabase";
import { productSyncPrincipal } from "./productSyncIdentity";
import { refreshProviderCatalog } from "./providerCatalogRegistry";
import { setRemovalFenceDataset } from "./removedSessionFence";
import { FOREGROUND_RECOVERY_COALESCE_MS, FOREGROUND_STALE_MS } from "./store/types";
import { flushNotify, foregroundProbe, liveness, peekedSessions, qClients, replica, rt, syncClients, telemetryOperations } from "./store/state";
import { acceptsText, prefetch, publishSyncStatus, registerSync, restoreReplicaTail, schedulePrefetch } from "./store/replica";
import { commitSessions, loadUsageSnapshot } from "./store/workspace";
export { loadUsageSnapshot, requestUsageRefresh } from "./store/workspace";
import { hydrateSession } from "./store/history";
import { awaitsDraftSource, commitQueue, durableQueue, needsDraftSource, saveRecoveredSendAsDraft } from "./store/queueCore";
import { checkUnconfirmedDelivery, clearOptTimers, discardQueued, patchMessage, qAdd } from "./store/queueRecovery";
import { removeDraft, transmitCurrentTurn } from "./store/queueActions";
import { applyBootstrapMessage } from "./store/inbound";
import { abandonProductSocket, allowEarlyReconnect, connect, recoverSocket, reportAuthActivity, resumeProductSocketAfterAuthCookieChange, send, sendWithAck } from "./store/connection";
import { cancelTurn, reportRetainedClosures } from "./store/sessionActions";

Object.assign(rt.ops, {
  cancelTurn,
  reportRetainedClosures,
  applyBootstrapMessage,
  awaitsDraftSource,
  checkUnconfirmedDelivery,
  clearOptTimers,
  commitQueue,
  commitSessions,
  connect,
  discardQueued,
  durableQueue,
  hydrateSession,
  loadUsageSnapshot,
  needsDraftSource,
  patchMessage,
  prefetch,
  publishSyncStatus,
  qAdd,
  recoverSocket,
  registerSync,
  removeDraft,
  restoreReplicaTail,
  saveRecoveredSendAsDraft,
  send,
  sendWithAck,
  transmitCurrentTurn,
});

globalThis.addEventListener?.("cowboy:product-sign-out", () => telemetryOperations.clear());

// Mobile suspends a backgrounded tab (freezing timers AND often killing the
// socket without an `onclose`); on return the socket may be a zombie. Timers
// were frozen, so the watchdog above hasn't run — repaint pending canonical
// state immediately, then probe the socket and reconnect only if the probe fails.
// Keep the liveness and reconnect policy unchanged while hidden so background
// turn notifications retain their existing delivery behaviour.
if (typeof document !== "undefined") {
  const appleTouchWebView = isAppleTouchWebView(
    globalThis.navigator?.userAgent ?? "",
    globalThis.navigator?.platform ?? "",
    globalThis.navigator?.maxTouchPoints ?? 0,
  );
  const recoverForeground = (): void => {
    if (!productSyncPrincipal()) return;
    if (document.visibilityState !== "visible") {
      foregroundProbe.cancel();
      return;
    }
    if (rt.notifyScheduled) flushNotify();
    const now = Date.now();
    if (now - rt.lastForegroundRecoveryAt >= FOREGROUND_RECOVERY_COALESCE_MS) rt.visibleSince = now;
    // iOS can dispatch both visibilitychange and pageshow for one foreground
    // transition. Coalesce refresh work; the probe and bootstrap guards also
    // preserve recovery when events arrive farther apart than this window.
    if (now - rt.lastForegroundRecoveryAt < FOREGROUND_RECOVERY_COALESCE_MS) return;
    if (rt.state.connected) {
      refreshProviderCatalog();
      if (rt.openedSessionId && rt.state.transcriptSources.get(rt.openedSessionId)?.source === "replica") {
        void hydrateSession(rt.openedSessionId);
      }
      for (const peeked of peekedSessions.keys()) {
        if (rt.state.transcriptSources.get(peeked)?.source === "replica") {
          void hydrateSession(peeked);
        }
      }
      schedulePrefetch();
    }
    if (
      shouldReconnectOnForeground(
        rt.socket?.readyState,
        now - liveness.lastMessageAt,
        FOREGROUND_STALE_MS,
        appleTouchWebView,
        rt.socketReady,
        rt.openingDataset,
      )
    ) {
      rt.lastForegroundRecoveryAt = now;
      recoverSocket(appleTouchWebView ? "apple_foreground" : "foreground_stale");
    } else allowEarlyReconnect();
  };
  document.addEventListener("visibilitychange", recoverForeground);
  globalThis.addEventListener("pageshow", recoverForeground);
  globalThis.addEventListener("online", () => {
    if (!productSyncPrincipal()) return;
    publishSyncStatus();
    recoverSocket("network_online");
  });
  globalThis.addEventListener("offline", publishSyncStatus);
  globalThis.addEventListener(STARTS_HELD, publishSyncStatus);
  globalThis.addEventListener("cowboy:product-sign-out", (event) => {
    const closing = abandonProductSocket("sign_out");
    if (event instanceof ProductSessionEndEvent) event.waitUntil(closing);
  });
  globalThis.addEventListener(
    PRODUCT_AUTH_COOKIE_CHANGED_EVENT,
    resumeProductSocketAfterAuthCookieChange,
  );
}

if (typeof globalThis.document !== "undefined") {
  for (const type of ["pointerdown", "touchstart", "keydown"] as const) {
    globalThis.document.addEventListener(type, reportAuthActivity, {
      capture: true,
      passive: true,
    });
  }
}

// --- Local replica (docs/offline-first-sync.md) -----------------------------
// Last known server-derived state, painted before the socket answers. Every
// value is a cache the next broadcast replaces; nothing here is ever sent.
// Composer drafts keep their attachment bytes beside the replica caches.
setRemovalFenceDataset(syncDatabase.rememberedDatasetId());

attachDraftDatabase(syncDatabase);

attachPendingEditDatabase(syncDatabase);

if (typeof document !== "undefined") {
  const typed = (event: Event): void => {
    if (acceptsText(event.target)) rt.lastEditorInputAt = Date.now();
  };
  for (const type of ["keydown", "input", "paste"]) {
    document.addEventListener(type, typed, { capture: true, passive: true });
  }
  document.addEventListener("compositionstart", (event) => {
    rt.editorComposing = true;
    typed(event);
  }, { capture: true, passive: true });
  document.addEventListener("compositionend", (event) => {
    rt.editorComposing = false;
    typed(event);
  }, { capture: true, passive: true });
}

bindPendingEditRecovery({
  pendingMutationIds: (sessionId) => rt.productSessionAbandoned
    ? undefined
    : qClients.get(sessionId)?.pending().map((mutation) => mutation.id),
  park: (sessionId, record, cmid) => qAdd("drafts", sessionId, record.text, record.attachments, {
    origin: "composer",
    cmid,
  }),
});

// Final flush of every IndexedDB sync cache on page hide/background. Normal use
// already debounce-saves, so this only captures the last sub-debounce change.
// Visibility arrives earlier than pagehide on iOS and gives transactions more
// time to commit; pagehide remains the final fallback.
if (typeof globalThis.addEventListener === "function") {
  const flushLocalState = (): void => {
    if (!productSyncPrincipal() || rt.productSessionAbandoned) return;
    for (const entry of syncClients.values()) {
      void entry.flush().catch(() => undefined);
    }
    for (const client of qClients.values()) {
      void client.flush().catch(() => undefined);
    }
    void replica.flush().catch(() => undefined);
  };
  globalThis.addEventListener("pagehide", flushLocalState);
  globalThis.addEventListener("visibilitychange", () => {
    if (globalThis.document?.visibilityState === "hidden") flushLocalState();
  });
}

export { conn } from "./clientConnection";
export type { MobileReviewTabState, MobileReviewState } from "./mobileReviewState";
export { useQueueEditHoldStatus } from "./queueEditingHold";
export { type ErrorNotice, type QueuedMessage, type State, type TranscriptSource, contentOf, type SessionObligations, type HeldDeliverySummary, type TrashSelection } from "./store/types";
export { sessionTurnActivityAt, peekSession, holdStorePresentation, canonicalTimeline, notify, notifySessionMachineWait, useConnected, subscribe, readPresentedDrafts, useStore, currentSessions, currentSessionFolders, useStoreSelector } from "./store/state";
export { readPresentedTranscriptStatus } from "./store/state";
export { useCachedTailSessions, useSessionTailCached, prefetchSessionTail, useHeldDeliveries, heldDeliveryDetails, saveHeldDeliveryAsDraft, hasPendingPriorSends, useSessionObligations, useSyncStatus, getSyncStatus, canApplyUpdateNow } from "./store/replica";
export { useMobileReviewState, mutateMobileReview, trashFolderKeeping, stopAndTrashSession, trashItems, restoreItems, purgeItems, createSessionFolder, renameSessionFolder, renameSessionFolderAcknowledged, moveSessionFolder, reorderSessionFolders, bindSessionFolderProject, setSessionFolderDefault, setSessionFolderDefaults, placeSessions, removeSessionFolder, organizeSessionsByProject, renameSession, renameSessionAcknowledged, reorderWorkspaceItems, reorderSessions, reorderQueue, reorderDrafts } from "./store/workspace";
export { loadOlder, loadPreviousQuestionPage, loadQuestionPage, isQuestionPageLoaded, releaseFollowedHistory, releaseInactiveHistory } from "./store/history";
export { retryQueued, discardQueued, returnFailedQueued, returnFailedMessage, retryMessage, discardMessage } from "./store/queueRecovery";
export { currentTurnPrompt } from "./store/currentTurnSend";
export { submitPrompt, wrapUpPrompt, wrapUpQueued, frontPrompt, confirmedPending, reconcileStagedQueue, requestSendQueued, editQueued, removeQueued, clearQueue, resetSession, setPaused, pauseQueueConfirmed, retryTurn, setQueueEditing, addDraft, copyDocumentToSession, removeCopiedDraft, removeDraftIfUnchanged, editDraft, removeDraft, clearDrafts, activateDraft, activateAllDrafts, scheduleDraft, unscheduleDraft, waitForPendingEdit, queuedToDraft, moveDraft } from "./store/queueActions";
export { retrySyncNow, sendWithAck, send } from "./store/connection";
export { cancelSubagent, cancelTurn, deleteSession, markSessionHydrated, openSession, retrySessionHydration, seedCreatedSession, setSessionConfigOptions } from "./store/sessionActions";
