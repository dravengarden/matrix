// Backend refusal evidence for one Antigravity turn.
// `agy` may surface explicit Google backend refusals (account verification,
// location, quota) as ordinary agent text with `stopReason: end_turn`, so
// Cowboy scans the turn's `agy` log window strictly for structured backend
// status fields (HTTP code, `google.rpc` status and `ErrorInfo.reason`), never
// model or message text.
//
// Missing logs, truncated windows, crashes, and unrecognized errors never
// synthesize an account-parking `unknown_refusal`: only explicit proven Google
// refusals transition account state.
import { AsyncLocalStorage } from "node:async_hooks";
import { open, readdir, stat } from "node:fs/promises";
import { join } from "node:path";

const READ_META_STORAGE = new AsyncLocalStorage();

export const CLASSES = Object.freeze([
  "ok",
  "verification_required",
  "location_unsupported",
  "rate_limited",
  "suspended",
  "unknown_refusal",
]);
// Highest first: the class a turn settles to when several explicit refusals appear.
export const PRECEDENCE = [
  "suspended",
  "verification_required",
  "location_unsupported",
  "unknown_refusal",
  "rate_limited",
];
const MAX_WINDOW = 4 * 1024 * 1024;
const MAX_JSON_BLOCK = 64 * 1024;

const PREFIX = String.raw`^[IWEF]\d{4} \d{2}:\d{2}:\d{2}\.\d+\s+\d+ `;
const GOROUTINE = /^[IWEF]\d{4} \d{2}:\d{2}:\d{2}\.\d+\s+(\d+) /;
const GLOG_TIME = /^[IWEF](\d{2})(\d{2}) (\d{2}):(\d{2}):(\d{2})\.(\d{1,6})\s+\d+ /;

function parseGlogDayMs(line) {
  const match = GLOG_TIME.exec(line);
  if (!match) return undefined;
  const hours = Number(match[3]);
  const minutes = Number(match[4]);
  const seconds = Number(match[5]);
  const micros = Number(match[6].padEnd(6, "0").slice(0, 6));
  if (hours > 23 || minutes > 59 || seconds > 59) return undefined;
  return ((hours * 60 + minutes) * 60 + seconds) * 1000 + Math.floor(micros / 1000);
}

function monotonicDeltaMs(fromDayMs, toDayMs) {
  if (fromDayMs === undefined || toDayMs === undefined) return undefined;
  const DAY_MS = 86_400_000;
  let delta = toDayMs - fromDayMs;
  if (delta < -DAY_MS / 2) delta += DAY_MS;
  return delta >= 0 && delta <= DAY_MS ? delta : undefined;
}

// Canonical Google RPC status names as `agy` 1.5.20's `ccpahttp` transport
// formats them (PascalCase from Go gRPC codes) mapped to wire SCREAMING_SNAKE.
const RPC_STATUS = Object.freeze({
  Canceled: "CANCELLED",
  Cancelled: "CANCELLED",
  Unknown: "UNKNOWN",
  InvalidArgument: "INVALID_ARGUMENT",
  DeadlineExceeded: "DEADLINE_EXCEEDED",
  NotFound: "NOT_FOUND",
  AlreadyExists: "ALREADY_EXISTS",
  PermissionDenied: "PERMISSION_DENIED",
  ResourceExhausted: "RESOURCE_EXHAUSTED",
  FailedPrecondition: "FAILED_PRECONDITION",
  Aborted: "ABORTED",
  OutOfRange: "OUT_OF_RANGE",
  Unimplemented: "UNIMPLEMENTED",
  Internal: "INTERNAL",
  Unavailable: "UNAVAILABLE",
  DataLoss: "DATA_LOSS",
  Unauthenticated: "UNAUTHENTICATED",
});

function normalizeRpcStatus(token) {
  if (typeof token !== "string") return undefined;
  if (Object.hasOwn(RPC_STATUS, token)) return RPC_STATUS[token];
  return /^[A-Z][A-Z_]{1,63}$/.test(token) ? token : undefined;
}

/**
 * Parse the structured status/code header immediately following an `agy`
 * executor or retry log prefix. Anchored strictly at position 0 of the error
 * tail so arbitrary message text later on the line is never inspected.
 *
 * Matches both legacy `agy` 1.5.9/1.5.14 lines (`RESOURCE_EXHAUSTED (code 429)`)
 * and `agy` 1.5.20 `ccpahttp` transport lines (`transport error (NotFound, HTTP 404)`,
 * `transport error (HTTP 502)`, `transport error (Unavailable)`).
 */
function parseBackendErrorHead(tail) {
  const direct = /^([A-Z][A-Z_]{1,63}) \(code (\d{3})\)/.exec(tail);
  if (direct) {
    return { status: direct[1], code: Number(direct[2]) };
  }
  const typedTransport = /^transport error \(([A-Za-z][A-Za-z_]{1,63}), HTTP (\d{3})\)/.exec(tail);
  if (typedTransport) {
    const status = normalizeRpcStatus(typedTransport[1]);
    return status !== undefined
      ? { status, code: Number(typedTransport[2]) }
      : { status: undefined, code: Number(typedTransport[2]), unrecognizedStatus: true };
  }
  const httpTransport = /^transport error \(HTTP (\d{3})\)/.exec(tail);
  if (httpTransport) {
    return { status: undefined, code: Number(httpTransport[1]) };
  }
  const statusTransport = /^transport error \(([A-Za-z][A-Za-z_]{1,63})\)/.exec(tail);
  if (statusTransport) {
    const status = normalizeRpcStatus(statusTransport[1]);
    return status !== undefined
      ? { status, code: undefined }
      : { status: undefined, code: undefined, unrecognizedStatus: true };
  }
  return undefined;
}

// One successful model request (a backend step) of the turn.
const SUCCESS = new RegExp(
  `${PREFIX}http_helpers\\.go:\\d+\\] URL: https://[a-z0-9.-]+\\.googleapis\\.com/v1internal:streamGenerateContent\\?alt=sse Trace: 0x[0-9a-f]+ ResponseID: \\S+$`,
);
// The agent loop's terminal failure of a backend step: status and code.
const STEP_FAILURE = new RegExp(
  `${PREFIX}errorreport\\.go:\\d+\\] (agent executor error: )?generating and executing: (.+)$`,
);
const STREAM_REQUEST = new RegExp(
  `${PREFIX}http_helpers\\.go:\\d+\\] URL: https://[a-z0-9.-]+\\.googleapis\\.com/v1internal:streamGenerateContent(?:[?\\s]|$)`,
);
const TOOL_CONFIRMATION = new RegExp(`${PREFIX}server\\.go:\\d+\\] Tool confirmation\\b`);
// A failed attempt the agent loop retries: status and code.
const RETRY = new RegExp(`${PREFIX}run\\.go:\\d+\\] Run: attempt \\d+ failed \\((.+)$`);
const TRANSIENT_CODES = new Set([500, 502, 503, 504]);
const transient = (record) => record.kind === "retry" && TRANSIENT_CODES.has(record.code);

// Transport-level network failures reaching the Google backend, after `agy`'s
// own in-step retries gave up (observed 2026-12-18 when Hawk's egress proxy
// briefly answered non-TLS bytes). Anchored to the request-failure shape `agy`
// formats for a Go `net/http` error on a `*.googleapis.com` URL, or its bare
// SSE stream-read error; the trailing Go error must be in this closed list.
// gRPC classifies these as `UNAVAILABLE`, so the failure keeps that status for
// the Controller's closed step-failure contract and records the network kind.
const NETWORK_REQUEST_FAILURE =
  /^request failed: (?:POST|GET|Post|Get) "https:\/\/[a-z0-9.-]+\.googleapis\.com\/[^"\s]*": (.{1,300})$/;
const NETWORK_STREAM_FAILURE = /^stream reading error: (unexpected EOF|EOF)$/;
const NETWORK_ERRORS = Object.freeze([
  ["tls_handshake", /^tls: first record does not look like a TLS handshake$/],
  ["tls_handshake", /^net\/http: TLS handshake timeout$/],
  ["eof", /^(?:unexpected )?EOF$/],
  ["connection_reset", /: (?:read|write): connection reset by peer$/],
  ["connection_refused", /^dial tcp [^\s]+: connect: connection refused$/],
  ["timeout", /^dial tcp [^\s]+: i\/o timeout$/],
  ["timeout", /: read: i\/o timeout$/],
  ["timeout", /^context deadline exceeded \(Client\.Timeout exceeded while awaiting headers\)$/],
  ["dns", /^dial tcp: lookup [a-z0-9.-]+(?: on [^\s]+)?: (?:no such host|server misbehaving)$/],
]);
/** Human labels for each closed network failure kind. */
export const NETWORK_FAILURE_LABELS = Object.freeze({
  tls_handshake: "TLS handshake failed",
  eof: "connection closed",
  connection_reset: "connection reset",
  connection_refused: "connection refused",
  timeout: "connection timed out",
  dns: "DNS lookup failed",
});

function parseNetworkFailure(tail) {
  if (NETWORK_STREAM_FAILURE.test(tail)) return "eof";
  const request = NETWORK_REQUEST_FAILURE.exec(tail);
  if (!request) return undefined;
  return NETWORK_ERRORS.find(([, pattern]) => pattern.test(request[1]))?.[0];
}

// Local `agy` model-catalog miss: either a transient `fetchAvailableModels`
// snapshot dropped the active model key from `agy`'s in-process cache
// (~5-6 min TTL), or startup `fetchAvailableModels` failed so `agy` booted
// with an empty model catalog and no plan model (`MODEL_UNSPECIFIED`).
// Strictly anchored to `errorreport.go`'s lines so free-form model prose can
// never match.
const UNKNOWN_MODEL_KEY_STEP = /^unknown model key ([A-Za-z0-9_.-]{1,128}): model not found$/;
const MISSING_PLAN_MODEL_BODY =
  /^(?:agent executor error:\s*)?(?:failed to construct executor:\s*)?plan model not specified; you must specify a valid model$/;
const MISSING_PLAN_MODEL_STEP = new RegExp(
  `${PREFIX}errorreport\\.go:\\d+\\] ((?:agent executor error: )?(?:failed to construct executor: )?)plan model not specified; you must specify a valid model$`,
);

function catalogMissKey(failure) {
  if (failure?.missingPlanModel === true) return "\0missing-plan-model";
  return typeof failure?.modelKey === "string" && failure.modelKey.length > 0
    ? `key:${failure.modelKey}`
    : "\0unknown-catalog-miss";
}

function parseStepFailureLine(line) {
  const missingPlanModel = MISSING_PLAN_MODEL_STEP.exec(line);
  if (missingPlanModel) {
    return {
      status: "MODEL_NOT_FOUND",
      code: undefined,
      localCatalogMiss: true,
      missingPlanModel: true,
      executor: Boolean(missingPlanModel[1]),
    };
  }
  const match = STEP_FAILURE.exec(line);
  if (!match) return undefined;
  const backend = parseBackendErrorHead(match[2]);
  if (backend) return { ...backend, executor: Boolean(match[1]) };
  const network = parseNetworkFailure(match[2]);
  if (network) {
    return { status: "UNAVAILABLE", code: undefined, network, executor: Boolean(match[1]) };
  }
  const catalogMiss = UNKNOWN_MODEL_KEY_STEP.exec(match[2]);
  if (catalogMiss) {
    return {
      status: "MODEL_NOT_FOUND",
      code: undefined,
      localCatalogMiss: true,
      modelKey: catalogMiss[1],
    };
  }
  // Every anchored `errorreport.go` executor failure supersedes earlier
  // failures in the window and vetoes retry, even when its suffix is opaque
  // (e.g. `transport error (Code(17))`), without fabricating an account class.
  return {
    status: undefined,
    code: undefined,
    opaqueExecutorError: true,
  };
}

/**
 * Parse `agy`'s own terminal warning notice title (e.g.
 * `Antigravity: NOT_FOUND (code 404): …`,
 * `Antigravity: agent executor error: generating and executing: unknown model key …: model not found`,
 * or `Antigravity: failed to construct executor: plan model not specified; you must specify a valid model`)
 * into a structured failure signature for session-scoped ownership checks.
 */
export function parseNoticeStepFailure(title) {
  if (typeof title !== "string") return undefined;
  const body = title.replace(/^Antigravity:\s*/, "");
  if (MISSING_PLAN_MODEL_BODY.test(body)) {
    return {
      status: "MODEL_NOT_FOUND",
      code: null,
      localCatalogMiss: true,
      missingPlanModel: true,
    };
  }
  const unwrapped = body.replace(
    /^(?:agent executor error:\s*)?(?:generating and executing:\s*)?/,
    "",
  );
  const backend = parseBackendErrorHead(unwrapped);
  if (backend) {
    return {
      status: backend.status ?? null,
      code: backend.code ?? null,
      ...(backend.unrecognizedStatus ? { unrecognizedStatus: true } : {}),
    };
  }
  const network = parseNetworkFailure(unwrapped);
  if (network) return { status: "UNAVAILABLE", code: null, network };
  const catalogMiss = UNKNOWN_MODEL_KEY_STEP.exec(unwrapped);
  if (catalogMiss) {
    return {
      status: "MODEL_NOT_FOUND",
      code: null,
      localCatalogMiss: true,
      modelKey: catalogMiss[1],
    };
  }
  return undefined;
}

/**
 * Verify that a session's own terminal warning notice matches the process-log
 * terminal step failure, preventing a sibling session's 404/5xx log line from
 * authorizing recovery on a session that actually hit a different failure
 * (such as a local model-catalog miss).
 */
export function noticeMatchesStepFailure(title, failure) {
  if (!failure || typeof failure !== "object" || typeof title !== "string") return false;
  const parsed = parseNoticeStepFailure(title);
  if (!parsed) return false;
  if (Boolean(parsed.localCatalogMiss) !== Boolean(failure.localCatalogMiss)) return false;
  if (parsed.localCatalogMiss && failure.localCatalogMiss) {
    if (Boolean(parsed.missingPlanModel) !== Boolean(failure.missingPlanModel)) return false;
    if (parsed.missingPlanModel && failure.missingPlanModel) return true;
    return (
      typeof parsed.modelKey === "string" &&
      parsed.modelKey.length > 0 &&
      parsed.modelKey === failure.modelKey
    );
  }
  if (parsed.unrecognizedStatus === true || failure.unrecognizedStatus === true) return false;
  // A network failure only matches the same network failure kind, never an
  // HTTP-level `UNAVAILABLE` from the backend (and vice versa).
  if ((parsed.network ?? null) !== (failure.network ?? null)) return false;
  const nStatus = typeof parsed.status === "string" ? parsed.status : null;
  const nCode = Number.isInteger(parsed.code) ? parsed.code : null;
  const fStatus = typeof failure.status === "string" ? failure.status : null;
  const fCode = Number.isInteger(failure.code) ? failure.code : null;
  if (nStatus === null && nCode === null) return false;
  if (nStatus !== null && fStatus !== null && nStatus !== fStatus) return false;
  if (nCode !== null && fCode !== null && nCode !== fCode) return false;
  const statusMatched = nStatus !== null && fStatus !== null && nStatus === fStatus;
  const codeMatched = nCode !== null && fCode !== null && nCode === fCode;
  return statusMatched || codeMatched;
}

function parseRetryLine(line) {
  const match = RETRY.exec(line);
  return match ? parseBackendErrorHead(match[1]) : undefined;
}
const DISPATCH = new RegExp(
  `${PREFIX}(?:server\\.go:\\d+\\] Sending user message to conversation \\S+ \\(items=\\d+, media=\\d+\\)$|prompt\\.go:\\d+\\] Responding to pending ask_question for session )`,
);
const PROMPT_RECEIPT = new RegExp(
  `${PREFIX}server\\.go:\\d+\\] ACP Request received: session/prompt$`,
);
const REQUEST_FAILURE = new RegExp(
  `${PREFIX}http_helpers\\.go:\\d+\\] Failed to make code assist backend request \\((https://[^)\\s]+)\\): \\{$`,
);

/** Legacy 1.5.9 stream barrier pattern (retained for parsing older logs). */
export function barrierPattern(sessionId) {
  return new RegExp(
    `${PREFIX}server\\.go:\\d+\\] Stream goroutine exited for ${escape(sessionId)}, sending completion signal$`,
  );
}

/** Legacy barrier method name (no longer sent as a synthetic RPC). */
export const BARRIER_METHOD = "_cowboy/evidence_barrier";

/** Legacy request barrier line pattern. */
export function requestBarrierPattern(nonce) {
  return new RegExp(
    `${PREFIX}server\\.go:\\d+\\] ACP Request received: ${escape(`${BARRIER_METHOD}/${nonce}`)}$`,
  );
}

function escape(value) {
  return String(value).replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/**
 * Extract strictly numeric, content-free backend step timing diagnostics from
 * one turn's log window. Never reads URLs, Trace IDs, Response IDs, or text
 * content. When neither `sessionId` nor `nonce` is given, scans the entire
 * non-truncated turn window cleanly without requiring a synthetic barrier RPC.
 */
export function parseStepTimings(text, sessionId, nonce) {
  const lines = text.split("\n");
  const barrier =
    nonce !== undefined
      ? requestBarrierPattern(nonce)
      : sessionId === undefined
        ? undefined
        : barrierPattern(sessionId);
  let anchorMs;
  let sawBarrier = false;
  const stepTimes = [];
  let transientRetries = 0;
  for (const line of lines) {
    if (barrier?.test(line)) {
      sawBarrier = true;
      break;
    }
    if (SUCCESS.test(line)) {
      const ts = parseGlogDayMs(line);
      if (ts !== undefined) stepTimes.push(ts);
      continue;
    }
    if (anchorMs === undefined && (PROMPT_RECEIPT.test(line) || DISPATCH.test(line))) {
      anchorMs = parseGlogDayMs(line);
      continue;
    }
    const retry = parseRetryLine(line);
    if (retry && TRANSIENT_CODES.has(retry.code)) {
      transientRetries += 1;
    }
  }
  const matched = barrier
    ? sawBarrier
    : stepTimes.length > 0 || transientRetries > 0 || anchorMs !== undefined;
  if (!matched && stepTimes.length === 0 && transientRetries === 0) {
    return undefined;
  }
  let firstStepOffsetMs = null;
  let stepSpanMs = null;
  let maxInterStepMs = null;
  if (stepTimes.length > 0) {
    const offset = monotonicDeltaMs(anchorMs, stepTimes[0]);
    if (offset !== undefined) firstStepOffsetMs = offset;
    const span = monotonicDeltaMs(stepTimes[0], stepTimes[stepTimes.length - 1]);
    if (span !== undefined) stepSpanMs = span;
    if (stepTimes.length > 1) {
      let maxGap = 0;
      for (let i = 1; i < stepTimes.length; i++) {
        const gap = monotonicDeltaMs(stepTimes[i - 1], stepTimes[i]);
        if (gap !== undefined && gap > maxGap) maxGap = gap;
      }
      maxInterStepMs = maxGap;
    }
  }
  return {
    schema: 1,
    barrier_matched: matched,
    backend_steps: matched ? stepTimes.length : null,
    transient_retries: matched ? transientRetries : null,
    first_step_offset_ms: matched ? firstStepOffsetMs : null,
    step_span_ms: matched ? stepSpanMs : null,
    max_inter_step_ms: matched ? maxInterStepMs : null,
  };
}

/**
 * Parse backend records and step boundaries without retaining request content.
 */
export function parseRecords(text, sessionId, nonce) {
  const lines = text.split("\n");
  const barrier =
    nonce !== undefined
      ? requestBarrierPattern(nonce)
      : sessionId === undefined
        ? undefined
        : barrierPattern(sessionId);
  const records = [];
  for (let index = 0; index < lines.length; index++) {
    const line = lines[index];
    const prefix = GOROUTINE.exec(line);
    if (!prefix) continue;
    const goroutine = Number(prefix[1]);
    if (SUCCESS.test(line)) {
      records.push({ kind: "success", goroutine });
      continue;
    }
    if (STREAM_REQUEST.test(line)) {
      records.push({ kind: "stream_request", goroutine });
      continue;
    }
    if (TOOL_CONFIRMATION.test(line)) {
      records.push({ kind: "tool_confirmation", goroutine });
      continue;
    }
    if (barrier?.test(line)) {
      records.push({ kind: "barrier" });
      continue;
    }
    if (DISPATCH.test(line)) {
      records.push({ kind: "dispatch" });
      continue;
    }
    if (PROMPT_RECEIPT.test(line)) {
      records.push({ kind: "prompt" });
      continue;
    }
    const retry = parseRetryLine(line);
    if (retry) {
      records.push({ kind: "retry", goroutine, status: retry.status, code: retry.code });
      continue;
    }
    const step = parseStepFailureLine(line);
    if (step) {
      records.push({
        kind: "step_failure",
        goroutine,
        dayMs: parseGlogDayMs(line),
        executor: step.executor === true,
        status: step.status,
        code: step.code,
        ...(step.localCatalogMiss
          ? {
              localCatalogMiss: true,
              ...(step.modelKey !== undefined ? { modelKey: step.modelKey } : {}),
              ...(step.missingPlanModel ? { missingPlanModel: true } : {}),
            }
          : {}),
        ...(step.unrecognizedStatus ? { unrecognizedStatus: true } : {}),
        ...(step.opaqueExecutorError ? { opaqueExecutorError: true } : {}),
        ...(step.network ? { network: step.network } : {}),
      });
      continue;
    }
    if (REQUEST_FAILURE.test(line)) {
      let block = "{";
      let closed = false;
      let oversized = false;
      let end = index + 1;
      for (; end < lines.length; end++) {
        const nextLine = lines[end];
        if (GLOG_TIME.test(nextLine)) {
          end -= 1;
          break;
        }
        if (!oversized) {
          if (block.length + 1 + nextLine.length <= MAX_JSON_BLOCK) {
            block += `\n${nextLine}`;
          } else {
            oversized = true;
          }
        }
        if (nextLine === "}") {
          closed = true;
          break;
        }
      }
      index = closed ? end : Math.min(end, lines.length - 1);
      const parsed =
        oversized || !closed
          ? { status: undefined, code: undefined, reasons: [], unreadable: true }
          : structuredError(block);
      records.push({
        kind: "request_failure",
        goroutine,
        ...parsed,
        ...(oversized || !closed || parsed.unreadable === true ? { unreadable: true } : {}),
      });
    }
  }
  return records;
}

// Structured Google ErrorInfo.reason codes that explicitly signal account suspension.
const SUSPENSION_REASONS = new Set([
  "ACCOUNT_SUSPENDED",
  "USER_SUSPENDED",
  "TOS_VIOLATION",
  "TERMS_OF_SERVICE_VIOLATION",
  "ACCOUNT_DISABLED",
]);
// Affirmative account-scoped ToS suspension sentences ONLY evaluated inside
// structured `http_helpers.go` JSON `error.message` payloads on a consistent
// HTTP 403 / PERMISSION_DENIED refusal when no competing ErrorInfo reason is present
// (see docs/requirements.md: "disabled in this account for violation of Terms of Service").
// Match ONLY whole, current-suspension allowlisted messages (present / present
// perfect, never past tense and never sentence-split) so surrounding context
// ("Your account is now active.", conditions, questions, or historical notes)
// can never reverse meaning and falsely stop an active account.
const ALLOWLISTED_SUSPENSION_MESSAGES = [
  /^(?:(?:this\s+service|gemini\s+code\s+assist|antigravity|your\s+access)\s+has\s+been\s+)?disabled\s+in\s+this\s+account\s+for\s+(?:a\s+)?violation\s+of\s+(?:our\s+|the\s+)?terms\s+of\s+service\.?$/i,
  /^(?:your|this)\s+account\s+has\s+been\s+(?:suspended|disabled)(?:\s+for\s+(?:a\s+)?violation\s+of\s+(?:our\s+|the\s+)?terms\s+of\s+service)?\.?$/i,
  /^(?:your|this)\s+(?:account|access)\s+is\s+suspended\s+for\s+(?:a\s+)?violation\s+of\s+(?:our\s+|the\s+)?terms\s+of\s+service\.?$/i,
];

function isSuspensionConsistentStatus(status, code) {
  if (code === 403) return status === undefined || status === "PERMISSION_DENIED";
  if (status === "PERMISSION_DENIED") return code === undefined || code === 403;
  return false;
}

function isAffirmativeSuspensionMessage(message) {
  if (typeof message !== "string") return false;
  const normalized = message.trim().replace(/\s+/g, " ");
  if (!normalized) return false;
  return ALLOWLISTED_SUSPENSION_MESSAGES.some((pattern) => pattern.test(normalized));
}

function structuredError(block) {
  try {
    const parsed = JSON.parse(block);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return { status: undefined, code: undefined, reasons: [], unreadable: true };
    }
    if (
      parsed.error !== undefined &&
      (typeof parsed.error !== "object" || parsed.error === null || Array.isArray(parsed.error))
    ) {
      return { status: undefined, code: undefined, reasons: [], unreadable: true };
    }
    const error = parsed.error;
    const reasons = [];
    for (const detail of Array.isArray(error?.details) ? error.details : []) {
      if (
        detail?.["@type"] === "type.googleapis.com/google.rpc.ErrorInfo" &&
        typeof detail.reason === "string" &&
        /^[A-Z_]{1,64}$/.test(detail.reason)
      ) {
        reasons.push(detail.reason);
      }
    }
    const status = typeof error?.status === "string" ? error.status : undefined;
    const code = Number.isInteger(error?.code) ? error.code : undefined;
    const suspendedMessage =
      isSuspensionConsistentStatus(status, code) &&
      reasons.length === 0 &&
      isAffirmativeSuspensionMessage(error?.message);
    return suspendedMessage
      ? { status, code, reasons, suspendedMessage: true }
      : { status, code, reasons };
  } catch {
    return { status: undefined, code: undefined, reasons: [], unreadable: true };
  }
}

/**
 * The explicit Google refusal class a backend failure record proves, or `null`
 * when the failure is not a known account-level Google refusal.
 */
export function refusalClass({ status, code, reasons = [], suspendedMessage = false }) {
  // Explicit structured non-suspension refusals and rate limits take strict
  // precedence over incidental message text or conflicting status codes.
  if (reasons.includes("VALIDATION_REQUIRED")) return "verification_required";
  if (reasons.includes("UNSUPPORTED_LOCATION")) return "location_unsupported";
  if (status === "RESOURCE_EXHAUSTED" || code === 429) return "rate_limited";
  if (isSuspensionConsistentStatus(status, code)) {
    if (reasons.some((reason) => SUSPENSION_REASONS.has(reason))) {
      return "suspended";
    }
    if (suspendedMessage && reasons.length === 0) {
      return "suspended";
    }
  }
  return null;
}

// Cancellations are not backend step failures. Account-level auth/permission
// failures (401/403 without proven refusal reasons) and stale local model
// catalog misses (`MODEL_NOT_FOUND`) are terminal step failures that must fail
// the turn, but they are NOT live-worker recoverable (never keep the worker
// alive, auto-continue in the same process, or offer one-tap Continue).
const CANCELLED_STEP_STATUSES = new Set(["CANCELLED"]);
const CANCELLED_STEP_CODES = new Set([499]);
const AUTH_STEP_STATUSES = new Set(["PERMISSION_DENIED", "UNAUTHENTICATED"]);
const AUTH_STEP_CODES = new Set([401, 403]);

/** Whether a classified terminal step failure is an explicit auth/permission error (401/403). */
export function isAuthStepFailure(failure) {
  if (!failure || typeof failure !== "object") return false;
  return (
    (typeof failure.status === "string" && AUTH_STEP_STATUSES.has(failure.status)) ||
    (Number.isInteger(failure.code) && AUTH_STEP_CODES.has(failure.code))
  );
}

function classifyTerminalStepFailure(record) {
  if (
    record.status === undefined &&
    record.code === undefined &&
    record.unrecognizedStatus !== true &&
    record.opaqueExecutorError !== true
  ) {
    return undefined;
  }
  if (
    (record.status !== undefined && CANCELLED_STEP_STATUSES.has(record.status)) ||
    (record.code !== undefined && CANCELLED_STEP_CODES.has(record.code))
  ) {
    return undefined;
  }
  const recoverable =
    record.localCatalogMiss !== true &&
    record.opaqueExecutorError !== true &&
    !(record.unrecognizedStatus === true && record.code === undefined) &&
    !(record.status !== undefined && AUTH_STEP_STATUSES.has(record.status)) &&
    !(record.code !== undefined && AUTH_STEP_CODES.has(record.code));
  return {
    status: record.status ?? null,
    code: record.code ?? null,
    recoverable,
    ...(record.localCatalogMiss
      ? {
          localCatalogMiss: true,
          ...(record.modelKey !== undefined ? { modelKey: record.modelKey } : {}),
          ...(record.missingPlanModel ? { missingPlanModel: true } : {}),
        }
      : {}),
    ...(record.unrecognizedStatus ? { unrecognizedStatus: true } : {}),
    ...(record.opaqueExecutorError ? { opaqueExecutorError: true } : {}),
    ...(record.network ? { network: record.network } : {}),
  };
}

function isInvalidArgument(failure) {
  return (
    failure?.recoverable === true &&
    failure.unrecognizedStatus !== true &&
    failure.localCatalogMiss !== true &&
    ((failure.status === "INVALID_ARGUMENT" && (failure.code === null || failure.code === 400)) ||
      (failure.code === 400 && failure.status === null))
  );
}

// A ResponseID proves admission only until the next request or step boundary.
// agy reports one interruption twice, first with the executor prefix and then
// without it. Consume that proof once, allowing only the immediate paired line.
function streamTracker() {
  const open = new Set();
  let pending;
  return (record, failure) => {
    const { goroutine, kind } = record;
    const previous = pending;
    pending = undefined;
    if (kind === "prompt" || kind === "dispatch" || kind === "tool_confirmation") {
      open.clear();
    } else if (Number.isSafeInteger(goroutine)) {
      if (kind === "success") {
        open.add(goroutine);
        return;
      }
      const admitted = open.delete(goroutine);
      if (kind !== "step_failure" || !isInvalidArgument(failure)) return;
      if (admitted) {
        failure.midStream = true;
        if (record.executor) pending = record;
      } else if (
        previous?.goroutine === goroutine &&
        !record.executor &&
        previous.status === record.status &&
        previous.code === record.code &&
        monotonicDeltaMs(previous.dayMs, record.dayMs) <= 10
      ) {
        failure.midStream = true;
      }
    }
  };
}

/**
 * Classify a turn from the records of its window. Only explicit proven Google
 * backend refusals (`verification_required`, `location_unsupported`,
 * `rate_limited`, `suspended`) produce a non-`ok` class; missing barriers,
 * zero backend steps, or unrecognized errors never park the account.
 */
export function classify(records, { prior = [] } = {}) {
  const barrier = records.some((record) => record.kind === "barrier");
  const successes = records.filter((record) => record.kind === "success").length;
  const priorFailures = prior
    .filter((record) => record.kind === "request_failure")
    .map((failure) => ({ failure, fromPrior: true }));
  const seenFailures = [...priorFailures];
  const refusals = [];
  const classes = new Set();
  for (const record of records) {
    if (record.kind === "request_failure") {
      seenFailures.push({ failure: record, fromPrior: false });
      const klass = refusalClass(record);
      if (klass) {
        refusals.push(record);
        classes.add(klass);
      }
      continue;
    }
    if (transient(record)) continue;
    if (record.kind === "step_failure" || record.kind === "retry") {
      if (
        record.localCatalogMiss === true ||
        record.opaqueExecutorError === true ||
        record.network !== undefined
      ) {
        continue;
      }
      // Match strictly against the MOST RECENT preceding request_failure on
      // whichever status/code fields the step line provides (requiring at least
      // one field present so `undefined === undefined` never matches) — never
      // skipping a newer generic failure and never inheriting suspension from
      // an earlier log window (`prior`).
      const matched =
        record.status !== undefined || record.code !== undefined
          ? seenFailures.findLast(
              ({ failure }) =>
                (record.status === undefined || failure.status === record.status) &&
                (record.code === undefined || failure.code === record.code),
            )
          : undefined;
      const source = matched?.failure;
      const inheritedReasons = source
        ? matched.fromPrior
          ? source.reasons.filter((reason) => !SUSPENSION_REASONS.has(reason))
          : source.reasons
        : [];
      const inheritedSuspendedMessage = Boolean(
        source && !matched.fromPrior && source.suspendedMessage,
      );
      const enriched = {
        ...record,
        reasons: inheritedReasons,
        ...(inheritedSuspendedMessage ? { suspendedMessage: true } : {}),
      };
      const klass = refusalClass(enriched);
      if (klass) {
        refusals.push(enriched);
        classes.add(klass);
      }
    }
  }
  const end = records.findIndex((record) => record.kind === "barrier");
  const turn = end < 0 ? records : records.slice(0, end);
  // A terminal step failure is a non-cancelled `step_failure` in this turn with
  // no later successful backend step (a later `success` means the loop or
  // parent recovered; a later `CANCELLED` clears any earlier step failure).
  let terminalStepFailure;
  let sawCancellation = false;
  const observedCatalogMisses = new Map();
  const observedStepFailures = [];
  const trackStream = streamTracker();
  for (const record of turn) {
    const classifiedFailure =
      record.kind === "step_failure" ? classifyTerminalStepFailure(record) : undefined;
    if (classes.size === 0) trackStream(record, classifiedFailure);
    if (record.kind === "step_failure") {
      if (
        (record.status !== undefined && CANCELLED_STEP_STATUSES.has(record.status)) ||
        (record.code !== undefined && CANCELLED_STEP_CODES.has(record.code))
      ) {
        sawCancellation = true;
      }
      terminalStepFailure = classifiedFailure;
      if (classifiedFailure !== undefined) {
        observedStepFailures.push(classifiedFailure);
        if (classifiedFailure.localCatalogMiss === true) {
          observedCatalogMisses.set(catalogMissKey(classifiedFailure), classifiedFailure);
        }
      }
    } else if (record.kind === "success") {
      terminalStepFailure = undefined;
    }
  }
  const hadUnreadableRecord = records.some((record) => record.unreadable === true);
  const hadExtraBackendActivity =
    sawCancellation ||
    records.some(
      (record) =>
        record.kind === "request_failure" ||
        record.kind === "retry" ||
        record.kind === "step_failure",
    );
  const evidence = {
    successes,
    barrier,
    prompts: turn.filter((record) => record.kind === "prompt").length,
    dispatches: turn.filter((record) => record.kind === "dispatch").length,
    transient: records.filter(transient).length,
    refusals: refusals.map(({ status, code, reasons }) => ({
      status: status ?? null,
      code: code ?? null,
      reasons: reasons ?? [],
    })),
  };
  if (classes.size > 0) {
    const refused = { class: PRECEDENCE.find((name) => classes.has(name)), ...evidence };
    if (sawCancellation) SAW_CANCELLATIONS.add(refused);
    if (hadExtraBackendActivity) EXTRA_BACKEND_ACTIVITY.add(refused);
    if (hadUnreadableRecord) INCOMPLETE_OBSERVATIONS.add(refused);
    if (observedCatalogMisses.size > 0) {
      OBSERVED_CATALOG_MISSES.set(refused, [...observedCatalogMisses.values()]);
    }
    if (observedStepFailures.length > 0) {
      OBSERVED_STEP_FAILURES.set(refused, observedStepFailures);
    }
    return refused;
  }
  const result = { class: "ok", ...evidence };
  if (sawCancellation) SAW_CANCELLATIONS.add(result);
  if (hadExtraBackendActivity) EXTRA_BACKEND_ACTIVITY.add(result);
  if (hadUnreadableRecord) INCOMPLETE_OBSERVATIONS.add(result);
  if (terminalStepFailure !== undefined) {
    TERMINAL_STEP_FAILURES.set(result, terminalStepFailure);
  }
  if (observedCatalogMisses.size > 0) {
    OBSERVED_CATALOG_MISSES.set(result, [...observedCatalogMisses.values()]);
  }
  if (observedStepFailures.length > 0) {
    OBSERVED_STEP_FAILURES.set(result, observedStepFailures);
  }
  return result;
}

const STEP_TIMINGS = new WeakMap();
const TERMINAL_STEP_FAILURES = new WeakMap();
const OBSERVED_CATALOG_MISSES = new WeakMap();
const OBSERVED_STEP_FAILURES = new WeakMap();
const SAW_CANCELLATIONS = new WeakSet();
const EXTRA_BACKEND_ACTIVITY = new WeakSet();
const INCOMPLETE_OBSERVATIONS = new WeakSet();
const SETTLED_END_OFFSETS = new WeakMap();

/** Mark a classified backend observation as having observed non-zero backend activity. */
export function markBackendActivity(classified) {
  if (classified && typeof classified === "object") EXTRA_BACKEND_ACTIVITY.add(classified);
  return classified;
}

/** Whether a classified window observed any backend activity (dispatch, success, retry, failure, refusal, or cancellation). */
export function hasBackendActivity(classified) {
  if (!classified || typeof classified !== "object") return false;
  return (
    classified.dispatches > 0 ||
    classified.successes > 0 ||
    classified.transient > 0 ||
    (Array.isArray(classified.refusals) && classified.refusals.length > 0) ||
    observedStepFailuresFor(classified).length > 0 ||
    sawCancellationFor(classified) ||
    EXTRA_BACKEND_ACTIVITY.has(classified)
  );
}

/** Whether a classified window observed a native cancellation (`CANCELLED` / HTTP 499). */
export function sawCancellationFor(classified) {
  return Boolean(classified && typeof classified === "object" && SAW_CANCELLATIONS.has(classified));
}

/** Associate a native cancellation (`CANCELLED` / HTTP 499) with a classified backend observation. */
export function markSawCancellation(classified) {
  if (classified && typeof classified === "object") SAW_CANCELLATIONS.add(classified);
  return classified;
}

/** Retrieve all distinct anchored `errorreport.go` local model-catalog misses observed in the window. */
export function observedCatalogMissesFor(classified) {
  return classified && typeof classified === "object"
    ? (OBSERVED_CATALOG_MISSES.get(classified) ?? [])
    : [];
}

/** Retrieve one anchored `errorreport.go` local model-catalog miss observed in the window (optionally by key). */
export function observedCatalogMissFor(classified, modelKey = undefined) {
  const list = observedCatalogMissesFor(classified);
  if (list.length === 0) return undefined;
  if (modelKey !== undefined) return list.find((entry) => entry.modelKey === modelKey);
  return list[list.length - 1];
}

/** Associate an anchored local model-catalog miss with a classified backend observation. */
export function markObservedCatalogMiss(classified, failure) {
  if (classified && typeof classified === "object" && failure && typeof failure === "object") {
    const existing = OBSERVED_CATALOG_MISSES.get(classified) ?? [];
    const key = catalogMissKey(failure);
    const filtered = existing.filter((entry) => catalogMissKey(entry) !== key);
    OBSERVED_CATALOG_MISSES.set(classified, [...filtered, failure]);
  }
  return classified;
}

/** Retrieve all non-cancelled terminal `step_failure` records observed in the window. */
export function observedStepFailuresFor(classified) {
  return classified && typeof classified === "object"
    ? (OBSERVED_STEP_FAILURES.get(classified) ?? [])
    : [];
}

/** Associate one observed terminal step failure with a classified backend observation. */
export function markObservedStepFailure(classified, failure) {
  if (classified && typeof classified === "object" && failure && typeof failure === "object") {
    const existing = OBSERVED_STEP_FAILURES.get(classified) ?? [];
    OBSERVED_STEP_FAILURES.set(classified, [...existing, failure]);
  }
  return classified;
}

/** Retrieve the exact log byte offset reached by a complete `AgyLog.settle()` read. */
export function settledEndOffsetFor(classified) {
  return classified && typeof classified === "object"
    ? SETTLED_END_OFFSETS.get(classified)
    : undefined;
}

/** Associate the exact log byte offset reached by a complete `settle()` read. */
export function markSettledEndOffset(classified, offset) {
  if (classified && typeof classified === "object" && Number.isSafeInteger(offset) && offset >= 0) {
    SETTLED_END_OFFSETS.set(classified, offset);
  }
  return classified;
}

/** Retrieve content-free step timings associated with a `settle()` result. */
export function stepTimingsFor(classified) {
  return classified && typeof classified === "object" ? STEP_TIMINGS.get(classified) : undefined;
}

/**
 * Retrieve the terminal non-refusal backend step failure (`{ status, code }`)
 * associated with an `ok`-classified turn result, or `undefined`.
 */
export function terminalStepFailureFor(classified) {
  return classified && typeof classified === "object"
    ? TERMINAL_STEP_FAILURES.get(classified)
    : undefined;
}

/** Associate a terminal non-refusal step failure with a classified backend observation. */
export function markTerminalStepFailure(classified, failure) {
  if (classified && typeof classified === "object" && failure && typeof failure === "object") {
    TERMINAL_STEP_FAILURES.set(classified, failure);
  }
  return classified;
}

/** Closed slug for a terminal non-refusal step failure (`antigravity_step_failed:<slug>`). */
export function stepFailureCode(failure) {
  if (!failure || typeof failure !== "object") return "unknown";
  const status =
    typeof failure.status === "string" && /^[A-Z][A-Z_]{1,63}$/.test(failure.status)
      ? failure.status.toLowerCase()
      : undefined;
  const code =
    Number.isInteger(failure.code) && failure.code >= 100 && failure.code <= 599
      ? String(failure.code)
      : undefined;
  if (status && code) return `${status}_${code}`;
  if (status) return status;
  if (code) return `http_${code}`;
  return "unknown";
}

const AUTO_CONTINUE_5XX_CODES = new Set([500, 502, 503, 504]);
const AUTO_CONTINUE_5XX_STATUSES = new Set(["INTERNAL", "UNAVAILABLE", "DEADLINE_EXCEEDED"]);

/**
 * Whether a terminal non-refusal step failure is safe for bounded in-turn
 * automatic continuation: strictly proven transient upstream errors that `agy`
 * does not recover on its own (`NOT_FOUND` / HTTP 404 on `daily-cloudcode-pa`,
 * or terminal 5xx / `INTERNAL` / `UNAVAILABLE` / `DEADLINE_EXCEEDED`).
 *
 * Also allows proven in-stream interruptions while excluding upfront errors (`INVALID_ARGUMENT` / 400),
 * auth/permission failures (401 / 403), quota/refusal codes (429), and
 * cancellations (499 / `CANCELLED`), and rejects mismatched status/code pairs.
 */
export function isAutoContinuableStepFailure(failure) {
  if (
    !failure ||
    typeof failure !== "object" ||
    failure.recoverable !== true ||
    failure.unrecognizedStatus === true ||
    failure.localCatalogMiss === true
  ) {
    return false;
  }
  if (isInvalidArgument(failure)) return failure.midStream === true;
  if (failure.network !== undefined) {
    return (
      Object.hasOwn(NETWORK_FAILURE_LABELS, failure.network) &&
      failure.status === "UNAVAILABLE" &&
      (failure.code === null || failure.code === undefined)
    );
  }
  const status = typeof failure.status === "string" ? failure.status : null;
  const code = Number.isInteger(failure.code) ? failure.code : null;
  if (status === null && code === null) return false;
  if (status === "NOT_FOUND") {
    return code === null || code === 404;
  }
  if (code === 404) {
    return status === null || status === "NOT_FOUND" || status === "UNKNOWN";
  }
  if (code !== null && AUTO_CONTINUE_5XX_CODES.has(code)) {
    return status === null || AUTO_CONTINUE_5XX_STATUSES.has(status) || status === "UNKNOWN";
  }
  if (code === null && status !== null && AUTO_CONTINUE_5XX_STATUSES.has(status)) {
    return true;
  }
  return false;
}

/** Content-free label (`NOT_FOUND, HTTP 404`, `HTTP 502`, `UNAVAILABLE`) for a step failure. */
export function stepFailureLabel(failure) {
  const network = NETWORK_FAILURE_LABELS[failure?.network];
  if (typeof network === "string") return `a network error (${network})`;
  const status =
    typeof failure?.status === "string" && /^[A-Z][A-Z_]{1,63}$/.test(failure.status)
      ? failure.status
      : undefined;
  const code =
    Number.isInteger(failure?.code) && failure.code >= 100 && failure.code <= 599
      ? failure.code
      : undefined;
  if (status && code !== undefined) return `${status}, HTTP ${code}`;
  if (status) return status;
  if (code !== undefined) return `HTTP ${code}`;
  return undefined;
}

/** Content-free human summary for a terminal non-refusal step failure. */
/**
 * Detect whether `windowText` ends mid-line (on a live log without trailing
 * `\n`) or mid-multiline `REQUEST_FAILURE` JSON payload (missing its closing
 * `}` within `MAX_JSON_BLOCK`). Returns the UTF-8 byte offset within
 * `windowText` where the unfinished record starts so the caller can mark the
 * observation incomplete and rewind the cursor to that record's header.
 */
export function incompleteTrailingRecordStart(windowText, { childExited = false } = {}) {
  if (typeof windowText !== "string" || windowText.length === 0) return undefined;
  let earliest;
  if (!childExited && !windowText.endsWith("\n")) {
    const lastNl = windowText.lastIndexOf("\n");
    earliest = lastNl < 0 ? 0 : Buffer.byteLength(windowText.slice(0, lastNl + 1), "utf8");
  }
  const lines = windowText.split("\n");
  let byteOffset = 0;
  for (let index = 0; index < lines.length; index++) {
    const line = lines[index];
    const lineStart = byteOffset;
    byteOffset += Buffer.byteLength(line, "utf8") + (index + 1 < lines.length ? 1 : 0);
    if (!REQUEST_FAILURE.test(line)) continue;
    let closed = false;
    let hitNextRecord = false;
    let end = index + 1;
    for (; end < lines.length; end++) {
      const nextLine = lines[end];
      if (GLOG_TIME.test(nextLine)) {
        hitNextRecord = true;
        break;
      }
      byteOffset += Buffer.byteLength(nextLine, "utf8") + (end + 1 < lines.length ? 1 : 0);
      if (nextLine === "}") {
        closed = true;
        break;
      }
    }
    if (!closed && !hitNextRecord && end >= lines.length) {
      earliest = earliest === undefined ? lineStart : Math.min(earliest, lineStart);
      break;
    }
    index = hitNextRecord ? end - 1 : closed ? end : end - 1;
  }
  return earliest;
}

/**
 * Retrieve the opaque step failure text for an opaque executor failure, or
 * format recognized step/catalog failures for operator display.
 */
export function stepFailureText(failure) {
  if (failure?.localCatalogMiss === true) {
    if (failure.missingPlanModel === true) {
      return "Antigravity started without a loaded model catalog (MODEL_NOT_FOUND).";
    }
    return "Antigravity lost the selected model from its local catalog (MODEL_NOT_FOUND).";
  }
  const network = NETWORK_FAILURE_LABELS[failure?.network];
  if (typeof network === "string") {
    return `Antigravity lost its network connection to the backend (${network}).`;
  }
  const label = stepFailureLabel(failure);
  return label !== undefined
    ? `Antigravity backend error (${label}).`
    : "Antigravity ended the turn after a backend error.";
}

/** Mark a classified backend observation as incomplete (missing cursor, unreadable, or truncated). */
export function markIncompleteObservation(classified) {
  if (classified && typeof classified === "object") INCOMPLETE_OBSERVATIONS.add(classified);
  return classified;
}

/** Whether a classified backend observation came from a missing, unreadable, or truncated log window. */
export function isIncompleteObservation(classified) {
  return Boolean(
    classified && typeof classified === "object" && INCOMPLETE_OBSERVATIONS.has(classified),
  );
}

/**
 * Non-blocking reader for one `agy acp` process log (`acp-server-*-<pid>.log`).
 * Performs one bounded read at turn end strictly for explicit Google refusals
 * and numeric step timing diagnostics; never polls or sends synthetic RPCs.
 */
export class AgyLog {
  constructor(directory, pid) {
    this.directory = directory;
    this.pid = pid;
    this.path = undefined;
    this.childExited = false;
  }

  async locate() {
    if (this.path) return this.path;
    const suffix = `-${this.pid}.log`;
    const names = (await readdir(this.directory)).filter(
      (name) => name.startsWith("acp-server-") && name.endsWith(suffix),
    );
    if (names.length !== 1) throw new Error("agy log not found");
    this.path = join(this.directory, names[0]);
    return this.path;
  }

  /** The cursor of a turn about to start (best-effort; `undefined` if no log yet). */
  async mark() {
    try {
      return (await stat(await this.locate())).size;
    } catch {
      return undefined;
    }
  }

  async read(from, to) {
    const handle = await open(await this.locate(), "r");
    try {
      const expected = Math.max(0, Math.min(to - from, MAX_WINDOW));
      const buffer = Buffer.alloc(expected);
      let totalRead = 0;
      while (totalRead < expected) {
        const { bytesRead } = await handle.read(
          buffer,
          totalRead,
          expected - totalRead,
          from + totalRead,
        );
        if (bytesRead <= 0) break;
        totalRead += bytesRead;
      }
      const meta = READ_META_STORAGE.getStore();
      if (meta) {
        meta.bytesRead = totalRead;
        meta.expected = expected;
        meta.shortRead = totalRead < expected;
      }
      return buffer.subarray(0, totalRead).toString("utf8");
    } finally {
      await handle.close();
    }
  }

  markExited() {
    this.childExited = true;
  }

  /**
   * Settle a finished turn with a single bounded log read (plus one re-read if
   * the child exited mid-read). Missing or unreadable logs cleanly return `ok`.
   */
  async settle(cursor, _sessionId, _stopReason) {
    if (!Number.isSafeInteger(cursor) || cursor < 0) return markIncompleteObservation(classify([]));
    try {
      let windowText;
      let truncated = false;
      let incompleteRead = false;
      let readFrom = cursor;
      let endOffset;
      for (let pass = 0; pass < 2; pass++) {
        const exitedBefore = this.childExited;
        const size = (await stat(await this.locate())).size;
        if (!Number.isSafeInteger(size) || size < cursor) {
          incompleteRead = true;
          truncated = false;
          endOffset = undefined;
          windowText = "";
          break;
        }
        const span = size - cursor;
        truncated = span > MAX_WINDOW;
        const from = truncated ? size - MAX_WINDOW : cursor;
        readFrom = from;
        const expected = Math.min(span, MAX_WINDOW);
        const meta = { bytesRead: undefined, expected, shortRead: false };
        windowText = await READ_META_STORAGE.run(meta, () => this.read(from, size));
        const validString = typeof windowText === "string";
        const validBytes =
          meta.bytesRead === undefined ||
          (Number.isSafeInteger(meta.bytesRead) && meta.bytesRead >= 0 && !meta.shortRead);
        if (!validString || !validBytes) {
          incompleteRead = true;
          endOffset = undefined;
          windowText = validString ? windowText : "";
        } else {
          incompleteRead = false;
          const byteSpan = meta.bytesRead ?? Buffer.byteLength(windowText, "utf8");
          endOffset = from + byteSpan;
        }
        if (exitedBefore || !this.childExited) break;
      }
      const unfinishedByte = incompleteTrailingRecordStart(windowText, {
        childExited: this.childExited,
      });
      const completeText =
        unfinishedByte !== undefined
          ? Buffer.from(windowText, "utf8").subarray(0, unfinishedByte).toString("utf8")
          : windowText;
      const records = parseRecords(completeText);
      const needsPrior = records.some(
        (record) =>
          (record.kind === "step_failure" || record.kind === "retry") &&
          !transient(record) &&
          record.localCatalogMiss !== true &&
          record.opaqueExecutorError !== true &&
          record.network === undefined,
      );
      const prior = needsPrior
        ? parseRecords(await this.read(Math.max(0, cursor - MAX_WINDOW), cursor))
        : [];
      const result = classify(records, { prior });
      if (truncated || incompleteRead) {
        markIncompleteObservation(result);
      } else if (unfinishedByte !== undefined) {
        markIncompleteObservation(result);
        markSettledEndOffset(result, readFrom + unfinishedByte);
      } else {
        markSettledEndOffset(result, endOffset);
        const timings = parseStepTimings(completeText);
        if (timings) STEP_TIMINGS.set(result, timings);
      }
      return result;
    } catch {
      return markIncompleteObservation(classify([]));
    }
  }
}
