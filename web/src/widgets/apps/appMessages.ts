import { apiFetch, apiFetchJson } from "../../api/httpClient";
import { clearDualStorage, readDualPrefixedEntries, writeDualStorage } from "../../storageCompat";
// Drain confirmations saved by Matrix clients before executable widgets retired.

/** One confirmation: frozen when the app asked, sent unchanged. */
type PendingAppMessage = {
  occurrence: string;
  sessionId: string;
  widgetId: string;
  nodeId: string;
  codeSha256: string;
  text: string;
  textSha256: string;
  /** `sending` survives a reload as an uncertain send to retry. */
  state: "confirming" | "sending";
  /** When the person confirmed it; old uncertain sends are given up. */
  savedAtMs?: number;
  /** An `mcp_app` view's frame lease (docs/widget-apps-mcp.md §6). */
  lease?: string;
};

type AppMessageResult =
  | { kind: "sent" }
  | { kind: "refused"; code: string; message: string; final: boolean };

type Transport = (
  url: string,
  body: unknown,
) => Promise<{ status: number; body: Record<string, unknown> }>;

const post: Transport = async (url, body) => {
  const response = await apiFetch(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  return {
    status: response.status,
    body: (await apiFetchJson(response).catch(() => ({}))) as Record<string, unknown>,
  };
};

const OUTBOX = "matrix:app-outbox:";
const LEGACY_OUTBOX = "cowboy:app-outbox:";

function save(pending: PendingAppMessage): boolean {
  try {
    writeDualStorage(OUTBOX + pending.occurrence, JSON.stringify(pending));
    return true;
  } catch {
    return false;
  }
}

function forget(pending: PendingAppMessage): void {
  clearDualStorage(OUTBOX + pending.occurrence, LEGACY_OUTBOX + pending.occurrence);
}

/** Every uncertain send left in this browser's outbox. */
function pendingAppMessages(): PendingAppMessage[] {
  const found: PendingAppMessage[] = [];
  for (const raw of readDualPrefixedEntries(OUTBOX, LEGACY_OUTBOX).values()) {
    try {
      const value = JSON.parse(raw) as PendingAppMessage | null;
      if (value?.state === "sending") found.push(value);
    } catch {}
  }
  return found;
}

const REFUSALS: Readonly<Record<string, string>> = {
  app_retired: "Interactive widgets have been retired. This message was not sent.",
  app_updated: "The agent updated this app, so this message was not sent.",
  closed: "The agent closed this widget.",
  invalid_message: "The app's message contains characters Matrix will not send.",
  context_pending: "Finish the pending context change first.",
  session_unavailable: "This session cannot take messages now.",
  lease_ended: "This view stopped, so its message was not sent.",
  not_granted: "This view is not allowed to send messages.",
};

function url(pending: PendingAppMessage): string {
  const part = encodeURIComponent;
  return `/api/sessions/${part(pending.sessionId)}/widgets/${part(pending.widgetId)}/apps/${part(pending.nodeId)}/messages`;
}

// Refusals that may pass (sign-in, rate limits, a pending context change)
// keep the outbox entry; the others are the Controller's final answer.
const TRANSIENT_STATUS = new Set([401, 403, 408, 425, 429]);
const TRANSIENT_CODES = new Set(["context_pending"]);

// One request per occurrence at a time: the confirmation and background
// recovery share it, so neither reports a result the other contradicts.
const inFlight = new Map<string, Promise<AppMessageResult>>();

/** Sends a confirmed message under its own occurrence. Nothing is sent
 *  unless the outbox entry was saved first. */
function sendAppMessage(pending: PendingAppMessage): Promise<AppMessageResult> {
  const running = inFlight.get(pending.occurrence);
  if (running) return running;
  const attempt = transmit(pending).finally(() => inFlight.delete(pending.occurrence));
  inFlight.set(pending.occurrence, attempt);
  return attempt;
}

async function transmit(pending: PendingAppMessage): Promise<AppMessageResult> {
  const sending: PendingAppMessage = {
    ...pending,
    state: "sending",
    savedAtMs: pending.savedAtMs ?? Date.now(),
  };
  if (!save(sending)) {
    return {
      kind: "refused",
      code: "storage",
      message:
        "Not sent: this browser would not save the message first. Free some storage and try again.",
      final: false,
    };
  }
  let reply: { status: number; body: Record<string, unknown> };
  try {
    reply = await post(url(sending), {
      code_sha256: sending.codeSha256,
      occurrence: sending.occurrence,
      text: sending.text,
      message_sha256: sending.textSha256,
      ...(sending.lease ? { lease: sending.lease } : {}),
    });
  } catch {
    // Uncertain: keep the outbox entry so a retry is the same prompt.
    return {
      kind: "refused",
      code: "offline",
      message: "Not confirmed: the connection failed. Try again.",
      final: false,
    };
  }
  const { status, body } = reply;
  if (status === 200 && body["status"] === "sent") {
    forget(sending);
    return { kind: "sent" };
  }
  const code =
    typeof body["code"] === "string" ? body["code"] : status >= 500 ? "unavailable" : "refused";
  const final = status < 500 && !TRANSIENT_STATUS.has(status) && !TRANSIENT_CODES.has(code);
  if (final) forget(sending);
  const detail = typeof body["message"] === "string" ? body["message"] : "Not sent. Try again.";
  return { kind: "refused", code, message: REFUSALS[code] ?? detail, final };
}

const GIVE_UP_MS = 7 * 24 * 60 * 60 * 1000;
const RETRY_GAP_MS = 30_000;
let retrying = false;
let lastRetry = 0;
let retryTimer: ReturnType<typeof setTimeout> | null = null;

/** Retries every uncertain send; final answers and old entries leave the
 *  outbox. A request that comes too soon after the last attempt, or entries
 *  still left afterwards, schedule the next attempt instead of being lost. */
async function retryAppMessages(): Promise<void> {
  if (retrying) return;
  const wait = lastRetry + RETRY_GAP_MS - Date.now();
  if (wait > 0) return scheduleRetry(wait);
  retrying = true;
  lastRetry = Date.now();
  try {
    for (const pending of pendingAppMessages()) {
      if (pending.savedAtMs === undefined) {
        // Saved before entries carried a time: start its clock now.
        save({ ...pending, savedAtMs: Date.now() });
        await sendAppMessage(pending);
      } else if (Date.now() - pending.savedAtMs > GIVE_UP_MS) forget(pending);
      else await sendAppMessage(pending);
    }
  } finally {
    retrying = false;
  }
  if (pendingAppMessages().length > 0) scheduleRetry(RETRY_GAP_MS);
}

function scheduleRetry(ms: number): void {
  if (retryTimer !== null) return;
  retryTimer = setTimeout(() => {
    retryTimer = null;
    if (document.visibilityState === "visible") void retryAppMessages();
  }, ms);
}

/** Retries uncertain sends after load, on reconnect and when the page shows. */
export function installAppMessageRecovery(): void {
  if (typeof window === "undefined") return;
  const retry = (): void => {
    if (document.visibilityState === "visible") void retryAppMessages();
  };
  setTimeout(retry, 3000);
  window.addEventListener("online", retry);
  document.addEventListener("visibilitychange", retry);
}
