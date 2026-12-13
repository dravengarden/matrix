import { recordActionFailure, recordActionCompleted } from "./clientFailure";
import { UI_DOMAIN_EVENTS, type UiSignalCode } from "./signalCodes.generated";
import {
  recordUiAnomaly,
  recordUiBreadcrumb,
  recordUiEvent,
  sanitizeUiTraceId,
  type UiTelemetryFields,
  type UiTelemetryClient,
} from "./uiTelemetry";

type Domain = "draft" | "queue" | "delivery";
type DomainEvent<D extends Domain> = D extends Domain ? keyof (typeof UI_DOMAIN_EVENTS)[D] : never;
export function deliveryDiagnostic<D extends Domain>(
  domain: D,
  sessionId: string,
  event: DomainEvent<D>,
  fields: UiTelemetryFields = {},
  level: "breadcrumb" | "info" | "anomaly" = "info",
  client?: UiTelemetryClient,
): void {
  const trace = sanitizeUiTraceId("s", sessionId);
  const code = (UI_DOMAIN_EVENTS[domain] as Record<string, UiSignalCode>)[event];
  if (!code) return; // A mixed-domain call never manufactures a new code.
  if (client) {
    if (level === "anomaly") client.anomaly(domain, code, code, fields, trace);
    else if (level === "breadcrumb") client.breadcrumb(domain, code, code, fields, trace);
    else client.record(domain, "info", code, code, fields, trace);
    return;
  }
  if (level === "anomaly") recordUiAnomaly(domain, code, code, fields, trace);
  else if (level === "breadcrumb") recordUiBreadcrumb(domain, code, code, fields, trace);
  else recordUiEvent(domain, "info", code, code, fields, trace);
}
// Page-local structural revision: mirror and IndexedDB writes of the same
// immutable draft object correlate even if the asynchronous write settles later.
let nextDraftRevision = 0;
const draftRevisions = new WeakMap<object, number>();
function diagnosticDraftRevision(draft: object | null): number {
  if (draft === null) return ++nextDraftRevision;
  const existing = draftRevisions.get(draft);
  if (existing !== undefined) return existing;
  const revision = ++nextDraftRevision;
  draftRevisions.set(draft, revision);
  return revision;
}

export function draftLocal(
  sessionId: string,
  action: "persist" | "restore" | "clear" | "discard",
  draft: { text: string; attachments: readonly unknown[] } | null,
  storage: "ls" | "idb",
  client?: UiTelemetryClient,
): void {
  deliveryDiagnostic(
    "draft",
    sessionId,
    ({ persist: "local.persist", restore: "local.restore", clear: "local.clear", discard: "local.discard" } as const)[action],
    {
      doc_len: draft?.text.length ?? 0,
      attachment_count: draft?.attachments.length ?? 0,
      storage,
      revision: diagnosticDraftRevision(draft),
    },
    action === "restore" ? "info" : "breadcrumb",
    client,
  );
}

export async function observeMutation<T>(
  sessionId: string,
  action: string,
  id: string,
  queueLength: number,
  run: () => Promise<T>,
  rowId?: string,
  outbox?: { target: string; connected: boolean; attachment_count: number },
  captureId?: string,
): Promise<T> {
  const start = performance.now();
  const draft = action.endsWith("Draft") && action !== "returnQueuedToDraft";
  const report = (ok: boolean) =>
    deliveryDiagnostic(
      draft ? "draft" : "queue",
      sessionId,
      ok
        ? draft
          ? "server.action"
          : "mutation"
        : draft
          ? "anomaly.server_action_failed"
          : "anomaly.mutation_failed",
      {
        action,
        row_id: draft ? undefined : rowId,
        draft_id: draft ? rowId : undefined,
        op_id: id,
        cmid: draft ? undefined : captureId,
        queue_len: queueLength,
        duration_ms: performance.now() - start,
        outcome: ok ? "ok" : "error",
        via: "local_durable",
        error_kind: ok ? undefined : "mutation",
      },
      ok ? "info" : "anomaly",
    );
  const reportOutbox = (ok: boolean) =>
    deliveryDiagnostic(
      "delivery",
      sessionId,
      ok ? "outbox.persist" : "anomaly.outbox_persist_failed",
      { ...outbox, cmid: id, duration_ms: performance.now() - start, outcome: ok ? "ok" : "error" },
      ok ? "info" : "anomaly",
    );
  try {
    const value = await run();
    report(true);
    if (outbox) reportOutbox(true);
    return value;
  } catch (error) {
    report(false);
    if (outbox) reportOutbox(false);
    throw error;
  }
}

// Track only recent, locally originating operation IDs. Eviction is harmless:
// a restored outbox or a late echo still produces a receipt without latency.
const dispatchedAt = new Map<string, number>();
export function deliveryDispatch(
  sessionId: string,
  mutator: string,
  cmid: string,
  sent: boolean,
  socket?: WebSocket | null,
): void {
  if (sent && !dispatchedAt.has(cmid)) {
    if (dispatchedAt.size >= 384) {
      const oldest = dispatchedAt.keys().next().value;
      if (oldest !== undefined) dispatchedAt.delete(oldest);
    }
    dispatchedAt.set(cmid, performance.now());
  }
  deliveryDiagnostic(
    "delivery",
    sessionId,
    "ws.dispatch",
    { mutator, cmid, sent, ws_state: socket?.readyState, buffered_bytes: socket?.bufferedAmount },
    "breadcrumb",
  );
}

export function deliveryEcho(
  sessionId: string,
  cmid: string,
  via: "echo" | "patch" | "snapshot",
): void {
  const started = dispatchedAt.get(cmid);
  dispatchedAt.delete(cmid);
  deliveryDiagnostic("delivery", sessionId, "echo.reconcile", {
    cmid,
    via,
    latency_ms: started === undefined ? undefined : performance.now() - started,
  });
}

export type SettlementOutcome =
  | "cleared"
  | "prefix_stripped"
  | "deferred_ime"
  | "unmounted_cleared"
  | "skipped_edited"
  | "skipped_stale"
  | "skipped_composing"
  | "consume_failed";

export function settlementReporter(
  sessionId: string,
  capture: { text: string; attachments: readonly unknown[]; cmid?: string; draftRevision: number },
  mode?: string,
  client?: UiTelemetryClient,
) {
  const started = performance.now();
  const captured_len = capture.text.length;
  const sent_attachments = capture.attachments.length;
  if (mode !== undefined)
    deliveryDiagnostic(
      "delivery",
      sessionId,
      "send.captured",
      {
        cmid: capture.cmid,
        mode,
        doc_len: captured_len,
        attachment_count: sent_attachments,
        draft_rev: capture.draftRevision,
      },
      "info",
      client,
    );
  return (
    outcome: SettlementOutcome,
    current_len: number,
    remaining_attachments: number,
    stripped_len = 0,
  ) => {
    const skipped = outcome.startsWith("skipped_") || outcome === "consume_failed";
    deliveryDiagnostic(
      "delivery",
      sessionId,
      skipped ? "anomaly.settle_skipped" : "settle",
      {
        outcome,
        cmid: capture.cmid,
        captured_len,
        current_len,
        stripped_len,
        sent_attachments,
        remaining_attachments,
        duration_ms: performance.now() - started,
      },
      skipped ? "anomaly" : "info",
      client,
    );
  };
}

export function sendBlocked(
  sessionId: string,
  reason:
    | "committing"
    | "not_sendable"
    | "composing"
    | "pending_attachments"
    | "no_binding"
    | "capture_failed"
    | "system_session"
    | "unmounted"
    | "empty",
): void {
  deliveryDiagnostic(
    "delivery",
    sessionId,
    "send.blocked",
    { reason },
    reason === "capture_failed" || reason === "no_binding" ? "anomaly" : "info",
  );
}

export function wireMutation(
  sessionId: string,
  action: string,
  sent: boolean,
  queueLength?: number,
  rowId?: string,
): void {
  const draft = action === "moveDraft" || action === "reorderDrafts";
  deliveryDiagnostic(
    draft ? "draft" : "queue",
    sessionId,
    sent
      ? draft
        ? "server.action"
        : "mutation"
      : draft
        ? "anomaly.server_action_failed"
        : "anomaly.mutation_failed",
    {
      action,
      row_id: draft ? undefined : rowId,
      draft_id: draft ? rowId : undefined,
      queue_len: queueLength,
      outcome: sent ? "sent" : "offline",
      error_kind: sent ? undefined : "offline",
    },
    sent ? "info" : "anomaly",
  );
}

export function mutationRejected(
  sessionId: string,
  action: string,
  opId: string,
  rowId: string | undefined,
  outcome: string,
): void {
  const draft = action.endsWith("Draft") && action !== "returnQueuedToDraft";
  deliveryDiagnostic(
    draft ? "draft" : "queue",
    sessionId,
    draft ? "anomaly.server_action_failed" : "anomaly.mutation_failed",
    {
      action,
      op_id: opId,
      row_id: draft ? undefined : rowId,
      draft_id: draft ? rowId : undefined,
      outcome: "error",
      error_kind: outcome,
    },
    "anomaly",
  );
}

export function currentTurnReporter(
  sessionId: string,
  mode: "steer" | "tool_boundary" | "wrap_up",
  targetOk: boolean,
  opId?: string,
) {
  const started = performance.now();
  return <T extends string>(outcome: T): T => {
    const ok =
      outcome === "injected" ||
      outcome === "submitted" ||
      outcome === "queued" ||
      outcome === "dispatched";
    deliveryDiagnostic(
      "delivery",
      sessionId,
      ok ? "current_turn" : "anomaly.current_turn_failed",
      { mode, target_ok: targetOk, outcome, op_id: opId, duration_ms: performance.now() - started },
      ok ? "info" : "anomaly",
    );
    return outcome;
  };
}

// Non-outbox commands also cross the socket, but have no delivery cmid.
// Durable commands are reported by the outbox dispatcher, not again here.
const DIRECT_MUTATORS = new Set([
  "reorder_queue",
  "reorder_drafts",
  "move_draft",
  "set_paused",
  "clear_queue",
  "clear_drafts",
  "activate_all_drafts",
  "set_queue_editing",
]);
export function directDispatch(
  command: { type: string; session_id?: string },
  sent: boolean,
  socket?: WebSocket | null,
): void {
  if (command.session_id === undefined || !DIRECT_MUTATORS.has(command.type)) return;
  const action = command.type === "submit" ? "send" : "queue";
  if (!sent) recordActionFailure(action, "dispatch", "socket_unready");
  else recordActionCompleted(action, "dispatch");
  deliveryDiagnostic(
    "delivery",
    command.session_id,
    "ws.dispatch",
    {
      mutator: command.type,
      sent,
      ws_state: socket?.readyState,
      buffered_bytes: socket?.bufferedAmount,
    },
    "breadcrumb",
  );
}
