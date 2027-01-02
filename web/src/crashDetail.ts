import type { Status } from "./protocol";
import type { RenderItem } from "./derive";

const SESSION_RESTORE_TIMEOUT_COPY =
  "Reopening this conversation timed out. Reload to retry, or continue in a new session.";

export function isNativeSessionRestoreTimeout(detail: string): boolean {
  const lower = detail.toLowerCase();
  return lower.includes("did not complete acp session/resume") ||
    lower.includes("did not complete acp session/load") ||
    lower.includes("reload to retry restore");
}

/** Read optional structured RPC error data without treating prose as an error. */
export function rpcErrorKind(raw: string): string | null {
  const jsonStart = raw.lastIndexOf("{");
  if (jsonStart < 0) return null;
  try {
    const data: unknown = JSON.parse(raw.slice(jsonStart));
    if (data && typeof data === "object" && "errorKind" in data) {
      const kind = data.errorKind;
      if (typeof kind === "string" && /^[a-z][a-z0-9_]{0,63}$/.test(kind)) return kind;
    }
  } catch {
    // Malformed data stays visible in the original diagnostic.
  }
  return null;
}

/** A turn that the model's own limit ended. No program reports it as an error. */
export const LENGTH_LIMIT_COPY = "The answer was cut off at the model's length limit.";
export const CONTEXT_FULL_COPY = "The conversation is too long for this model. Start a new session.";
const NO_REASON_COPY = "Ended early. The provider gave no reason.";

/** The cause that Matrix Pi or DeepSeek Harness passed on, as one sentence.
 *  Null for the text of every other program. Only a status or a fixed sentence
 *  of these programs names a cause. Any other sentence stays in its own words,
 *  and the body of an answer without a message is only in the details. */
function providerFailure(raw: string): string | null {
  const body = raw.replace(/^Internal error:?\s*/i, "");
  const usage = body.search(/:\s*\{\s*"usage":/);
  if (usage < 0 && !body.startsWith("turn failed:")) return null;
  if (usage >= 0 && isWorkerUsage(body.slice(body.indexOf("{", usage)))) return null;
  const text = (usage < 0 ? body : body.slice(0, usage)).replace(/^turn failed:\s*/, "").trim();
  if (text === "" || text === "matrix-pi: model request failed")
    return NO_REASON_COPY;
  if (/^context_length_exceeded\b|\bprompt is too long\b|\bmaximum context length\b/i.test(text))
    return CONTEXT_FULL_COPY;
  if (/\bstream ended (?:before|without)\b/.test(text))
    return "The answer was cut off. The connection to the provider ended early.";
  const reported = /^(?:OpenAI API error \()?(\d{3})\b\)?:?\s*(.*)$/s.exec(text);
  const answer = reported?.[2] ?? text;
  const readable = reported ? answer === "status code (no body)" : !/[{<]/.test(text);
  const said = providerSentence(answer) ?? (readable ? text : null);
  const status = Number(reported?.[1] ?? 0);
  const cause = status === 401 || status === 403
    ? "The provider refused the key"
    : status === 402
    ? "No credit left at the provider"
    : status === 429
    ? "Provider limit reached"
    : status >= 500 || /^(?:Connection error|Request timed out)\.?$/.test(text)
    ? "The provider is not available"
    : null;
  if (said === null) return cause === null ? NO_REASON_COPY : `${cause} (${status}).`;
  return cause === null ? said : `${cause}: ${said}`;
}

/** The worker puts the usage of a turn beside the error data of any program,
 *  Claude too, as `agent`. Matrix Pi reports its usage without that. */
function isWorkerUsage(json: string): boolean {
  try {
    return Object.hasOwn(JSON.parse(json) as object, "agent");
  } catch {
    return false;
  }
}

function providerSentence(json: string): string | null {
  try {
    const answer = JSON.parse(json) as { message?: unknown; error?: { message?: unknown } | null } | null;
    const message = answer?.error?.message ?? answer?.message;
    return typeof message === "string" && message.trim() ? message.trim() : null;
  } catch {
    return null;
  }
}

/** Pull the human sentence out of ACP errors while retaining raw diagnostics. */
export function prettifyCrashDetail(raw: string): string {
  if (isNativeSessionRestoreTimeout(raw)) {
    return SESSION_RESTORE_TIMEOUT_COPY;
  }
  const trimmed = raw.trim();
  const cause = providerFailure(trimmed);
  if (cause !== null) return cause;
  const jsonStart = trimmed.indexOf("{");
  if (jsonStart >= 0) {
    try {
      const parsed = JSON.parse(trimmed.slice(jsonStart)) as unknown;
      if (parsed && typeof parsed === "object" && "message" in parsed) {
        const message = (parsed as { message: unknown }).message;
        if (typeof message === "string" && message.trim()) {
          return message.trim();
        }
      }
    } catch {
      // Keep the original diagnostic when the payload isn't JSON.
    }
  }
  const message = rpcErrorKind(trimmed)
    ? trimmed.slice(0, trimmed.lastIndexOf("{")).replace(/:\s*$/, "")
    : trimmed;
  return message.replace(/^Internal error:\s*/i, "").trim() || raw;
}

export function crashDetailsMatch(
  left: string | null | undefined,
  right: string | null | undefined,
): boolean {
  if (left == null || right == null) return left == null && right == null;
  return prettifyCrashDetail(left) === prettifyCrashDetail(right);
}

/**
 * While SessionStatusBar is showing the live crash, drop matching trailing
 * lifecycle rows so the same JSON dump isn't painted twice.
 */
export function hideLiveCrashDuplicate(
  items: readonly RenderItem[],
  status: Status,
  crashDetail: string | null,
): RenderItem[] {
  if (status !== "crashed" || crashDetail == null) {
    return items as RenderItem[];
  }
  let end = items.length;
  while (end > 0) {
    const item = items[end - 1];
    if (item?.kind !== "lifecycle" || item.status !== "crashed" || item.recovered) break;
    if (
      item.detail && crashDetail && !crashDetailsMatch(item.detail, crashDetail)
    ) {
      break;
    }
    end -= 1;
  }
  return end === items.length ? items as RenderItem[] : items.slice(0, end);
}
