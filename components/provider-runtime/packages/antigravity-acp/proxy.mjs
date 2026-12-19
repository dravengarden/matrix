// The ACP relay between the Cowboy worker and the official `agy acp` inside
// an account unit (design "Phase 4: split execution", R2-3, R1-5, R2-12,
// R2-16). It admits only the runtime mode's methods, replaces every session's
// MCP servers with the Cowboy facade, appends the target projection to the
// system prompt, and settles each turn with backend refusal evidence.
import { createHash, randomUUID } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import {
  answerDirectNativePermission,
  claimDirectNativePermission,
  DIRECT_NATIVE,
  BYPASS_PERMISSIONS,
  directNativeDecision,
  directNativePermission,
  directNativePermissionOptions,
  directNativePublicHost,
  directNativeToolProvenance,
  toolCallInput,
} from "./direct-native-policy.mjs";
import {
  beginDirectNativeSessionOpen,
  readDirectNativeMode,
  syncDirectNativeMode,
} from "./direct-native-mode-file.mjs";
import {
  directNativePermissionMode,
  notifyDirectNativeMode,
  prepareDirectNativeModeSwitch,
  presentDirectNativeModes,
  resetDirectNativeMode,
} from "./direct-native-modes.mjs";
import {
  observeDirectNativeActivity,
  settleDirectNativeActivity,
  releaseDirectNativeActivity,
} from "./direct-native-pins.mjs";
import { Compaction, compactionStatus, isCompactionPrompt, isSlashPrompt } from "./compaction.mjs";
import { allowedTool, URL_DENIAL_REASON, webUrlArguments, WEB_TOOLS } from "./hook.mjs";
import {
  hasManagedRound,
  managedAllowedTool,
  managedConfigAllowed,
  managedPrompt,
} from "./managed.mjs";
import {
  hasBackendActivity,
  isAuthStepFailure,
  isAutoContinuableStepFailure,
  isIncompleteObservation,
  markIncompleteObservation,
  noticeMatchesStepFailure,
  observedCatalogMissesFor,
  observedStepFailuresFor,
  PRECEDENCE,
  sawCancellationFor,
  settledEndOffsetFor,
  stepFailureCode,
  stepFailureLabel,
  stepFailureText,
  stepTimingsFor,
  terminalStepFailureFor,
} from "./evidence.mjs";
import { EVIDENCE_LIMITS, promptText, recall, updateObservation } from "./memory.mjs";
import {
  agyNotice,
  availableCommands,
  isRetryAgyNotice,
  parseAgyWarningEnvelope,
  planUpdate,
  presentDirectNativeToolCall,
  presentExtension,
  presentedTool,
  presentToolCall,
  resultContent,
  UNPARSEABLE_AGY_WARNING,
} from "./presentation.mjs";
import {
  CONTRACT_OPEN,
  checkReply,
  contractBlock,
  correctionBlock,
  MAX_REPLY_CHARS,
  afterNonce,
  MAX_CORRECTIONS,
  nonceLine,
  schemaRefusal,
} from "./managed-output.mjs";
import { expandSkillCommand, skillCommands } from "./skills.mjs";
import {
  FACADE_PREFIX,
  isPlanEffectiveMode,
  isUnrestrictedMode,
  PlanGate,
  planToolPolicy,
  stripFacadePrefix,
} from "./plan-gate.mjs";
import { resolveMcpCall } from "./mcp-call.mjs";
import { Subagents } from "./subagents.mjs";
import { parseWorkflowTurnHeader } from "./workflow-durable.mjs";

/** Client requests a `runtime` unit forwards; everything else is refused. */
export const RUNTIME_REQUESTS = Object.freeze([
  "initialize",
  "session/new",
  "session/load",
  "session/resume",
  "session/prompt",
  "_session/steering",
  "session/cancel",
  "session/set_mode",
  "session/set_model",
  "session/set_config_option",
]);
export const RUNTIME_NOTIFICATIONS = Object.freeze(["session/cancel", "cowboy/wrapUpHint"]);
export const WRAP_UP_HINT_METHOD = "cowboy/wrapUpHint";
export const WRAP_UP_CAPABILITY_KEY = "cowboy.dev/wrapUpSteering";
export const NATIVE_STEERING_CAPABILITY_KEY = "cowboy.dev/nativeSteering";
export const CLEAN_RECYCLE_CAPABILITY_KEY = "cowboy.dev/cleanRecycle";
export const ATTEMPT_NONCE_KEY = "cowboy.dev/attemptNonce";
/** Agent requests and notifications forwarded to the worker. */
export const AGENT_REQUESTS = Object.freeze(["session/request_permission", "elicitation/create"]);
/** Recalled memory as the prompt block Cowboy prepends. */
export const MEMORY_OPEN = "<matrix_memory_context>";
export function memoryBlock(context) {
  return `${MEMORY_OPEN}\n${context}\n</matrix_memory_context>`;
}

/** Prompt block prefix for internal transient step-failure recovery; suppressed from user echo. */
export const STEP_RECOVERY_OPEN = "<matrix_step_recovery>";
/** Maximum automatic in-turn continuations after transient step failures (e.g. HTTP 404 / 5xx). */
export const MAX_STEP_AUTO_CONTINUES = 2;
/** Default backoff delays (ms) before each automatic in-turn continuation. */
export const DEFAULT_STEP_RETRY_DELAYS_MS = Object.freeze([1500, 3000]);
/**
 * Default backoff delays (ms) after a network failure reaching the backend.
 * `agy` already spent ~10 s on its own in-step retries, so a short blip in the
 * egress path needs longer waits than a backend 404/5xx.
 */
export const DEFAULT_NETWORK_STEP_RETRY_DELAYS_MS = Object.freeze([5000, 20000]);

/** Internal continuation prompt after a transient non-refusal model step failure. */
export function stepRecoveryBlock(failure, structuredNonce = undefined, recoveryId = randomUUID()) {
  const summary = stepFailureText(failure);
  const lines = [
    STEP_RECOVERY_OPEN,
    `The previous inference step was interrupted by a transient backend error (${summary})`,
    "The session and completed tool outputs are intact. Continue from where you stopped:",
    "do not redo work that already completed, and before re-running any command with side",
    "effects, verify whether it already took effect.",
  ];
  if (typeof structuredNonce === "string" && structuredNonce.length > 0) {
    lines.push(
      `When you finish, begin your final message with the exact line ${nonceLine(structuredNonce)}`,
      "followed immediately by only the JSON value matching the required JSON Schema, and nothing else.",
    );
  }
  lines.push(`matrix-recovery-id: ${recoveryId}`, "</matrix_step_recovery>");
  return {
    type: "text",
    text: lines.join("\n"),
  };
}

/** Automatic in-turn continuations after a step that ended without any reply text. */
export const MAX_EMPTY_REPLY_CONTINUES = 1;

const EMPTY_REPLY_LINES = Object.freeze([
  "The previous inference step ended without writing any reply text.",
  "The session and completed tool outputs are intact. Write your reply to the last user",
  "message now; do not redo work that already completed, and before re-running any command",
  "with side effects, verify whether it already took effect.",
]);

/** Internal continuation prompt after a turn whose last step wrote no reply. */
export function emptyReplyBlock(recoveryId = randomUUID()) {
  return {
    type: "text",
    text: [
      STEP_RECOVERY_OPEN,
      ...EMPTY_REPLY_LINES,
      `matrix-recovery-id: ${recoveryId}`,
      "</matrix_step_recovery>",
    ].join("\n"),
  };
}

const EMPTY_REPLY_PREFIX = `${[STEP_RECOVERY_OPEN, ...EMPTY_REPLY_LINES].join("\n")}\n`;
const EMPTY_REPLY_SUFFIX = /^matrix-recovery-id: [a-f0-9-]{36}\n<\/matrix_step_recovery>$/;

const STEP_RECOVERY_ENVELOPE =
  /^<(matrix|cowboy)_step_recovery>\nThe previous inference step was interrupted by a transient backend error \([^\n]{1,200}\)\nThe session and completed tool outputs are intact\. Continue from where you stopped:\ndo not redo work that already completed, and before re-running any command with side\neffects, verify whether it already took effect\.(?:\nWhen you finish, begin your final message with the exact line \1-nonce: [a-f0-9-]{36}\nfollowed immediately by only the JSON value matching the required JSON Schema, and nothing else\.)?\n\1-recovery-id: [a-f0-9-]{36}\n<\/\1_step_recovery>$/;

const MAX_PERSISTED_RECOVERY_DIGESTS = 64;

function recoveryDigest(text) {
  return createHash("sha256").update(text).digest("hex");
}

/** Whether `text` is an exact Cowboy-generated step-recovery prompt envelope (for `session/load` replay). */
export function isStepRecoveryEnvelope(text) {
  if (typeof text !== "string") return false;
  if (text.startsWith(EMPTY_REPLY_PREFIX)) {
    return EMPTY_REPLY_SUFFIX.test(text.slice(EMPTY_REPLY_PREFIX.length));
  }
  return STEP_RECOVERY_ENVELOPE.test(text);
}

/** A `user_message_chunk` echo of a block Cowboy injected into the prompt. */
export function injectedEcho(update) {
  if (update?.sessionUpdate !== "user_message_chunk") return false;
  const text = update.content?.type === "text" ? update.content.text : undefined;
  return (
    typeof text === "string" &&
    (text.startsWith(MEMORY_OPEN) ||
      text.startsWith("<cowboy_memory_context>") ||
      text.startsWith("<matrix_context_restated>") ||
      text.startsWith("<cowboy_context_restated>") ||
      text.startsWith(CONTRACT_OPEN) ||
      text.startsWith("<cowboy_output_contract>"))
  );
}

export const AGENT_NOTIFICATIONS = Object.freeze(["session/update"]);
export const REFUSAL_PREFIX = "antigravity_backend_refusal:";
/** A built-in tool executed despite the gate: the turn ends with this error. */
export const VIOLATION_PREFIX = "antigravity_policy_violation:";
/**
 * A prompt `agy` refused before its agent loop saw it: nothing reached
 * Google, so the account's state does not change (`localRejection`).
 */
export const PROMPT_REJECTED_PREFIX = "antigravity_prompt_rejected:";
/**
 * A turn `agy`'s executor terminated on a non-refusal backend error (such as
 * HTTP 404 NOT_FOUND or HTTP 400 INVALID_ARGUMENT) while still answering ACP
 * `session/prompt` with `stopReason: "end_turn"`. Fails the turn without
 * parking the account and keeps the worker alive for continuation.
 */
export const STEP_FAILED_PREFIX = "antigravity_step_failed:";
/**
 * The prompt errors `agy` answers locally, by exact text (`agy` 1.5.14), each
 * with its closed code and the owner-facing sentence. Only listed texts
 * qualify: any other error stays an unproven outcome.
 */
export const LOCAL_REJECTIONS = Object.freeze([
  Object.freeze({
    code: "image_answer",
    text: "Images can't answer the agent's pending question; reply in text",
    owner:
      "Antigravity is waiting for your answer to its question, and images can't answer it. " +
      "Nothing was sent to Google. Reply in text first, then send the images.",
  }),
]);
/** Tool call states that mean the tool ran (or is running). */
const EXECUTED = new Set(["in_progress", "completed"]);
/**
 * The JSON-RPC code of a settled turn's refusal or violation. Never ACP's
 * `-32000` (`auth_required`): the worker presents that code as rejected
 * credentials and the Controller then cannot read the proxy's closed code.
 */
export const TURN_ERROR_CODE = -32603;
/** What the owner reads for each closed code (the error's `data.message`). */
export const TURN_ERROR_TEXT = Object.freeze({
  violation:
    "A built-in Antigravity tool ran despite Matrix's gate. The turn was ended and the " +
    "account's units are being stopped; review the account before continuing.",
  verification_required:
    "Google asks to verify this Antigravity account. Verify it in the account's browser " +
    "before continuing.",
  location_unsupported:
    "Google refused this Antigravity account: the service is not available in the runtime " +
    "Machine's location.",
  rate_limited:
    "Google rate-limited this Antigravity account. Wait for the limit to reset before " +
    "sending again.",
  suspended: "Google reported this Antigravity account as suspended.",
  unknown_refusal:
    "Matrix could not prove Google's outcome for this turn from the account's log. Review " +
    "the account before continuing.",
});
/** Tool call names remembered per turn (tool_call_update omits the name). */
const MAX_TOOL_CALLS = 1024;
/** Bounded concurrent pending worker-facing permission requests per proxy. */
const MAX_PENDING_PERMISSIONS = 64;
/** Maximum full approval title size (UTF-8 bytes) displayed on Cowboy Web controls (no truncation). */
const MAX_APPROVAL_TITLE_BYTES = 8192;

/**
 * Build an unambiguous, untruncated owner-facing approval title showing the
 * exact frozen JSON execution payload for both `RunCommand` and extension
 * calls (all fields JSON-escaped so literal command text cannot spoof other
 * arguments). Returns `undefined` if the payload cannot be serialized or
 * exceeds `MAX_APPROVAL_TITLE_BYTES` UTF-8 bytes.
 */
function buildApprovalTitle(name, execArgs, route) {
  const label = route ? `${route.server} · ${route.tool}` : name;
  let encoded;
  try {
    encoded = JSON.stringify(execArgs ?? {});
  } catch {
    return undefined;
  }
  if (encoded === undefined) return undefined;
  const title = `${label} ${encoded}`;
  return Buffer.byteLength(title, "utf8") <= MAX_APPROVAL_TITLE_BYTES ? title : undefined;
}

/** Extract an explicit mode string from an ACP session result or update. */
function extractReportedMode(value) {
  const current =
    value?.modes?.currentModeId ??
    value?.currentModeId ??
    (Array.isArray(value?.configOptions)
      ? value.configOptions.find((option) => option?.id === "mode")?.currentValue
      : undefined);
  return typeof current === "string" ? current : undefined;
}
/** A tool call status after which nothing more is reported for it. */
const TERMINAL = new Set(["completed", "failed"]);
/** A tool call of one session: another session may reuse an ID. */
const callKey = (sessionId, id) => `${sessionId}\u0000${id}`;

/** A tool name safe to put in a closed error code. */
function toolCode(name) {
  return /^[A-Za-z0-9_.-]{1,128}$/.test(name) ? name : "unknown";
}

const SESSION_REQUESTS = new Set(["session/new", "session/load", "session/resume"]);

/**
 * The account's plan from `_meta.antigravity.tier` of a session result, as
 * Cowboy's provider-neutral `{ id, name }`, or `undefined`. Only a short slug
 * and a short printable name pass; the tier's `upgradeUri` never leaves the
 * proxy.
 */
export function accountPlan(meta) {
  const tier = meta?.antigravity?.tier;
  if (tier === null || typeof tier !== "object" || Array.isArray(tier)) return undefined;
  const { id, name } = tier;
  if (typeof id !== "string" || !/^[a-z0-9][a-z0-9_-]{0,63}$/.test(id)) return undefined;
  if (typeof name !== "string") return undefined;
  // Printable text only: no character of category C (control, format,
  // surrogate, private use, unassigned) or a line separator anywhere in the
  // reported name (checked before trimming, so a tab or U+2028 at either end
  // clears the plan instead of being trimmed away). Only then are the
  // surrounding spaces trimmed; 1 to 80 code points remain. The Controller
  // and the Web apply the same rule to the name they receive.
  if (/[\p{C}\p{Zl}\p{Zp}]/u.test(name)) return undefined;
  const label = name.trim();
  if (label.length === 0 || [...label].length > 80) return undefined;
  return { id, name: label };
}

/** Whether `value` is a plain JSON object. */
const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);

/** Whether `initialize` client capabilities advertise ACP form elicitation. */
export function supportsFormElicitation(clientCapabilities) {
  const form = clientCapabilities?.elicitation?.form;
  return isObject(form) || form === true;
}

function parseChoices(titled, plain) {
  if (titled !== undefined && plain !== undefined) return null;
  if (titled !== undefined) {
    if (!Array.isArray(titled) || titled.length === 0) return null;
    const choices = new Set();
    for (const option of titled) {
      if (!isObject(option) || typeof option.const !== "string") return null;
      choices.add(option.const);
    }
    return choices;
  }
  if (plain !== undefined) {
    if (!Array.isArray(plain) || plain.length === 0) return null;
    const choices = new Set();
    for (const value of plain) {
      if (typeof value !== "string") return null;
      choices.add(value);
    }
    return choices;
  }
  return undefined;
}

function validOptionalBound(value, { integer = false, min = -Infinity } = {}) {
  if (value === undefined) return true;
  if (typeof value !== "number" || !Number.isFinite(value) || value < min) return false;
  return !integer || Number.isInteger(value);
}

/** Unicode code-point count (JSON Schema string length unit, RFC 8259). */
function codePointLength(value) {
  let count = 0;
  for (const _ of value) count += 1;
  return count;
}

function stringFitsBounds(value, field) {
  const len = codePointLength(value);
  if (field.minLength !== undefined && len < field.minLength) return false;
  if (field.maxLength !== undefined && len > field.maxLength) return false;
  return true;
}

function parseElicitationField(prop) {
  if (!isObject(prop) || typeof prop.type !== "string") return null;
  switch (prop.type) {
    case "string": {
      if (
        !validOptionalBound(prop.minLength, { integer: true, min: 0 }) ||
        !validOptionalBound(prop.maxLength, { integer: true, min: 0 }) ||
        (prop.minLength !== undefined &&
          prop.maxLength !== undefined &&
          prop.minLength > prop.maxLength)
      ) {
        return null;
      }
      const choices = parseChoices(prop.oneOf, prop.enum);
      if (choices === null) return null;
      if (choices !== undefined) {
        return {
          kind: "single",
          choices,
          minLength: prop.minLength,
          maxLength: prop.maxLength,
        };
      }
      return { kind: "string", minLength: prop.minLength, maxLength: prop.maxLength };
    }
    case "array": {
      if (!isObject(prop.items)) return null;
      if (prop.items.anyOf !== undefined && prop.items.oneOf !== undefined) return null;
      const choices = parseChoices(prop.items.anyOf ?? prop.items.oneOf, prop.items.enum);
      if (!choices || choices.size === 0) return null;
      if (
        !validOptionalBound(prop.minItems, { integer: true, min: 0 }) ||
        !validOptionalBound(prop.maxItems, { integer: true, min: 0 }) ||
        (prop.minItems !== undefined &&
          prop.maxItems !== undefined &&
          prop.minItems > prop.maxItems)
      ) {
        return null;
      }
      // Impossible if minimum selection count exceeds the number of distinct choices.
      if (prop.minItems !== undefined && prop.minItems > choices.size) return null;
      return { kind: "multi", choices, minItems: prop.minItems, maxItems: prop.maxItems };
    }
    case "boolean":
      return { kind: "boolean" };
    case "number":
    case "integer": {
      if (
        !validOptionalBound(prop.minimum) ||
        !validOptionalBound(prop.maximum) ||
        (prop.minimum !== undefined && prop.maximum !== undefined && prop.minimum > prop.maximum)
      ) {
        return null;
      }
      if (
        prop.type === "integer" &&
        prop.minimum !== undefined &&
        prop.maximum !== undefined &&
        Math.ceil(prop.minimum) > Math.floor(prop.maximum)
      ) {
        return null;
      }
      return { kind: prop.type, minimum: prop.minimum, maximum: prop.maximum };
    }
    default:
      return null;
  }
}

/**
 * Validate an ACP form `requestedSchema` and extract the renderable field map.
 * Returns `null` if any property is unsupported/malformed, if any entry in
 * `required` does not identify a declared supported field, or if a required
 * field has an impossible constraint (no answer can satisfy it).
 */
export function parseElicitationSchema(requestedSchema) {
  if (!isObject(requestedSchema)) return null;
  if (requestedSchema.type !== undefined && requestedSchema.type !== "object") return null;
  if (!isObject(requestedSchema.properties)) return null;
  const required = new Set();
  if (requestedSchema.required !== undefined) {
    if (!Array.isArray(requestedSchema.required)) return null;
    for (const name of requestedSchema.required) {
      if (typeof name !== "string" || name.length === 0) return null;
      required.add(name);
    }
  }
  const fields = new Map();
  for (const [name, prop] of Object.entries(requestedSchema.properties)) {
    const parsed = parseElicitationField(prop);
    if (!parsed) return null;
    fields.set(name, parsed);
  }
  for (const name of required) {
    const field = fields.get(name);
    if (!field) return null;
    if (field.kind === "single") {
      let anyFits = false;
      for (const choice of field.choices) {
        if (stringFitsBounds(choice, field)) {
          anyFits = true;
          break;
        }
      }
      if (!anyFits) return null;
    } else if (field.kind === "string" && field.maxLength === 0) {
      return null;
    } else if (field.kind === "multi") {
      const minNeeded = Math.max(1, field.minItems ?? 0);
      if (minNeeded > field.choices.size) return null;
      if (field.maxItems !== undefined && field.maxItems < minNeeded) return null;
    }
  }
  return { fields, required };
}

/**
 * Validate an `accept` elicitation `content` object against a previously
 * parsed schema. Preserves valid partial answers on optional fields while
 * rejecting unknown keys, wrong types, unoffered choices, and missing required
 * answers. Uses `Object.defineProperty` so own keys such as `"__proto__"` are
 * never lost to prototype setters. Returns `undefined` for valid content-less
 * accept on an optional schema, a sanitized plain object for valid content, or
 * `null` on mismatch.
 */
export function validateElicitationContent(schema, content) {
  if (content === undefined) {
    return schema.required.size === 0 ? undefined : null;
  }
  if (!isObject(content)) return null;
  for (const name of schema.required) {
    if (!Object.hasOwn(content, name) || content[name] === undefined) return null;
  }
  const sanitized = {};
  for (const [key, value] of Object.entries(content)) {
    if (value === undefined) continue;
    const field = schema.fields.get(key);
    if (!field) return null;
    const isRequired = schema.required.has(key);
    switch (field.kind) {
      case "single":
        if (typeof value !== "string" || !field.choices.has(value)) return null;
        if (!stringFitsBounds(value, field)) return null;
        break;
      case "string":
        if (typeof value !== "string") return null;
        if (isRequired && value.trim().length === 0) return null;
        if (!stringFitsBounds(value, field)) return null;
        break;
      case "multi": {
        if (!Array.isArray(value)) return null;
        if (isRequired && value.length === 0) return null;
        if (field.minItems !== undefined && value.length < field.minItems) return null;
        if (field.maxItems !== undefined && value.length > field.maxItems) return null;
        const seen = new Set();
        for (const item of value) {
          if (typeof item !== "string" || !field.choices.has(item) || seen.has(item)) return null;
          seen.add(item);
        }
        break;
      }
      case "boolean":
        if (typeof value !== "boolean") return null;
        break;
      case "number":
        if (typeof value !== "number" || !Number.isFinite(value)) return null;
        if (field.minimum !== undefined && value < field.minimum) return null;
        if (field.maximum !== undefined && value > field.maximum) return null;
        break;
      case "integer":
        if (typeof value !== "number" || !Number.isInteger(value)) return null;
        if (field.minimum !== undefined && value < field.minimum) return null;
        if (field.maximum !== undefined && value > field.maximum) return null;
        break;
    }
    Object.defineProperty(sanitized, key, {
      value,
      enumerable: true,
      writable: true,
      configurable: true,
    });
  }
  return sanitized;
}

/** A removed field, in the changes a parent applies to its copy. */
const REMOVED = Symbol("removed");

/**
 * `message` (any ACP message `agy` sends) without a raw
 * `_meta.antigravity.tier` at any depth: every `_meta` holder (params,
 * updates, tool calls, tool inputs and outputs, content blocks, array
 * entries, results, error data) loses that one field, plus the
 * `antigravity` and `_meta` objects it leaves empty. Nothing else changes.
 * One iterative post-order walk (no depth limit) visits each value once;
 * an object is copied once, after all its children, only when one of them
 * changed, and a message without a tier is returned as is.
 */
export function stripTier(message) {
  if (message === null || typeof message !== "object") return message;
  const frame = (value, kind, parent, key) => ({
    value,
    kind,
    parent,
    key,
    keys: Object.keys(value),
    next: 0,
    changes: undefined,
  });
  let current = frame(message, undefined, undefined, undefined);
  for (;;) {
    if (current.next < current.keys.length) {
      const key = current.keys[current.next];
      current.next += 1;
      // A tier is removed whole, so its contents need no walk.
      if (current.kind === "antigravity" && key === "tier") {
        current.changes ??= new Map();
        current.changes.set(key, REMOVED);
        continue;
      }
      const item = current.value[key];
      if (item === null || typeof item !== "object") continue;
      const holder = !Array.isArray(current.value);
      const kind =
        holder && key === "_meta"
          ? "meta"
          : current.kind === "meta" && key === "antigravity" && !Array.isArray(item)
            ? "antigravity"
            : undefined;
      current = frame(item, kind, current, key);
      continue;
    }
    let result = current.value;
    if (current.changes !== undefined) {
      result = Array.isArray(result) ? result.slice() : { ...result };
      for (const [key, value] of current.changes) {
        if (value === REMOVED) delete result[key];
        // A JSON key such as `__proto__` is an own data property, never a setter.
        else
          Object.defineProperty(result, key, {
            value,
            writable: true,
            enumerable: true,
            configurable: true,
          });
      }
      // A `_meta` or its `antigravity` emptied by the removal goes too.
      if (current.kind !== undefined && Object.keys(result).length === 0) result = REMOVED;
    }
    const parent = current.parent;
    if (parent === undefined) return result;
    if (result !== current.value) {
      parent.changes ??= new Map();
      parent.changes.set(current.key, result);
    }
    current = parent;
  }
}

/**
 * @param send.agent write one message to `agy`
 * @param send.client write one message to the worker
 * @param runtime a promise of the ready runtime: `{ facade, mcpServer(channel),
 *   sessionCwd(cwd), projection(cwd), checkMirror(cwd), agentCwd(cwd), bindChannel(channel, sessionId),
 *   newChannel(), evidence: { mark(), settle(cursor, sessionId, stopReason) } }`
 */
export class AcpProxy {
  constructor({
    agent,
    agentDelivery,
    mode,
    directNativeModeFile,
    client,
    runtime,
    log = () => {},
    terminate = () => {},
    recycle = undefined,
    subagents = {},
    stepRetryDelaysMs = DEFAULT_STEP_RETRY_DELAYS_MS,
    networkStepRetryDelaysMs = DEFAULT_NETWORK_STEP_RETRY_DELAYS_MS,
    recoveryStateDir = undefined,
  }) {
    this.directNative = mode === DIRECT_NATIVE;
    if (this.directNative && !directNativeModeFile?.validated)
      throw new Error("hook_configuration_invalid");
    this.directNativeModeFile = this.directNative ? directNativeModeFile : undefined;
    this.directNativePermissionIds = this.directNative ? new Set() : undefined;
    if (this.directNative) {
      resetDirectNativeMode(this);
      this.directNativePinned = false;
      this.directNativeOpenTools = new Map();
      this.directNativePinReasons = new Set();
      this.directNativeTasks = new Map();
      this.directNativeSwarmWorkers = new Set();
      this.directNativeLastActivity = undefined;
    }
    this.agent = agent;
    this.agentDelivery = agentDelivery;
    this.client = client;
    this.runtime = runtime;
    this.log = log;
    this.recycle = typeof recycle === "function" ? recycle : undefined;
    this.recoveryStateDir =
      typeof recoveryStateDir === "string" && recoveryStateDir.length > 0
        ? recoveryStateDir
        : undefined;
    const retryDelays = (delays, fallback) =>
      Array.isArray(delays)
        ? delays
            .slice(0, MAX_STEP_AUTO_CONTINUES)
            .map((ms) => (Number.isFinite(ms) && ms >= 0 ? ms : 0))
        : [...fallback];
    this.stepRetryDelaysMs = retryDelays(stepRetryDelaysMs, DEFAULT_STEP_RETRY_DELAYS_MS);
    this.networkStepRetryDelaysMs = retryDelays(
      networkStepRetryDelaysMs,
      DEFAULT_NETWORK_STEP_RETRY_DELAYS_MS,
    );
    /** Active abort callbacks for in-flight step-recovery backoff timers (sessionId -> Set<() => void>). */
    this.stepRetryWaiters = new Map();
    /** Exact recovery prompt blocks injected per session so live echo suppression never drops user text. */
    this.injectedRecoveryEchoes = new Map();
    /** Persisted SHA-256 digest counts of Cowboy-injected recovery blocks per session for replay provenance. */
    this.persistedRecoveryDigests = new Map();
    this.loadedRecoverySessions = new Set();
    /** Remaining per-replay suppression budgets keyed by sessionId -> Map<digest, count>. */
    this.replayRecoveryBudget = new Map();
    /** Serialized per-session reopens (`session/load` / `session/resume`): sessionId -> { id, queue }. */
    this.activeSessionReopens = new Map();
    /** Non-prompt RPCs currently awaiting async preparation before entering `this.pending`. */
    this.inflightNonPromptRpcs = 0;
    /** Set once `agy`'s in-process model catalog drops a selected model key or starts empty (`MODEL_NOT_FOUND`). */
    this.staleModelCatalog = false;
    this.staleCatalogGlobal = false;
    this.staleCatalogMissingPlanModel = false;
    this.staleModelKeys = new Set();
    this.staleModels = new Set();
    /** Negotiated during ACP `initialize`: only recycle cleanly when the worker understands `recycle_worker`. */
    this.hostSupportsCleanRecycle = false;
    this.recycleRequested = false;
    /** Set once this proxy ended `agy` (a stop it never confirmed). */
    this.killed = undefined;
    this.closing = false;
    /** Pre-write prompt reservations kept out of `this.turns` until promotion. */
    this.reservedTurns = new Map();
    /** Per-session cancellation generation fencing staged async preparation. */
    this.cancelGen = new Map();
    /** Cached resolved runtime for synchronous Stop fencing. */
    this.readyRuntime = undefined;
    /** Ends the unit's `agy` (a stop `agy` never confirmed leaves nothing running unseen). */
    this.terminate = (reason) => {
      this.killed ??= reason;
      this.beginShutdown();
      terminate(reason);
    };
    this.pending = new Map();
    /** Active async `fromAgent` handlers so shutdown joins buffered replies. */
    this.agentHandlers = new Set();
    /**
     * Parent prompts `agy` answered whose reply to the worker is not yet
     * written (settlement still running), by the worker's request id: a forced
     * exit still has to answer them, exactly once (`finalized`).
     */
    this.settling = new Map();
    /** Active worker-facing permission requests keyed by unique proxy-allocated worker ID. */
    this.workerPermissions = new Map();
    /** Reverse lookup from normalized native `agy` permission request ID -> worker ID. */
    this.agentPermToWorker = new Map();
    /** Random 128-bit incarnation token so permission IDs never collide across proxy restarts. */
    this.permIncarnation = randomUUID();
    /** Monotonic counter for unique worker-facing permission request IDs. */
    this.nextPermId = 0;
    this.turns = new Map();
    /** Sessions whose structured managed turn ended: native text there is held. */
    this.sealed = new Set();
    /** The account plan `agy` last reported (one proxy serves one account). */
    this.plan = undefined;
    /** The mode `agy` confirmed, per session (absent: unknown). */
    this.modes = new Map();
    /** Mode switch tracking per owner session: { nextSeq, latestSeq, active: Set, overlapped }. */
    this.switchState = new Map();
    /** Facade tool per call ID, for updates and requests that omit the name. */
    this.calls = new Map();
    /** Root sessions admitted by the client (LRU-bounded); guards mode/permission state (R14-M2). */
    this.knownSessions = new Set();
    /** Per-turn nonterminal tool announcements seen only via stale replay, outside live state (R14-M3, R15-M6). */
    this.staleReplayTools = new WeakMap();
    /** The canonical workspace root on the target, once the runtime is ready. */
    this.root = undefined;
    /** `/compact` turns and the context restated after them. */
    this.compaction = new Compaction();
    /**
     * Sessions whose typed `/compact` turn is in flight. A `usage_update` agy
     * sends then measures the history being summarized, not the compacted
     * context; the worker's Controller marks the reading stale at the
     * completion only while no report arrived during the compaction.
     */
    this.compacting = new Set();
    /** Whether the worker renders ACP `notice` updates (its `initialize`). */
    this.notices = false;
    /** Whether the worker advertised form elicitation in an ordinary session. */
    this.elicitationForm = false;
    /** Shared call-correlation and plan-mode dispatch enforcement state. */
    this.planGate = new PlanGate();
    /** Result content of answered calls, until their terminal update. */
    this.results = new Map();
    /** Repository skills of the latest session projection. */
    this.skills = [];
    /** The slash commands `agy` itself offers (after the denied ones). */
    this.agyCommands = [];
    /**
     * Whether this unit serves a managed child; `undefined` until the
     * runtime settles, when nothing `agy` asks for is allowed.
     */
    this.managed = undefined;
    /** Whether the unit enforces kernel-level `IPAddressDeny=` for native URL reads. */
    this.urlFetchConfined = false;
    /** A managed child's one native session, from `session/new` or trusted resume/load. */
    this.managedSession = undefined;
    /** Exact native session ID trusted Machine metadata authorized this managed proxy to restore. */
    this.managedResumeSessionId = undefined;
    /** Whether that initial managed session open is still waiting for `agy`'s answer. */
    this.managedOpening = false;
    /** The subagents this unit runs for its sessions (`subagents.mjs`). */
    this.subagents = new Subagents(this, {
      refusalText: (klass) => TURN_ERROR_TEXT[klass] ?? TURN_ERROR_TEXT.unknown_refusal,
      ...subagents,
    });
    Promise.resolve(runtime).then(
      (ready) => {
        this.readyRuntime = ready;
        this.root = ready?.facade?.root;
        this.facade = ready?.facade;
        this.memory = ready?.memory ?? null;
        if (this.closing) ready?.facade?.quiesce?.();
        /** A managed read-only child (`managed.mjs`): its own allow-list. */
        this.managed = ready?.managed === true;
        this.urlFetchConfined = !this.managed && ready?.urlFetchConfined === true;
        this.managedResumeSessionId =
          this.managed && typeof ready?.managedResumeSessionId === "string"
            ? ready.managedResumeSessionId
            : undefined;
        // A managed child, Tier B subagent, or Swarm worker delegates nothing via Tier A subagents.
        if (
          ready?.facade &&
          !this.directNative &&
          !this.managed &&
          !ready?.subagentPolicy &&
          !ready?.swarmPolicy
        ) {
          ready.facade.subagents = this.subagents;
        }
        ready?.facade?.setAuthorizer?.((call, meta) => this.authorizeFacadeCall(call, meta));
        ready?.facade?.setAdmitter?.((call) => this.admitFacadeCall(call));
      },
      () => {},
    );
    this.queue = Promise.resolve();
  }

  /**
   * Whether `agy` may run the tool named `name` in this unit. Nothing is
   * allowed before the runtime established the unit's policy.
   */
  allows(name, sessionId, args) {
    if (this.managed === undefined) return false;
    // A lazy `call_mcp_tool` is judged as the tool it invokes (mcp-call.mjs).
    ({ name, args } = resolveMcpCall(name, args));
    if (this.directNative) {
      const writable =
        !isPlanEffectiveMode(this.effectiveMode(sessionId)) &&
        readDirectNativeMode(this.directNativeModeFile.path);
      return (
        directNativeDecision(name, {
          writable,
          args,
          mcpServers: this.readyRuntime?.directNativeMcpServers,
          urlArgumentsValid:
            name !== "read_url_content" ||
            webUrlArguments(args, writable ? undefined : directNativePublicHost),
          urlDenial: URL_DENIAL_REASON,
        }).decision !== "deny"
      );
    }
    return this.managed
      ? managedAllowedTool(name)
      : allowedTool(name, { urlFetchConfined: this.urlFetchConfined });
  }

  /**
   * Whether a managed child's message names a session other than its own
   * (or arrives before it has one): such messages are never granted,
   * recorded or forwarded. Always false outside managed mode, and true
   * while the unit's policy is still unknown.
   */
  foreignSession(params) {
    if (this.managed === false) return false;
    return this.managedSession === undefined || params?.sessionId !== this.managedSession;
  }

  /**
   * Why a managed child's request for `sessionId` is refused, if it is: it
   * has exactly one native session. A fresh managed child creates its session
   * via `session/new`. A resumed managed child whose trusted Machine-owned
   * descriptor carries `managed_session_id` may reopen ONLY that exact native
   * ID via `session/resume` or `session/load` (refusing `session/new` and
   * every foreign session ID).
   */
  managedSessionRefusal(method, params) {
    if (method === "initialize") return undefined;
    if (method === "session/new") {
      if (this.managedResumeSessionId !== undefined) {
        return "A resumed Matrix managed call may only reopen its own Antigravity session";
      }
      return this.managedSession !== undefined || this.managedOpening
        ? "A Matrix managed call has one Antigravity session"
        : undefined;
    }
    const sessionId = params?.sessionId;
    if (
      (method === "session/resume" || method === "session/load") &&
      this.managedSession === undefined &&
      this.managedResumeSessionId !== undefined
    ) {
      if (this.managedOpening) {
        return "A Matrix managed call has one Antigravity session";
      }
      if (sessionId !== this.managedResumeSessionId) {
        return "A Matrix managed call may use only its own Antigravity session";
      }
      return undefined;
    }
    if (this.managedSession === undefined || sessionId !== this.managedSession) {
      return "A Matrix managed call may use only its own Antigravity session";
    }
    return undefined;
  }

  /**
   * The mode a request asks for, applied only once `agy` accepts it: an
   * unknown or changing mode never auto-approves a permission.
   */
  requestedMode(method, params) {
    const sessionId = params?.sessionId;
    if (typeof sessionId !== "string") return undefined;
    if (method === "session/set_mode" && typeof params.modeId === "string") {
      return { sessionId, mode: params.modeId };
    }
    if (
      method === "session/set_config_option" &&
      params.configId === "mode" &&
      typeof params.value === "string"
    ) {
      return { sessionId, mode: params.value };
    }
    return undefined;
  }

  /** Whether `ownerId` currently has any mode switch request in flight. */
  isSwitching(ownerId) {
    return (this.switchState.get(ownerId)?.active.size ?? 0) > 0;
  }

  /** Whether `ownerId` has any active mode switch or session reopen in flight. */
  hasActiveModeOps(ownerId) {
    const state = this.switchState.get(ownerId);
    return (state?.active.size ?? 0) > 0 || (state?.activeReopens.size ?? 0) > 0;
  }

  /**
   * Confirmed effective mode for `sessionId` (subagents inherit their parent's
   * mode). Returns `"switching"` while a mode switch or reopen is in flight,
   * the confirmed mode string when known, or `undefined` when unknown.
   */
  effectiveMode(sessionId) {
    const ownerId = this.subagents.parentOf(sessionId) ?? sessionId;
    if (typeof ownerId !== "string") return undefined;
    if (this.isSwitching(ownerId)) return "switching";
    const mode = this.modes.get(ownerId);
    if (this.hasActiveModeOps(ownerId) && !isPlanEffectiveMode(mode)) return "switching";
    return mode;
  }

  /** Whether `sessionId` is currently governed by restricted/plan enforcement. */
  isPlanMode(sessionId) {
    return isPlanEffectiveMode(this.effectiveMode(sessionId));
  }

  /** Allocate a fresh, incarnation-scoped worker-facing JSON-RPC permission ID. */
  allocateWorkerPermId() {
    this.nextPermId += 1;
    return `cowboy-perm-${this.permIncarnation}-${this.nextPermId}`;
  }

  /** Retire one live worker permission prompt, notifying the worker and resolving/cancelling it. */
  retirePermission(
    workerId,
    { reason = "Permission request cancelled.", notifyWorker = true, replyAgent = true } = {},
  ) {
    const entry = this.workerPermissions.get(workerId);
    if (!entry) return;
    this.workerPermissions.delete(workerId);
    if (entry.agyKey !== undefined && this.agentPermToWorker.get(entry.agyKey) === workerId) {
      this.agentPermToWorker.delete(entry.agyKey);
    }
    entry.cleanup?.();
    if (
      this.directNative &&
      entry.kind === "agent" &&
      this.planGate.modeGeneration(entry.ownerId) !== entry.modeGen
    ) {
      this.log("mode_generation_stale");
    }
    if (notifyWorker) {
      try {
        this.client({
          jsonrpc: "2.0",
          method: "$/cancel_request",
          params: { requestId: workerId },
        });
      } catch {
        // Worker stdout may already be closed during teardown.
      }
    }
    if (entry.kind === "facade") {
      entry.resolve({ allowed: false, reason });
    } else if (entry.kind === "agent" && replyAgent) {
      try {
        this.agent({
          jsonrpc: "2.0",
          id: entry.agyId,
          result: { outcome: { outcome: "cancelled" } },
        });
      } catch {
        // Child stdin may already be closed during teardown.
      }
    } else if (entry.kind === "elicitation" && replyAgent) {
      try {
        this.agent({
          jsonrpc: "2.0",
          id: entry.agyId,
          result: { action: "cancel" },
        });
      } catch {
        // Child stdin may already be closed during teardown.
      }
    }
  }

  /**
   * Retire every pending worker permission matching the supplied filter
   * (`sessionId`, `ownerId`, `turn`, or all when no filter is specified).
   */
  retirePermissions({
    sessionId,
    ownerId,
    turn,
    reason,
    notifyWorker = true,
    includeElicitations = true,
  } = {}) {
    for (const [workerId, entry] of [...this.workerPermissions]) {
      if (!includeElicitations && entry.kind === "elicitation") continue;
      if (sessionId !== undefined && entry.sessionId !== sessionId) continue;
      if (ownerId !== undefined && entry.ownerId !== ownerId) continue;
      if (turn !== undefined && entry.turn !== turn) continue;
      this.retirePermission(workerId, { reason, notifyWorker });
    }
  }

  /**
   * Advance the root owner's mode generation and retire every pending permission
   * across that owner session and all of its active subagents. Never called for
   * a child subagent's own native mode reports. Callers that represent a pure
   * mode toggle (not a session reopen or eviction) pass `includeElicitations: false`
   * because form elicitations (`ask_question`) authorize no tool execution.
   */
  invalidateModeFamily(
    ownerId,
    reason = "The session's mode changed.",
    { includeElicitations = true } = {},
  ) {
    if (typeof ownerId !== "string" || this.subagents.owns(ownerId)) return;
    this.planGate.bumpModeGeneration(ownerId);
    if (this.directNative) syncDirectNativeMode(this, ownerId);
    this.retirePermissions({ ownerId, reason, includeElicitations });
  }

  /** Ensure per-session mode-operation sequence state exists for root owner `sessionId`. */
  ensureSwitchState(sessionId) {
    let state = this.switchState.get(sessionId);
    if (!state) {
      state = {
        incarnation: Symbol("mode-state"),
        nextSeq: 0,
        latestSeq: 0,
        active: new Set(),
        activeReopens: new Set(),
        overlapped: false,
      };
      this.switchState.set(sessionId, state);
    }
    return state;
  }

  /** Whether root owner `ownerId` currently has an unsettled `session/load` or `session/resume`. */
  hasActiveReopen(ownerId) {
    return (this.switchState.get(ownerId)?.activeReopens?.size ?? 0) > 0;
  }

  /** Record the start of a session reopen (`load`/`resume`) in the shared mode sequence. */
  beginModeReopen(sessionId) {
    if (typeof sessionId !== "string" || this.subagents.owns(sessionId)) return undefined;
    const state = this.ensureSwitchState(sessionId);
    const seq = ++state.nextSeq;
    if (state.active.size > 0 || state.activeReopens.size > 0) state.overlapped = true;
    state.latestSeq = seq;
    state.activeReopens.add(seq);
    this.modes.delete(sessionId);
    this.invalidateModeFamily(sessionId, "The session is reloading.");
    return { seq, incarnation: state.incarnation };
  }

  /** Complete one tracked session reopen (`load`/`resume`), on either result or error. */
  finishModeReopen(sessionId, op) {
    if (typeof sessionId !== "string" || op === undefined) return;
    const state = this.switchState.get(sessionId);
    if (!state || state.incarnation !== op.incarnation) return;
    state.activeReopens.delete(op.seq);
    if (state.active.size === 0 && state.activeReopens.size === 0) {
      state.overlapped = false;
      if (!this.knownSessions.has(sessionId)) this.switchState.delete(sessionId);
    }
  }

  /** Record the start of a mode switch on root owner `sessionId`. */
  beginModeSwitch(sessionId) {
    if (typeof sessionId !== "string" || this.subagents.owns(sessionId)) return undefined;
    const state = this.ensureSwitchState(sessionId);
    const seq = ++state.nextSeq;
    if (state.active.size > 0 || state.activeReopens.size > 0) state.overlapped = true;
    state.latestSeq = seq;
    state.active.add(seq);
    this.modes.delete(sessionId);
    this.invalidateModeFamily(sessionId, "The session's mode is changing.", {
      includeElicitations: false,
    });
    return { seq, incarnation: state.incarnation };
  }

  /**
   * Complete one tracked mode switch, failing closed on errors, overlapping
   * replies without an authoritative mode, or empty `session/set_config_option`
   * replies requesting an unrestricted mode.
   */
  finishModeSwitch(sessionId, op, requestedMode, result, { allowEmptyUnrestricted = false } = {}) {
    const state = this.switchState.get(sessionId);
    if (!state || !op || state.incarnation !== op.incarnation) return;
    const seq = op.seq;
    state.active.delete(seq);
    if (state.active.size > 0) {
      // Intermediate switch errors still invalidate switching-era prompts while
      // keeping the effective mode restricted until all switches finish.
      if (result === undefined) {
        this.invalidateModeFamily(sessionId, "A mode switch failed.", {
          includeElicitations: false,
        });
      }
      return;
    }
    const wasOverlapped = state.overlapped;
    const isLatest = seq === state.latestSeq;
    if (state.activeReopens.size === 0) state.overlapped = false;
    // Always invalidate generation & switching-era prompts on final outcome,
    // including errors.
    this.invalidateModeFamily(sessionId, "The session's mode changed.", {
      includeElicitations: false,
    });
    if (result === undefined) {
      this.modes.delete(sessionId);
      return;
    }
    const reported = extractReportedMode(result);
    if (reported !== undefined && isLatest) {
      this.modes.set(sessionId, reported);
    } else if (
      isLatest &&
      typeof requestedMode === "string" &&
      isPlanEffectiveMode(requestedMode)
    ) {
      this.modes.set(sessionId, requestedMode);
    } else if (
      !wasOverlapped &&
      isLatest &&
      typeof requestedMode === "string" &&
      allowEmptyUnrestricted
    ) {
      this.modes.set(sessionId, requestedMode);
    } else {
      // Overlapping switches, newer reopens, or empty set_config_option replies
      // requesting an unrestricted mode stay unknown (fail-closed).
      this.modes.delete(sessionId);
    }
  }

  /** Capture a facade call's turn lifetime at admission for UI progress/result binding. */
  admitFacadeCall(call) {
    const sessionId = call?.sessionId;
    const turn = typeof sessionId === "string" ? this.turns.get(sessionId) : undefined;
    this.planGate.admitCall(call, turn);
  }

  /**
   * Dispatch gate invoked by `Facade.answerOnce` before any tool handler,
   * extension RPC, or inflight registration runs. Returns synchronously for
   * confirmed unrestricted modes, managed calls, allowed reads/stops, and
   * refused writes/subagents; awaits a direct single-use owner approval bound
   * to this exact invocation and `meta.args` for RunCommand and extension calls
   * in plan / unknown / switching / unrecognized modes.
   */
  authorizeFacadeCall(call, meta) {
    if (this.managed === true) return { allowed: true };
    const sessionId = call?.sessionId;
    const ownerId = this.subagents.parentOf(sessionId) ?? sessionId;
    const mode = this.effectiveMode(sessionId);
    const initialModeGen = this.planGate.modeGeneration(ownerId);
    if (!isPlanEffectiveMode(mode)) {
      return {
        allowed: true,
        confirm: () =>
          !this.closing &&
          this.planGate.modeGeneration(ownerId) === initialModeGen &&
          !isPlanEffectiveMode(this.effectiveMode(sessionId)),
      };
    }
    const name = call?.name;
    const execArgs = meta?.args ?? call?.args ?? {};
    const route = this.facade?.extensions?.route?.(name);
    const policy = planToolPolicy(name, execArgs, route);
    if (policy === "allow") {
      return {
        allowed: true,
        confirm: () => !this.closing,
      };
    }
    if (policy === "refuse") {
      if (mode === "plan" && (name === "Subagent" || name === "SendSubagentMessage")) {
        const allowReadOnlySubagent =
          name === "Subagent"
            ? execArgs?.subagent_id !== undefined ||
              ((execArgs?.workspace === undefined || execArgs?.workspace === "inherit") &&
                execArgs?.background !== true &&
                this.subagents.isStrictlyReadOnlyType(execArgs?.type_name))
            : execArgs?.background !== true &&
              this.subagents.isStrictlyReadOnlyChild(sessionId, execArgs?.subagent_id);
        if (allowReadOnlySubagent) {
          return {
            allowed: true,
            confirm: () =>
              !this.closing &&
              (this.effectiveMode(sessionId) === "plan" ||
                !isPlanEffectiveMode(this.effectiveMode(sessionId))),
          };
        }
      }
      const reason =
        mode === "plan"
          ? `${name} is not available in plan mode.`
          : `${name} is unavailable while the session's mode is ${mode ?? "unknown"}.`;
      return { allowed: false, reason };
    }
    const signal = meta?.signal;
    if (signal?.aborted) {
      return { allowed: false, reason: "The tool request was cancelled." };
    }
    const turn = typeof sessionId === "string" ? this.turns.get(sessionId) : undefined;
    if (this.closing || !turn || turn.cancelled || turn.closed) {
      return { allowed: false, reason: `No active turn to authorize ${name} in plan mode.` };
    }
    const child = this.subagents.childOf(sessionId);
    if (child !== undefined && !this.subagents.isOpen(child)) {
      return { allowed: false, reason: `Subagent is no longer active to authorize ${name}.` };
    }
    if (this.workerPermissions.size >= MAX_PENDING_PERMISSIONS) {
      return {
        allowed: false,
        reason: `${name} refused in plan mode: too many pending permission requests.`,
      };
    }
    // Refuse calls whose executable payload contains raw tier metadata that
    // stripTier would hide from the owner approval surface (Medium #14).
    if (stripTier(execArgs) !== execArgs) {
      return {
        allowed: false,
        reason: `${name} refused in plan mode: arguments contain redacted metadata.`,
      };
    }
    const fullTitle = buildApprovalTitle(name, execArgs, route);
    if (fullTitle === undefined) {
      return {
        allowed: false,
        reason: `${name} refused in plan mode: arguments are too large to display in full for owner approval.`,
      };
    }
    const workerId = this.allocateWorkerPermId();
    const modeGen = initialModeGen;
    const attempt = turn.attempt;
    const rawToolCall = {
      toolCallId: `cowboy-plan-${workerId}`,
      name: `${FACADE_PREFIX}${name}`,
      title: `Run ${FACADE_PREFIX}${name}`,
      rawInput: execArgs,
    };
    const presented = {
      ...this.present(rawToolCall, sessionId, { preserveExtensionInput: true }),
      title: fullTitle,
    };
    const options = [
      { optionId: "allow_once", name: "Allow once", kind: "allow_once" },
      { optionId: "reject_once", name: "Reject", kind: "reject_once" },
    ];
    const confirm = () =>
      !this.closing &&
      !signal?.aborted &&
      this.planGate.modeGeneration(ownerId) === modeGen &&
      this.turns.get(sessionId) === turn &&
      turn.attempt === attempt &&
      !turn.cancelled &&
      !turn.closed &&
      (child === undefined || this.subagents.isOpen(child));
    return new Promise((resolve) => {
      let cleanup;
      if (signal) {
        const onAbort = () =>
          this.retirePermission(workerId, { reason: "The tool request was cancelled." });
        signal.addEventListener("abort", onAbort, { once: true });
        cleanup = () => signal.removeEventListener("abort", onAbort);
      }
      this.workerPermissions.set(workerId, {
        kind: "facade",
        sessionId,
        ownerId,
        child,
        turn,
        attempt,
        modeGen,
        toolName: name,
        offeredOptionIds: new Set(["allow_once", "reject_once"]),
        allowOptionIds: new Set(["allow_once"]),
        confirm,
        cleanup,
        resolve,
      });
      this.client({
        jsonrpc: "2.0",
        id: workerId,
        method: "session/request_permission",
        params: {
          sessionId,
          toolCall: presented,
          options,
        },
      });
    });
  }

  /** Forward one non-facade `agy` permission request under a unique worker ID. */
  forwardAgentPermission(agyId, redactedMessage, { sessionId, ownerId, stripStanding }) {
    if (this.closing) {
      return this.rejectPermission(agyId, redactedMessage, "rejected permission: proxy closing");
    }
    const turn = typeof sessionId === "string" ? this.turns.get(sessionId) : undefined;
    if ((!turn && !this.directNative) || turn?.cancelled || turn?.closed) {
      return this.rejectPermission(agyId, redactedMessage, "rejected permission: no live turn");
    }
    const agyKey = JSON.stringify(agyId);
    const rawOptions = Array.isArray(redactedMessage.params?.options)
      ? redactedMessage.params.options
      : [];
    const forwardedOptions = stripStanding
      ? this.directNative
        ? directNativePermissionOptions(rawOptions)
        : rawOptions.filter((option) => option?.kind !== "allow_always")
      : rawOptions;
    const offeredOptionIds = new Set(
      forwardedOptions
        .filter((option) => typeof option?.optionId === "string")
        .map((option) => option.optionId),
    );
    if (stripStanding && forwardedOptions.length === 0) {
      return this.rejectPermission(
        agyId,
        redactedMessage,
        "rejected permission: no non-standing option",
      );
    }
    if (this.workerPermissions.size >= MAX_PENDING_PERMISSIONS) {
      return this.rejectPermission(
        agyId,
        redactedMessage,
        "rejected permission: too many pending requests",
      );
    }
    const workerId = this.allocateWorkerPermId();
    this.agentPermToWorker.set(agyKey, workerId);
    this.workerPermissions.set(workerId, {
      kind: "agent",
      ...(this.directNative
        ? {
            nativeTool: redactedMessage.params?.toolCall,
            nativeStanding: new Set(
              rawOptions
                .filter((option) => option?.kind === "allow_always")
                .map((option) => option.optionId),
            ),
          }
        : {}),
      agyId,
      agyKey,
      sessionId,
      ownerId,
      child: this.subagents.childOf(sessionId),
      turn,
      attempt: turn?.attempt,
      modeGen: this.planGate.modeGeneration(ownerId),
      offeredOptionIds,
    });
    return this.client({
      ...redactedMessage,
      id: workerId,
      params: {
        ...redactedMessage.params,
        options: forwardedOptions,
        toolCall: this.present(redactedMessage.params?.toolCall, sessionId),
      },
    });
  }

  /** Reply to `agy` cancelling an `elicitation/create` without asking the owner. */
  cancelElicitation(id, logMessage) {
    if (logMessage) this.log(logMessage);
    return this.agent({
      jsonrpc: "2.0",
      id,
      result: { action: "cancel" },
    });
  }

  /**
   * Validate and forward one form `elicitation/create` request (`agy`'s
   * `ask_question` UI) under a unique worker ID. Non-form modes (including
   * `url`), managed sessions, inactive turns, and malformed payloads are
   * cancelled cleanly (`{ action: "cancel" }`) so `agy` resolves `ask_question`
   * instead of falling back to chat mode.
   */
  handleAgentElicitation(agyId, redactedMessage) {
    if (this.managed !== false || !this.elicitationForm) {
      return this.cancelElicitation(agyId, "cancelled elicitation: form elicitation unavailable");
    }
    const params = redactedMessage.params;
    if (!isObject(params) || params.mode !== "form") {
      const modeDetail = typeof params?.mode === "string" ? params.mode : "(non-string)";
      return this.cancelElicitation(agyId, `cancelled elicitation: unsupported mode ${modeDetail}`);
    }
    const sessionId = params.sessionId;
    const schema = parseElicitationSchema(params.requestedSchema);
    if (
      typeof sessionId !== "string" ||
      sessionId.length === 0 ||
      typeof params.message !== "string" ||
      schema === null ||
      (params.toolCallId !== undefined &&
        (typeof params.toolCallId !== "string" || params.toolCallId.length === 0))
    ) {
      return this.cancelElicitation(agyId, "cancelled elicitation: invalid form parameters");
    }
    if (this.foreignSession(params)) {
      return this.cancelElicitation(agyId, "cancelled elicitation: foreign session");
    }
    const ended = this.subagents.owns(sessionId) && !this.subagents.active(sessionId);
    if (ended) {
      return this.cancelElicitation(agyId, "cancelled elicitation: subagent ended");
    }
    if (!this.isKnownLiveSession(sessionId, { requireTurn: true })) {
      return this.cancelElicitation(agyId, "cancelled elicitation: no known live session");
    }
    const ownerId = this.subagents.parentOf(sessionId) ?? sessionId;
    if (this.hasActiveReopen(ownerId)) {
      return this.cancelElicitation(agyId, "cancelled elicitation: session is reopening");
    }
    const turn = this.turns.get(sessionId);
    const parentTurn = ownerId !== sessionId ? this.turns.get(ownerId) : undefined;
    if (
      !turn ||
      turn.cancelled ||
      turn.closed ||
      turn.uncertain !== undefined ||
      parentTurn?.uncertain !== undefined
    ) {
      return this.cancelElicitation(agyId, "cancelled elicitation: no live turn");
    }
    if (this.workerPermissions.size >= MAX_PENDING_PERMISSIONS) {
      return this.cancelElicitation(agyId, "cancelled elicitation: too many pending requests");
    }
    const forwardParams = {
      sessionId,
      mode: "form",
      message: params.message,
      requestedSchema: params.requestedSchema,
    };
    if (params.toolCallId !== undefined) forwardParams.toolCallId = params.toolCallId;
    if (isObject(params._meta)) forwardParams._meta = params._meta;
    const agyKey = JSON.stringify(agyId);
    const workerId = this.allocateWorkerPermId();
    this.agentPermToWorker.set(agyKey, workerId);
    this.workerPermissions.set(workerId, {
      kind: "elicitation",
      agyId,
      agyKey,
      sessionId,
      ownerId,
      child: this.subagents.childOf(sessionId),
      turn,
      attempt: turn.attempt,
      schema,
    });
    return this.client({
      jsonrpc: "2.0",
      id: workerId,
      method: "elicitation/create",
      params: forwardParams,
    });
  }

  /** Reply to `agy` rejecting a `session/request_permission` without asking the owner. */
  rejectPermission(id, message, logMessage) {
    const options = Array.isArray(message.params?.options) ? message.params.options : [];
    const reject =
      options.find((option) => option?.kind === "reject_once") ??
      options.find((option) => option?.kind === "reject_always");
    if (logMessage) this.log(logMessage);
    return this.agent({
      jsonrpc: "2.0",
      id,
      result: {
        outcome: reject
          ? { outcome: "selected", optionId: reject.optionId }
          : { outcome: "cancelled" },
      },
    });
  }

  /** The current mode a root session result or update reports; ignored while a
   * switch is outstanding (that switch's answer decides) and ignored for child
   * subagent sessions (whose effective mode is governed solely by their parent). */
  reportMode(sessionId, value) {
    if (
      typeof sessionId !== "string" ||
      this.subagents.owns(sessionId) ||
      !this.knownSessions.has(sessionId) ||
      this.hasActiveModeOps(sessionId)
    ) {
      return;
    }
    const current = extractReportedMode(value);
    if (typeof current === "string") {
      const previous = this.modes.get(sessionId);
      const priorPermission = this.directNativePermissionMode;
      if (this.directNative) {
        if (this.directNativeModeFile.owner !== sessionId) return;
        this.directNativePermissionMode = directNativePermissionMode(
          current,
          priorPermission === BYPASS_PERMISSIONS,
        );
      }
      this.modes.set(sessionId, current);
      if (
        previous !== current ||
        (this.directNative && priorPermission !== this.directNativePermissionMode)
      ) {
        this.invalidateModeFamily(sessionId, "The session's mode changed.", {
          includeElicitations: false,
        });
      }
    }
  }

  /** `toolCall` as Cowboy shows it (see presentation.mjs). */
  present(toolCall, sessionId, { preserveExtensionInput = false, readOnly = false } = {}) {
    if (this.directNative) {
      return presentDirectNativeToolCall(toolCall, {
        mcpServers: this.readyRuntime?.directNativeMcpServers,
        preserveInput: preserveExtensionInput,
      });
    }
    const id = toolCall?.toolCallId;
    const key = typeof id === "string" ? callKey(sessionId, id) : undefined;
    const tool = presentedTool(toolCall?.name);
    if (!readOnly && tool !== undefined && key !== undefined) {
      if (this.calls.size >= MAX_TOOL_CALLS) this.calls.delete(this.calls.keys().next().value);
      this.calls.set(key, tool);
    }
    const known = key !== undefined ? this.calls.get(key) : undefined;
    // An extension tool shows as the MCP call it is (Cowboy, memory, ...).
    const name = typeof toolCall?.name === "string" ? toolCall.name : undefined;
    const extensionName = stripFacadePrefix(name);
    const route = extensionName ? this.facade?.extensions?.route(extensionName) : undefined;
    const shown =
      route && tool === undefined
        ? presentExtension(toolCall, route, { preserveInput: preserveExtensionInput })
        : presentToolCall(toolCall, { root: this.root, known, includeDiff: false });
    // The facade's answer, which `agy` never reports for an MCP tool.
    // M-Proxy-7: Attach diffs ONLY to a uniquely bound `completed` update with a successful facade result.
    if (!readOnly && key !== undefined && TERMINAL.has(toolCall?.status) && this.results.has(key)) {
      const entry = this.results.get(key);
      this.results.delete(key);
      const currentTurn = typeof sessionId === "string" ? this.turns.get(sessionId) : undefined;
      const isTainted = Boolean(currentTurn?.taintedToolCallIds?.has(id));
      const matchesAttempt = entry.turn === currentTurn && entry.attempt === currentTurn?.attempt;
      const bindingOk = entry.call
        ? this.planGate.isBindingConsistent(entry.call, currentTurn)
        : true;
      if (!isTainted && matchesAttempt && bindingOk && entry.content.length) {
        const allowDiff = toolCall?.status === "completed" && !entry.isError;
        const content = allowDiff
          ? entry.content
          : entry.content.filter((item) => item?.type !== "diff");
        if (content.length) return { ...shown, content };
      }
    }
    return shown;
  }

  /**
   * A session update as the worker sees it: a facade tool call presented
   * with its result, `agy`'s own status line as a notice, a plan tool call
   * left out (its plan is sent instead), and only runnable slash commands.
   * `undefined` when nothing is forwarded.
   */
  /** Whether a replayed buffered notification/request belongs to an older or absent turn/attempt (R13-M2, R14-M1). */
  isStaleReplay(sessionId, arrival) {
    if (arrival === undefined) return false;
    const current = typeof sessionId === "string" ? this.turns.get(sessionId) : undefined;
    return !(arrival.turn && current === arrival.turn && current.attempt === arrival.attempt);
  }

  /** Invalidate cached authorization state for a root session evicted from `knownSessions` (R15-M3). */
  evictSessionAuthority(sessionId) {
    if (typeof sessionId !== "string" || this.subagents.owns(sessionId)) return;
    this.modes.delete(sessionId);
    this.switchState.delete(sessionId);
    this.invalidateModeFamily(sessionId, "The session's cached mode was evicted.");
    this.clearStaleReplayTools(sessionId);
  }

  /** Record a client-admitted root session ID (bounded LRU) for mode/permission guards (R14-M2, R15-M3, R17-H1). */
  rememberSession(sessionId) {
    if (typeof sessionId !== "string" || this.subagents.owns(sessionId)) return;
    this.knownSessions.delete(sessionId);
    if (this.knownSessions.size >= MAX_TOOL_CALLS) {
      let evicted;
      for (const candidate of this.knownSessions) {
        if (
          !this.turns.has(candidate) &&
          !this.reservedTurns.has(candidate) &&
          !this.hasActiveModeOps(candidate)
        ) {
          evicted = candidate;
          break;
        }
      }
      // Never evict a session with an active turn or in-flight mode operation
      // so delayed notifications/replies from that operation stay fenced (R17-H1).
      if (evicted !== undefined) {
        this.knownSessions.delete(evicted);
        this.evictSessionAuthority(evicted);
      }
    }
    this.knownSessions.add(sessionId);
  }

  /** Whether `sessionId` is an admitted root or announced child allowed to emit config/mode updates (R15-M4). */
  isAdmittedConfigSession(sessionId) {
    if (typeof sessionId !== "string") return false;
    if (this.knownSessions.has(sessionId)) return true;
    return Boolean(this.subagents.childOf(sessionId)?.announced);
  }

  /** Whether `sessionId` is a known live session eligible for automatic permission approval (R14-M2). */
  isKnownLiveSession(sessionId, { requireTurn = false } = {}) {
    if (typeof sessionId !== "string") return false;
    if (this.subagents.owns(sessionId)) {
      if (!this.subagents.active(sessionId)) return false;
      const turn = this.turns.get(sessionId);
      return Boolean(turn && !turn.cancelled && !turn.closed);
    }
    if (!this.knownSessions.has(sessionId)) return false;
    const turn = this.turns.get(sessionId);
    if (turn && (turn.cancelled || turn.closed)) return false;
    if (requireTurn) return Boolean(turn);
    return true;
  }

  /** Record a policy violation on `turn`, cancel `agy`, and propagate subagent violation. */
  recordViolation(sessionId, turn, name) {
    if (turn.violation !== undefined) return;
    turn.violation = name === undefined ? "unknown" : toolCode(name);
    this.abortStepRetryWaiters(sessionId);
    const parentId = this.subagents.parentOf(sessionId);
    if (parentId !== undefined) this.abortStepRetryWaiters(parentId);
    this.log(`built-in tool ${turn.violation} executed; ending the turn`);
    this.agent({ jsonrpc: "2.0", method: "session/cancel", params: { sessionId } });
    // A subagent's violation ends its parent's turn as well.
    this.subagents.violated(sessionId, turn.violation);
  }

  /**
   * Track per-turn nonterminal tool announcements observed only via stale replay
   * outside live state (R14-M3, R15-M6) and still catch attributable forbidden
   * built-in execution buffered inside a claimed child's opening replay (R15-M2).
   */
  observeStaleReplayTool(sessionId, update) {
    if (
      typeof sessionId !== "string" ||
      !["tool_call", "tool_call_update"].includes(update?.sessionUpdate)
    ) {
      return;
    }
    const turn = this.turns.get(sessionId);
    if (!turn) return;
    const id = update.toolCallId;
    let map = this.staleReplayTools.get(turn);
    const previous = typeof id === "string" ? map?.get(id) : undefined;
    const provenance = this.directNative ? directNativeToolProvenance(update, previous) : undefined;
    const resolvedName = this.directNative
      ? provenance.name
      : typeof update.name === "string"
        ? update.name
        : previous;
    if (typeof id === "string") {
      if (TERMINAL.has(update.status)) {
        map?.delete(id);
      } else if (
        typeof update.name === "string" ||
        (this.directNative &&
          typeof resolvedName === "string" &&
          (Object.hasOwn(update, "rawInput") || Object.hasOwn(update, "args")))
      ) {
        if (!map) {
          map = new Map();
          this.staleReplayTools.set(turn, map);
        }
        map.delete(id);
        if (map.size >= MAX_TOOL_CALLS) {
          map.delete(map.keys().next().value);
        }
        map.set(id, this.directNative ? provenance : update.name);
      } else if (update.sessionUpdate === "tool_call") {
        map?.delete(id);
      }
    }
    if (
      this.subagents.owns(sessionId) &&
      EXECUTED.has(update.status) &&
      !(update.sessionUpdate === "tool_call" && update.status === "in_progress") &&
      typeof resolvedName === "string" &&
      !this.allows(resolvedName, sessionId, provenance?.rawInput)
    ) {
      this.recordViolation(sessionId, turn, resolvedName);
    }
  }

  /** Drop per-turn stale-replay tool provenance entries (R14-M3, R15-M6). */
  clearStaleReplayTools(sessionId, turn = undefined) {
    if (turn) {
      this.staleReplayTools.delete(turn);
      return;
    }
    const active = typeof sessionId === "string" ? this.turns.get(sessionId) : undefined;
    if (active) this.staleReplayTools.delete(active);
  }

  presentUpdate(message, answer = false, { staleReplay = false } = {}) {
    const update = message.params?.update;
    if (update?.sessionUpdate === "available_commands_update") {
      // A managed turn's instruction is never a native command or skill,
      // and nothing is offered before the unit's policy is known.
      if (this.managed !== false) return undefined;
      const kept = availableCommands(update, { directNative: this.directNative });
      const offered = Array.isArray(kept.availableCommands) ? kept.availableCommands : [];
      if (!staleReplay) this.agyCommands = offered.map((command) => command?.name);
      const skills = skillCommands(this.skills, offered);
      const shown = skills.length ? { ...kept, availableCommands: [...offered, ...skills] } : kept;
      return shown === update
        ? message
        : { ...message, params: { ...message.params, update: shown } };
    }
    if (this.notices && !answer) {
      const notice = agyNotice(update);
      if (notice) return { ...message, params: { ...message.params, update: notice } };
    }
    if (!["tool_call", "tool_call_update"].includes(update?.sessionUpdate)) return message;
    const id = update.toolCallId;
    const sessionId = message.params.sessionId;
    const key = typeof id === "string" ? callKey(sessionId, id) : undefined;
    const known = key !== undefined ? this.calls.get(key) : undefined;
    if (this.directNative) {
      // Track the raw tool name across non-terminal updates so subsequent
      // tool_call_updates that omit `name` keep MCP/Web normalization and
      // update_steps checklist projection.
      const name =
        typeof update.name === "string"
          ? update.name
          : update.sessionUpdate === "tool_call_update"
            ? known
            : undefined;
      if (key !== undefined) {
        if (typeof name === "string" && !TERMINAL.has(update.status)) {
          if (this.calls.size >= MAX_TOOL_CALLS) this.calls.delete(this.calls.keys().next().value);
          this.calls.set(key, name);
        } else {
          this.calls.delete(key);
        }
      }
      if (name === "update_steps") {
        const plan = planUpdate(toolCallInput(update), { native: true });
        if (plan) {
          this.client({ ...message, params: { ...message.params, update: plan } });
          return undefined;
        }
      }
      const shown = presentDirectNativeToolCall(update, {
        known: name,
        mcpServers: this.readyRuntime?.directNativeMcpServers,
      });
      return shown === update
        ? message
        : { ...message, params: { ...message.params, update: shown } };
    }
    if (!staleReplay) {
      this.track(sessionId, update);
    }
    if ((presentedTool(update.name) ?? known) === "UpdatePlan") {
      if (!staleReplay) {
        if (key !== undefined && known === undefined) this.calls.set(key, "UpdatePlan");
        if (key !== undefined && TERMINAL.has(update.status)) this.results.delete(key);
      }
      return undefined;
    }
    const shown = this.present(update, sessionId, { readOnly: staleReplay });
    if (shown === update) return message;
    return { ...message, params: { ...message.params, update: shown } };
  }

  /**
   * Remember an announced `cowboy` server call until it ends, so the
   * facade's answer can be attached to it: `agy` announces every call
   * (`tool_call`, with its arguments) before it calls the MCP server, and
   * the MCP request carries no ACP call ID.
   */
  track(sessionId, update) {
    const turn = typeof sessionId === "string" ? this.turns.get(sessionId) : undefined;
    const outcome = this.planGate.trackUpdate(sessionId, update, turn);
    if (typeof sessionId === "string" && Array.isArray(outcome?.contradictedIds)) {
      for (const badId of outcome.contradictedIds) {
        this.results.delete(callKey(sessionId, badId));
      }
    } else if (
      outcome?.contradicted &&
      typeof sessionId === "string" &&
      typeof update?.toolCallId === "string"
    ) {
      this.results.delete(callKey(sessionId, update.toolCallId));
    }
    if (outcome?.evictedId && typeof sessionId === "string") {
      this.results.delete(callKey(sessionId, outcome.evictedId));
    }
  }

  /**
   * The ACP tool call one facade call answers: the exact dispatch-bound ID
   * when correlated by `PlanGate`, else the oldest unbound announcement of the
   * same tool with the same arguments (or same tool). `undefined` when none was
   * announced.
   */
  bind(call) {
    const sessionId = call?.sessionId;
    const turn = typeof sessionId === "string" ? this.turns.get(sessionId) : undefined;
    return this.planGate.bind(call, turn);
  }

  /**
   * The facade answered `call` (before `agy` sees the answer, so before its
   * terminal update): keep the result for that update. A successful
   * `UpdatePlan` becomes the session's ACP plan.
   */
  toolResult(call, result) {
    if (call?.name === "UpdatePlan") {
      const plan = result?.isError === true ? undefined : planUpdate(call.args);
      if (plan && typeof call.sessionId === "string") {
        this.client({
          jsonrpc: "2.0",
          method: "session/update",
          params: { sessionId: call.sessionId, update: plan },
        });
      }
      return;
    }
    const id = this.bind(call);
    if (id === undefined) return;
    const turn = typeof call.sessionId === "string" ? this.turns.get(call.sessionId) : undefined;
    if (turn?.taintedToolCallIds?.has(id)) return;
    if (this.results.size >= MAX_TOOL_CALLS) this.results.delete(this.results.keys().next().value);
    this.results.set(callKey(call.sessionId, id), {
      sessionId: call.sessionId,
      turn,
      attempt: turn?.attempt,
      call,
      isError: result?.isError === true,
      content: resultContent(call.name, call.args, result, this.root),
    });
  }

  /** Discard buffered undelivered facade tool results for `sessionId` (and optional `turn`). */
  clearResults(sessionId, turn = undefined) {
    if (typeof sessionId !== "string") return;
    for (const [key, entry] of [...this.results]) {
      if (entry.sessionId !== sessionId) continue;
      if (turn !== undefined && entry.turn !== turn) continue;
      this.results.delete(key);
    }
  }

  /** A running command's output so far, shown on its tool call. */
  toolProgress(call, text) {
    const id = this.bind(call);
    if (id === undefined || typeof text !== "string") return;
    const turn = typeof call.sessionId === "string" ? this.turns.get(call.sessionId) : undefined;
    if (turn?.taintedToolCallIds?.has(id)) return;
    // Through the same seal as native tool updates.
    const shown = this.holdReply({
      jsonrpc: "2.0",
      method: "session/update",
      params: {
        sessionId: call.sessionId,
        update: {
          sessionUpdate: "tool_call_update",
          toolCallId: id,
          status: "in_progress",
          content: [{ type: "content", content: { type: "text", text } }],
        },
      },
    });
    if (shown !== undefined) this.client(shown);
  }

  /** Latch closing, fence facade, and abort all unwritten reservations cleanly. */
  beginShutdown() {
    if (this.closing) return;
    this.closing = true;
    // Leave already-written `turn.pendingSteer` unsettled until buffered stdout
    // drains (`handoffPromptReply`) or `settleExit` fails it as uncertain;
    // answering `promptRequired` here would falsely promise `not_delivered`.
    if (this.directNative) syncDirectNativeMode(this);
    this.abortAllStepRetryWaiters();
    this.retirePermissions({ reason: "Antigravity proxy is shutting down.", notifyWorker: true });
    this.planGate.clearAll();
    this.results.clear();
    this.readyRuntime?.facade?.quiesce?.();
    this.abortAllReservations();
    this.abortQueuedReopens();
  }

  /**
   * Wait `delayMs` before dispatching an in-turn transient step-failure retry,
   * waking up immediately if the session is cancelled, fenced, or shutting down.
   */
  waitForStepRetry(sessionId, delayMs, isAborted) {
    if (isAborted()) return Promise.resolve(false);
    if (!Number.isFinite(delayMs) || delayMs <= 0) return Promise.resolve(!isAborted());
    return new Promise((resolve) => {
      let done = false;
      let waiters = this.stepRetryWaiters.get(sessionId);
      if (!waiters) {
        waiters = new Set();
        this.stepRetryWaiters.set(sessionId, waiters);
      }
      const finish = (proceed) => {
        if (done) return;
        done = true;
        clearTimeout(timer);
        waiters.delete(abort);
        if (waiters.size === 0) this.stepRetryWaiters.delete(sessionId);
        resolve(proceed && !isAborted());
      };
      const abort = () => finish(false);
      waiters.add(abort);
      const timer = setTimeout(() => finish(true), delayMs);
    });
  }

  /** Immediately wake and abort any pending step-recovery backoff for `sessionId`. */
  abortStepRetryWaiters(sessionId) {
    const waiters = this.stepRetryWaiters.get(sessionId);
    if (!waiters) return;
    for (const abort of [...waiters]) abort();
  }

  /** Immediately wake and abort all pending step-recovery backoff timers. */
  abortAllStepRetryWaiters() {
    for (const sessionId of [...this.stepRetryWaiters.keys()]) {
      this.abortStepRetryWaiters(sessionId);
    }
  }

  /** Latch that `agy`'s in-process model catalog lost a model key or started empty (`MODEL_NOT_FOUND`). */
  markModelCatalogStale(
    modelKey = undefined,
    modelId = undefined,
    { missingPlanModel = false } = {},
  ) {
    this.staleModelCatalog = true;
    if (missingPlanModel) {
      this.staleCatalogMissingPlanModel = true;
    }
    if (typeof modelKey === "string" && modelKey.length > 0) {
      this.staleModelKeys.add(modelKey);
    }
    if (typeof modelId === "string" && modelId.length > 0) {
      this.staleModels.add(modelId);
    } else {
      // Without provable attribution to a single public model ID, fence the
      // entire `agy` process catalog until the worker recycles.
      this.staleCatalogGlobal = true;
    }
    this.abortAllStepRetryWaiters();
  }

  /** Whether this `agy` process's cached model catalog is stale for `modelId` (or overall). */
  isModelCatalogStale(modelId = undefined) {
    if (!this.staleModelCatalog) return false;
    if (this.staleCatalogGlobal || modelId === undefined || this.staleModels.size === 0) {
      return true;
    }
    return this.staleModels.has(modelId) || this.staleModelKeys.has(modelId);
  }

  /** Non-recoverable JSON-RPC error reply when refusing dispatch on a stale model catalog. */
  staleCatalogErrorReply(id, { recycleWorker = false } = {}) {
    const failure = {
      status: "MODEL_NOT_FOUND",
      code: null,
      localCatalogMiss: true,
      ...(this.staleCatalogMissingPlanModel && this.staleModelKeys.size === 0
        ? { missingPlanModel: true }
        : {}),
    };
    return {
      jsonrpc: "2.0",
      id,
      error: {
        code: TURN_ERROR_CODE,
        message: "antigravity_turn_error",
        data: {
          message: `${stepFailureText(failure)} Send a message to restart and continue.`,
          errorKind: "provider_model_not_found",
          cowboy: {
            antigravity_backend: {
              class: "ok",
              successes: 0,
              barrier: false,
              prompts: 0,
              dispatches: 0,
              transient: 0,
              refusals: [],
            },
            ...(recycleWorker ? { recycle_worker: true } : {}),
          },
        },
      },
    };
  }

  /** Whether any other root session or subagent is currently active alongside `sessionId`. */
  hasOtherActiveTurns(sessionId) {
    if (this.subagents.hasAnyLive()) return true;
    for (const activeId of this.turns.keys()) {
      if (activeId !== sessionId) return true;
    }
    for (const record of this.settling.values()) {
      if (!record.finalized && record.sessionId !== sessionId) return true;
    }
    for (const record of this.pending.values()) {
      if (
        record.method === "session/prompt" &&
        !record.internal &&
        !record.finalized &&
        record.sessionId !== sessionId
      ) {
        return true;
      }
    }
    return false;
  }

  /**
   * Latch shared-log overlap (`attemptConcurrent`) on every other live turn
   * and cursor-armed reservation whenever another root prompt or subagent
   * begins sharing `agy`'s process log.
   */
  noteConcurrentTurn(startedSessionId = undefined) {
    for (const [sid, activeTurn] of this.turns) {
      if (startedSessionId !== undefined && sid === startedSessionId) continue;
      activeTurn.attemptConcurrent = true;
      this.abortStepRetryWaiters(sid);
    }
    for (const [sid, reserved] of this.reservedTurns) {
      if (startedSessionId !== undefined && sid === startedSessionId) continue;
      if (reserved.cursorTaken) reserved.attemptConcurrent = true;
    }
  }

  /** Whether any other prompt, reservation, settling reply, lifecycle/config RPC, or live subagent remains open. */
  hasOtherOpenWork(currentRecord = undefined) {
    if (
      this.reservedTurns.size > 0 ||
      this.subagents.hasAnyLive() ||
      this.inflightNonPromptRpcs > 0 ||
      this.activeSessionReopens.size > 0
    ) {
      return true;
    }
    for (const record of this.settling.values()) {
      if (record !== currentRecord && !record.finalized) return true;
    }
    for (const record of this.pending.values()) {
      if (!record.finalized && record !== currentRecord) {
        return true;
      }
    }
    for (const sid of this.turns.keys()) {
      if (sid !== currentRecord?.sessionId) return true;
    }
    return false;
  }

  /** Whether this settling reply is the final quiet boundary eligible to recycle a stale worker. */
  canRecycleWorker(currentRecord = undefined) {
    return (
      this.hostSupportsCleanRecycle === true &&
      this.staleModelCatalog === true &&
      !this.directNativePinned &&
      !this.closing &&
      !this.recycleRequested &&
      !this.hasOtherOpenWork(currentRecord)
    );
  }

  /** Ask the launcher to recycle the stale `agy` process cleanly at a quiet boundary. */
  requestRecycle() {
    if (!this.hostSupportsCleanRecycle || this.recycleRequested || this.closing) return;
    this.recycleRequested = true;
    this.log("recycling agy worker at turn boundary after stale local model catalog");
    try {
      this.recycle?.();
    } catch {
      // Launcher cleanup will still finish on exit.
    }
  }

  recoveryLedgerFile(sessionId) {
    if (!this.recoveryStateDir || typeof sessionId !== "string" || sessionId.length === 0) {
      return undefined;
    }
    return join(this.recoveryStateDir, `${recoveryDigest(sessionId)}.json`);
  }

  loadRecoveryDigests(sessionId) {
    let counts = this.persistedRecoveryDigests.get(sessionId);
    if (!this.loadedRecoverySessions.has(sessionId)) {
      this.loadedRecoverySessions.add(sessionId);
      const file = this.recoveryLedgerFile(sessionId);
      if (file) {
        try {
          const parsed = JSON.parse(readFileSync(file, "utf8"));
          const ensure = () => {
            if (!counts) {
              counts = new Map();
              this.persistedRecoveryDigests.set(sessionId, counts);
            }
            return counts;
          };
          if (Array.isArray(parsed)) {
            const target = ensure();
            for (const entry of parsed) {
              if (typeof entry === "string" && /^[0-9a-f]{64}$/.test(entry)) {
                target.set(entry, (target.get(entry) ?? 0) + 1);
              }
            }
          } else if (
            parsed !== null &&
            typeof parsed === "object" &&
            !Array.isArray(parsed) &&
            parsed.version === 2 &&
            parsed.counts !== null &&
            typeof parsed.counts === "object" &&
            !Array.isArray(parsed.counts)
          ) {
            const target = ensure();
            for (const [digest, rawCount] of Object.entries(parsed.counts)) {
              if (/^[0-9a-f]{64}$/.test(digest) && Number.isSafeInteger(rawCount) && rawCount > 0) {
                target.set(digest, rawCount);
              }
            }
          }
        } catch {
          // Missing or unreadable ledger fails closed (nothing suppressed on replay).
        }
      }
    }
    return counts;
  }

  /** Reset any per-replay echo suppression budget for `sessionId` (e.g. before a new `session/load`). */
  resetReplayRecoveryBudget(sessionId) {
    if (typeof sessionId === "string" && sessionId.length > 0) {
      this.replayRecoveryBudget.delete(sessionId);
    }
  }

  /** Initialize a fresh per-replay echo suppression budget right when forwarding a validated reopen. */
  initReplayRecoveryBudget(sessionId) {
    if (typeof sessionId !== "string" || sessionId.length === 0) return;
    const persisted = this.loadRecoveryDigests(sessionId);
    this.replayRecoveryBudget.set(sessionId, persisted ? new Map(persisted) : new Map());
  }

  /** Serialize validated `session/load` / `session/resume` reopens for the same `sessionId`. */
  dispatchOrQueueSessionReopen(sessionId, id, record, forwarded) {
    const active = this.activeSessionReopens.get(sessionId);
    if (active) {
      active.queue.push({ id, record, forwarded });
      return;
    }
    this.activeSessionReopens.set(sessionId, { id, queue: [] });
    this.initReplayRecoveryBudget(sessionId);
    this.pending.set(id, record);
    this.agent(forwarded);
  }

  /** Complete the active reopen for `sessionId` and advance the next queued reopen, if any. */
  finishSessionReopen(sessionId, id) {
    if (typeof sessionId !== "string" || sessionId.length === 0) return;
    const active = this.activeSessionReopens.get(sessionId);
    if (!active || active.id !== id) return;
    this.resetReplayRecoveryBudget(sessionId);
    const next = !this.closing ? active.queue.shift() : undefined;
    if (next) {
      active.id = next.id;
      this.initReplayRecoveryBudget(sessionId);
      this.pending.set(next.id, next.record);
      this.agent(next.forwarded);
      return;
    }
    this.activeSessionReopens.delete(sessionId);
  }

  /** Reject any reopens queued behind an active reopen when the proxy shuts down. */
  abortQueuedReopens() {
    for (const [sessionId, active] of [...this.activeSessionReopens]) {
      const queued = active.queue.splice(0);
      for (const item of queued) {
        if (item.record.channel) item.record.runtime?.unbindChannel?.(item.record.channel);
        if (item.record.modeOp !== undefined) {
          this.finishModeReopen(sessionId, item.record.modeOp);
        }
        this.refuse(item.id, "Antigravity proxy is shutting down", -32603);
      }
      if (!this.pending.has(active.id)) {
        this.activeSessionReopens.delete(sessionId);
      }
    }
  }

  /** Record one exact step-recovery block text injected into `sessionId` for live and replay echo suppression. */
  rememberRecoveryEcho(sessionId, text) {
    if (typeof sessionId !== "string" || typeof text !== "string") return;
    let echoes = this.injectedRecoveryEchoes.get(sessionId);
    if (!echoes) {
      echoes = new Set();
      this.injectedRecoveryEchoes.set(sessionId, echoes);
    }
    echoes.add(text);
    const counts = this.loadRecoveryDigests(sessionId) ?? new Map();
    this.persistedRecoveryDigests.set(sessionId, counts);
    const digest = recoveryDigest(text);
    const prev = counts.get(digest) ?? 0;
    counts.delete(digest);
    counts.set(digest, prev + 1);
    while (counts.size > MAX_PERSISTED_RECOVERY_DIGESTS) {
      const oldest = counts.keys().next().value;
      if (oldest === undefined) break;
      counts.delete(oldest);
    }
    this.resetReplayRecoveryBudget(sessionId);
    const file = this.recoveryLedgerFile(sessionId);
    if (file) {
      try {
        mkdirSync(this.recoveryStateDir, { recursive: true, mode: 0o700 });
        writeFileSync(file, JSON.stringify({ version: 2, counts: Object.fromEntries(counts) }), {
          mode: 0o600,
        });
      } catch {
        // Best-effort persistence; live echo suppression still holds in-process.
      }
    }
  }

  /**
   * Whether `update` is an ACP echo of a Cowboy-injected step-recovery prompt:
   * during a live turn, matches only exact blocks injected into that session;
   * during `session/load` replay (no active turn), requires BOTH the complete
   * generated recovery envelope AND remaining persisted occurrence budget for
   * that session so a genuine pasted copy of an earlier recovery block is never hidden.
   */
  isInjectedStepRecoveryEcho(sessionId, update) {
    if (update?.sessionUpdate !== "user_message_chunk") return false;
    const text = update.content?.type === "text" ? update.content.text : undefined;
    if (typeof text !== "string") return false;
    if (this.turns.has(sessionId)) {
      const echoes = this.injectedRecoveryEchoes.get(sessionId);
      if (!echoes?.has(text)) return false;
      echoes.delete(text);
      if (echoes.size === 0) this.injectedRecoveryEchoes.delete(sessionId);
      return true;
    }
    if (!isStepRecoveryEnvelope(text)) return false;
    let budget = this.replayRecoveryBudget.get(sessionId);
    if (!budget) {
      const persisted = this.loadRecoveryDigests(sessionId);
      budget = persisted ? new Map(persisted) : new Map();
      this.replayRecoveryBudget.set(sessionId, budget);
    }
    const digest = recoveryDigest(text);
    const remaining = budget.get(digest) ?? 0;
    if (remaining <= 0) return false;
    if (remaining === 1) budget.delete(digest);
    else budget.set(digest, remaining - 1);
    return true;
  }

  /** Client stdin reached EOF: latch closing and settle unwritten reservations. */
  closeInput() {
    this.beginShutdown();
  }

  /** Run `fromAgent(message)` while tracking it so shutdown waits through `endPrompt`. */
  trackAgentMessage(message) {
    const task = Promise.resolve().then(() => this.fromAgent(message));
    this.agentHandlers.add(task);
    const done = () => this.agentHandlers.delete(task);
    task.then(done, (error) => {
      done();
      this.log(error?.message ?? String(error));
    });
    return task;
  }

  /** Wait up to `ms` for all tracked `fromAgent` terminal handlers to finish. */
  async settleAgentHandlers(ms) {
    const deadline = Date.now() + Math.max(0, ms);
    const awaited = new Set();
    while (true) {
      const pending = [...this.agentHandlers].filter((task) => !awaited.has(task));
      if (pending.length === 0) return true;
      const remaining = deadline - Date.now();
      if (remaining <= 0) return false;
      let timer;
      const expired = new Promise((resolve) => {
        timer = setTimeout(() => resolve("timeout"), remaining);
      });
      let outcome;
      try {
        outcome = await Promise.race([Promise.allSettled(pending).then(() => "done"), expired]);
      } finally {
        clearTimeout(timer);
      }
      if (outcome === "timeout") return false;
      for (const task of pending) awaited.add(task);
    }
  }

  abortAllReservations() {
    for (const [sessionId, reserved] of [...this.reservedTurns]) {
      reserved.cancelled = true;
      this.bumpCancelGen(sessionId);
      reserved.cancelResolve?.();
      this.releaseReservation(sessionId, reserved);
      if (reserved.record && !reserved.record.finalized) {
        this.endPrompt(reserved.record, {
          jsonrpc: "2.0",
          id: reserved.id,
          result: { stopReason: "cancelled" },
        });
      }
    }
  }

  bumpCancelGen(sessionId) {
    const next = (this.cancelGen.get(sessionId) ?? 0) + 1;
    this.cancelGen.set(sessionId, next);
    return next;
  }

  releaseReservation(sessionId, reserved) {
    if (this.reservedTurns.get(sessionId) === reserved) {
      this.reservedTurns.delete(sessionId);
      if (this.directNative) settleDirectNativeActivity(this, sessionId);
    }
  }

  handleWrapUpHint(params) {
    const sessionId = params?.sessionId;
    const attemptNonce = params?.attemptNonce;
    if (
      typeof sessionId !== "string" ||
      typeof attemptNonce !== "string" ||
      !attemptNonce ||
      this.directNative ||
      this.managed !== false ||
      this.subagents.owns(sessionId)
    ) {
      return;
    }
    const entry = this.turns.get(sessionId) ?? this.reservedTurns.get(sessionId);
    if (
      !entry ||
      entry.attemptNonce !== attemptNonce ||
      entry.compacting ||
      entry.cancelled ||
      entry.structured ||
      !entry.wrapUp ||
      entry.wrapUp.delivered
    ) {
      return;
    }
    entry.wrapUp.pending = true;
  }

  replySteering(id, outcome) {
    this.client({ jsonrpc: "2.0", id, result: { outcome } });
  }

  /** Steering bypasses the client queue, but can only join a prompt already sent to agy. */
  handleSteering(id, params) {
    const sessionId = params?.sessionId;
    const priority = params?._meta?.steering?.priority;
    const turn = this.turns.get(sessionId);
    const oldAgyId = turn?.activeAgyId;
    const oldRecord = this.pending.get(oldAgyId);
    if (
      this.closing ||
      this.managed !== false ||
      typeof sessionId !== "string" ||
      sessionId.length === 0 ||
      this.subagents.owns(sessionId) ||
      (priority !== undefined && priority !== "now") ||
      !Array.isArray(params?.prompt) ||
      params.prompt.length === 0 ||
      isSlashPrompt(params.prompt) ||
      !turn ||
      turn.cancelled ||
      turn.compacting ||
      turn.structured ||
      turn.closed ||
      turn.violation !== undefined ||
      turn.uncertain !== undefined ||
      turn.pendingSteer !== undefined ||
      oldAgyId === undefined ||
      oldRecord?.method !== "session/prompt" ||
      oldRecord.sessionId !== sessionId ||
      oldRecord.internal ||
      oldRecord.finalized ||
      oldRecord.supersededBy !== undefined
    ) {
      this.replySteering(id, "promptRequired");
      return;
    }
    const steerAgyId = `cowboy-steer-${randomUUID()}`;
    this.pending.set(steerAgyId, {
      ...oldRecord,
      replyId: oldRecord.replyId ?? oldAgyId,
      steerFrom: oldAgyId,
      steerClientId: id,
    });
    oldRecord.supersededBy = steerAgyId;
    turn.pendingSteer = { clientSteerId: id, oldAgyId, newAgyId: steerAgyId };
    try {
      this.agent({
        jsonrpc: "2.0",
        id: steerAgyId,
        method: "session/prompt",
        params: { sessionId, prompt: params.prompt },
      });
    } catch (error) {
      this.log(`client steering failed: ${error?.message ?? String(error)}`);
      this.pending.delete(steerAgyId);
      delete oldRecord.supersededBy;
      this.finishPendingSteer(turn, "promptRequired");
    }
  }

  /** Answer the steering RPC once, independently of native prompt ownership. */
  finishPendingSteer(turn, outcome) {
    const pending = turn?.pendingSteer;
    if (!pending) return;
    // Stop may settle the steering RPC before either native reply arrives.
    // Keep the linked prompt records until the reply order decides who owns
    // the original worker prompt; never treat both as its ending.
    turn.pendingSteer = undefined;
    const next = this.pending.get(pending.newAgyId);
    if (next) delete next.steerClientId;
    this.replySteering(pending.clientSteerId, outcome);
  }

  /** Fail an already-written steering RPC when agy exits before confirming handoff. */
  failPendingSteer(turn, message) {
    const pending = turn?.pendingSteer;
    if (!pending) return;
    turn.pendingSteer = undefined;
    const next = this.pending.get(pending.newAgyId);
    if (next) delete next.steerClientId;
    this.client({
      jsonrpc: "2.0",
      id: pending.clientSteerId,
      error: {
        code: TURN_ERROR_CODE,
        message: "antigravity_steering_uncertain",
        data: { message },
      },
    });
  }

  /** Consume intermediate native replies before any ordinary turn cleanup. */
  handoffPromptReply(id, record, turn, message) {
    if (record.steerFrom !== undefined) {
      // The new prompt answered before its predecessor (e.g. a rejection).
      // No handoff was confirmed; the predecessor still owns the turn.
      const old = this.pending.get(record.steerFrom);
      if (old?.supersededBy === id) delete old.supersededBy;
      if (turn?.pendingSteer?.newAgyId === id) this.finishPendingSteer(turn, "promptRequired");
      return true;
    }
    if (record.supersededBy === undefined || turn?.activeAgyId !== id) return false;
    const next = this.pending.get(record.supersededBy);
    if (next?.steerFrom !== id) return false;
    // agy 1.5.22 ends the old RPC, not the running turn. Keep the evidence
    // cursor, tool/permission state and facade lifetime across this handoff.
    // Keep an absent usage report too: the existing aggregation pipeline
    // must not relabel a later report alone as the complete turn's usage.
    turn.attemptUsage.push(message.result?.usage);
    turn.activeAgyId = record.supersededBy;
    delete next.steerFrom;
    this.finishPendingSteer(turn, turn.cancelled ? "promptRequired" : "injected");
    return true;
  }

  /** Reserve an inbound `session/prompt` synchronously upon arrival so a
   * synchronous `session/cancel` or `cowboy/wrapUpHint` arriving right behind
   * it (even in the same stdin chunk while `this.queue` is busy) cannot overtake
   * or miss the prompt. */
  reserveIncomingPrompt(message) {
    if (
      this.closing ||
      message === null ||
      typeof message !== "object" ||
      Array.isArray(message) ||
      message.id === undefined ||
      message.method !== "session/prompt"
    ) {
      return undefined;
    }
    const sessionId = message.params?.sessionId;
    if (
      typeof sessionId !== "string" ||
      this.turns.has(sessionId) ||
      this.reservedTurns.has(sessionId)
    ) {
      return undefined;
    }
    let attemptNonce;
    const rawMeta = message.params?._meta;
    if (
      rawMeta !== null &&
      typeof rawMeta === "object" &&
      !Array.isArray(rawMeta) &&
      Object.hasOwn(rawMeta, ATTEMPT_NONCE_KEY) &&
      typeof rawMeta[ATTEMPT_NONCE_KEY] === "string"
    ) {
      attemptNonce = rawMeta[ATTEMPT_NONCE_KEY];
    }
    let cancelResolve;
    const cancelPromise = new Promise((resolve) => {
      cancelResolve = resolve;
    });
    const record = { method: "session/prompt", sessionId, finalized: false };
    const reserved = {
      id: message.id,
      sessionId,
      record,
      attemptNonce,
      compacting: isCompactionPrompt(message.params?.prompt),
      structured: Boolean(hasManagedRound(message.params)),
      wrapUp: { pending: false, delivered: false },
      cursorTaken: false,
      attemptConcurrent: false,
      cancelled: false,
      cancelGen: this.cancelGen.get(sessionId) ?? 0,
      cancelResolve,
      cancelPromise,
    };
    this.reservedTurns.set(sessionId, reserved);
    return reserved;
  }

  /** Messages from the worker are handled strictly in order, except synchronous
   * `cowboy/wrapUpHint`, `session/cancel` and `_session/steering` bypasses, and synchronous
   * `session/prompt` reservation ahead of `this.queue`. */
  fromClient(message) {
    if (message?.method === "_cowboy/cancelTurn" && message.id !== undefined) {
      return this.confirmCancel(message);
    }
    if (message?.method === "_session/steering" && message.id !== undefined) {
      this.handleSteering(message.id, message.params);
      return Promise.resolve();
    }
    if (
      message !== null &&
      typeof message === "object" &&
      !Array.isArray(message) &&
      message.id === undefined
    ) {
      if (message.method === WRAP_UP_HINT_METHOD) {
        this.handleWrapUpHint(message.params);
        return Promise.resolve();
      }
      if (message.method === "session/cancel") {
        if (this.managed === undefined) {
          const sid = message.params?.sessionId;
          if (typeof sid === "string" && this.reservedTurns.has(sid)) {
            return this.cancel(message).catch((error) =>
              this.log(`client cancel failed: ${error.message}`),
            );
          }
        }
        if (this.foreignSession(message.params)) {
          this.log("dropped session/cancel");
          return Promise.resolve();
        }
        return this.cancel(message).catch((error) =>
          this.log(`client cancel failed: ${error.message}`),
        );
      }
    }
    // Request-form `session/cancel` (with JSON-RPC id) must run the exact same
    // synchronous cancellation fence as the notification form while preserving
    // its JSON-RPC reply.
    if (
      message !== null &&
      typeof message === "object" &&
      !Array.isArray(message) &&
      message.id !== undefined &&
      message.method === "session/cancel"
    ) {
      if (this.managed === true) {
        const refusal = this.managedSessionRefusal("session/cancel", message.params);
        if (refusal) {
          this.refuse(message.id, refusal, -32602);
          return Promise.resolve();
        }
      }
      if (
        this.managed !== undefined ||
        (typeof message.params?.sessionId === "string" &&
          this.reservedTurns.has(message.params.sessionId))
      ) {
        return this.cancel(message).catch((error) =>
          this.log(`client cancel failed: ${error.message}`),
        );
      }
    }
    let preReserved;
    if (
      message !== null &&
      typeof message === "object" &&
      !Array.isArray(message) &&
      message.id !== undefined &&
      message.method === "session/prompt"
    ) {
      if (this.closing) {
        this.refuse(message.id, "Antigravity proxy is shutting down", -32603);
        return Promise.resolve();
      }
      const sessionId = message.params?.sessionId;
      if (typeof sessionId !== "string") {
        this.refuse(message.id, "sessionId is required", -32602);
        return Promise.resolve();
      }
      if (this.turns.has(sessionId) || this.reservedTurns.has(sessionId)) {
        this.refuse(message.id, "A turn is already running in this session", -32603);
        return Promise.resolve();
      }
      preReserved = this.reserveIncomingPrompt(message);
      if (!preReserved) {
        this.refuse(message.id, "A turn is already running in this session", -32603);
        return Promise.resolve();
      }
    }
    this.queue = this.queue
      .then(() => this.handleClient(message, preReserved))
      .catch((error) => this.log(`client message failed: ${error.message}`));
    return this.queue;
  }

  refuse(id, message, code = -32601) {
    this.client({ jsonrpc: "2.0", id, error: { code, message } });
  }

  async handleClient(message, preReserved = undefined) {
    let promoted = false;
    try {
      await this.handleClientInner(message, preReserved, () => {
        promoted = true;
      });
    } finally {
      if (preReserved && !promoted) {
        this.releaseReservation(preReserved.sessionId, preReserved);
      }
    }
  }

  async handleClientInner(message, preReserved, markPromoted) {
    if (message === null || typeof message !== "object" || Array.isArray(message)) return;
    const refuseClient = (reqId, msg, code = -32601) => {
      if (preReserved) {
        this.releaseReservation(preReserved.sessionId, preReserved);
        return this.endPrompt(preReserved.record, {
          jsonrpc: "2.0",
          id: reqId,
          error: { code, message: msg },
        });
      }
      return this.refuse(reqId, msg, code);
    };
    if (
      preReserved &&
      (preReserved.cancelled ||
        this.closing ||
        preReserved.record.finalized ||
        this.reservedTurns.get(preReserved.sessionId) !== preReserved ||
        (this.cancelGen.get(preReserved.sessionId) ?? 0) !== preReserved.cancelGen)
    ) {
      this.releaseReservation(preReserved.sessionId, preReserved);
      if (!preReserved.record.finalized) {
        this.endPrompt(preReserved.record, {
          jsonrpc: "2.0",
          id: preReserved.id,
          result: { stopReason: "cancelled" },
        });
      }
      return;
    }
    const { id, method } = message;
    if (typeof method !== "string") {
      if (this.workerPermissions.has(id)) {
        const entry = this.workerPermissions.get(id);
        this.workerPermissions.delete(id);
        if (entry.agyKey !== undefined && this.agentPermToWorker.get(entry.agyKey) === id) {
          this.agentPermToWorker.delete(entry.agyKey);
        }
        entry.cleanup?.();
        const childOpen = entry.child === undefined || this.subagents.isOpen(entry.child);
        const currentTurn =
          typeof entry.sessionId === "string" ? this.turns.get(entry.sessionId) : undefined;
        const turnValid =
          entry.turn !== undefined &&
          currentTurn === entry.turn &&
          currentTurn.attempt === entry.attempt &&
          !entry.turn.cancelled &&
          !entry.turn.closed;
        if (entry.kind === "elicitation") {
          const parentTurn =
            entry.ownerId !== entry.sessionId ? this.turns.get(entry.ownerId) : undefined;
          const notUncertain =
            entry.turn.uncertain === undefined && parentTurn?.uncertain === undefined;
          const notReopening = !this.hasActiveReopen(entry.ownerId);
          const result =
            message.error === undefined && isObject(message.result) ? message.result : undefined;
          const action = result?.action;
          if (!this.closing && childOpen && turnValid && notUncertain && notReopening) {
            if (action === "decline" || action === "cancel") {
              return this.agent({ jsonrpc: "2.0", id: entry.agyId, result: { action } });
            }
            if (action === "accept") {
              const validated = validateElicitationContent(entry.schema, result.content);
              if (validated !== null) {
                const reply = validated !== undefined ? { action, content: validated } : { action };
                return this.agent({ jsonrpc: "2.0", id: entry.agyId, result: reply });
              }
            }
          }
          return this.agent({
            jsonrpc: "2.0",
            id: entry.agyId,
            result: { action: "cancel" },
          });
        }
        const modeValid = this.planGate.modeGeneration(entry.ownerId) === entry.modeGen;
        const outcome = message.result?.outcome;
        const selectedValid =
          outcome?.outcome === "selected" &&
          typeof outcome.optionId === "string" &&
          entry.offeredOptionIds.has(outcome.optionId);
        if (entry.kind === "facade") {
          const approved =
            !this.closing &&
            childOpen &&
            modeValid &&
            turnValid &&
            selectedValid &&
            entry.allowOptionIds.has(outcome.optionId);
          entry.resolve(
            approved
              ? { allowed: true, confirm: entry.confirm }
              : {
                  allowed: false,
                  reason: `${entry.toolName} was not approved in plan mode.`,
                },
          );
          return;
        }
        // Native agent permission reply: cancel if stale, mode changed, turn
        // ended, child stopped, or selected option was not offered.
        if (this.directNative) {
          return answerDirectNativePermission(this, entry, outcome, {
            childOpen,
            modeValid,
            turnValid,
            currentTurn,
            selectedValid,
          });
        }
        if (!this.closing && childOpen && modeValid && turnValid && selectedValid) {
          return this.agent({ ...message, id: entry.agyId });
        }
        return this.agent({
          jsonrpc: "2.0",
          id: entry.agyId,
          result: { outcome: { outcome: "cancelled" } },
        });
      }
      return;
    }
    if (id === undefined) {
      if (!RUNTIME_NOTIFICATIONS.includes(method)) return this.log(`dropped ${method}`);
      if (this.foreignSession(message.params)) return this.log(`dropped ${method}`);
      return await this.cancel(message);
    }
    if (!RUNTIME_REQUESTS.includes(method) && !(this.directNative && method === "session/close")) {
      return refuseClient(id, `${method} is not available in a Matrix Antigravity session`);
    }
    let runtime;
    try {
      runtime = await this.runtime;
    } catch (error) {
      return refuseClient(id, `cowboy_antigravity_unavailable: ${error.message}`, -32603);
    }
    if (runtime.managed) {
      if (!managedConfigAllowed(method, message.params)) {
        return refuseClient(id, `${method} is not available in a Matrix managed call`, -32602);
      }
      const refusal = this.managedSessionRefusal(method, message.params);
      if (refusal) return refuseClient(id, refusal, -32602);
      if (SESSION_REQUESTS.has(method) && this.managedSession === undefined) {
        this.managedOpening = true;
      }
    }
    const forwarded = structuredClone(message);
    if (
      method === "session/set_mode" ||
      method === "session/set_model" ||
      method === "session/set_config_option"
    ) {
      if (
        this.directNative &&
        (this.closing ||
          this.directNativeModeFile.owner !== forwarded.params?.sessionId ||
          !this.knownSessions.has(forwarded.params?.sessionId))
      )
        return refuseClient(id, "direct_native_session_not_open", -32602);
      this.rememberSession(forwarded.params?.sessionId);
    }
    const requested = this.requestedMode(method, forwarded.params);
    if (requested) {
      if (this.directNative) {
        const sessionId = requested.sessionId;
        if (this.hasActiveModeOps(sessionId))
          return refuseClient(id, "mode_switch_pending", -32602);
        const local = prepareDirectNativeModeSwitch(this, requested, forwarded);
        if (local) {
          this.directNativePermissionMode = BYPASS_PERMISSIONS;
          this.directNativeExplicitMode = false;
          this.invalidateModeFamily(sessionId, "The session's mode changed.", {
            includeElicitations: false,
          });
          const result =
            method === "session/set_config_option"
              ? presentDirectNativeModes(this, {}, { config: true })
              : {};
          this.client({ jsonrpc: "2.0", id, result });
          notifyDirectNativeMode(this, sessionId);
          return;
        }
        if (requested.permissionMode === "plan") this.directNativePermissionMode = "plan";
      }
      requested.op = this.beginModeSwitch(requested.sessionId);
    }
    // Reopening a proxy-owned child subagent session directly is refused:
    // child sessions belong solely to the subagent lifecycle.
    if (
      SESSION_REQUESTS.has(method) &&
      typeof forwarded.params?.sessionId === "string" &&
      this.subagents.owns(forwarded.params.sessionId)
    ) {
      return refuseClient(id, "Subagent sessions cannot be reopened directly", -32602);
    }
    // Reopening a session clears any cached mode so a load/resume omitting
    // `modes` cannot retain an earlier unrestricted mode.
    let modeOp;
    if (this.directNative && SESSION_REQUESTS.has(method)) {
      const owner = this.directNativeModeFile.owner;
      const changingOwner = method === "session/new" || owner !== forwarded.params?.sessionId;
      if (
        this.closing ||
        [...this.pending.values()].some(
          (record) => SESSION_REQUESTS.has(record.method) || record.method === "session/close",
        ) ||
        this.hasActiveModeOps(owner)
      )
        return refuseClient(id, "direct_native_session_operation_pending", -32602);
      if (changingOwner && this.directNativePinned)
        return refuseClient(id, "direct_native_background_active", -32602);
      if (changingOwner && this.directNativeLastActivity !== undefined)
        releaseDirectNativeActivity(this, this.directNativeLastActivity.sessionId);
      if (
        method === "session/new" ||
        this.directNativeModeFile.owner !== forwarded.params?.sessionId
      ) {
        resetDirectNativeMode(this);
        this.calls.clear();
      }
      beginDirectNativeSessionOpen(this, method, forwarded.params?.sessionId);
    }
    if (SESSION_REQUESTS.has(method) && typeof forwarded.params?.sessionId === "string") {
      modeOp = this.beginModeReopen(forwarded.params.sessionId);
    }
    // The reply is handled with this runtime, without awaiting it again.
    const record = { method, runtime, mode: requested, modeOp, params: forwarded.params };
    if (method === "session/cancel") {
      return await this.cancel(forwarded);
    }
    if (method === "session/close" && typeof forwarded.params?.sessionId === "string") {
      if (this.directNative) {
        if (
          this.directNativeModeFile.owner !== forwarded.params.sessionId ||
          [...this.pending.values()].some((record) => SESSION_REQUESTS.has(record.method))
        ) {
          return refuseClient(id, "direct_native_session_not_open", -32602);
        }
        record.directNativeClosingOwner = forwarded.params.sessionId;
        this.modes.delete(forwarded.params.sessionId);
        this.directNativePermissionMode = "plan";
        this.directNativeModeFile.owner = undefined;
        syncDirectNativeMode(this);
        this.invalidateModeFamily(forwarded.params.sessionId, "The session is closing.");
      }
      await this.subagents.killAll(forwarded.params.sessionId).catch(() => {});
    }
    if (method === "initialize") {
      this.compaction.initialize(forwarded.params);
      if (!this.directNative) this.subagents.initialize(forwarded.params);
      this.notices = Boolean(forwarded.params?.clientCapabilities?.session?.notices);
      this.hostSupportsCleanRecycle =
        forwarded.params?.clientCapabilities?._meta?.[CLEAN_RECYCLE_CAPABILITY_KEY]?.v === 1 ||
        forwarded.params?._meta?.[CLEAN_RECYCLE_CAPABILITY_KEY]?.v === 1;
      // Form elicitation lets `agy` present `ask_question` as a live ACP form
      // inside the turn instead of falling back to chat mode (which leaves a
      // pending question after EndTurn and refuses subsequent image prompts).
      // Managed calls never ask the owner; URL elicitation is never advertised.
      this.elicitationForm =
        runtime.managed !== true && supportsFormElicitation(forwarded.params?.clientCapabilities);
      // `agy` must never delegate file or terminal work to the worker: the
      // worker runs on the runtime Machine, not on the session's target.
      forwarded.params = { ...(forwarded.params ?? {}) };
      if (
        forwarded.params._meta &&
        typeof forwarded.params._meta === "object" &&
        !Array.isArray(forwarded.params._meta) &&
        Object.hasOwn(forwarded.params._meta, CLEAN_RECYCLE_CAPABILITY_KEY)
      ) {
        const nextMeta = { ...forwarded.params._meta };
        delete nextMeta[CLEAN_RECYCLE_CAPABILITY_KEY];
        if (Object.keys(nextMeta).length === 0) delete forwarded.params._meta;
        else forwarded.params._meta = nextMeta;
      }
      forwarded.params.clientCapabilities = {
        fs: { readTextFile: false, writeTextFile: false },
        terminal: false,
        ...(this.elicitationForm ? { elicitation: { form: {} } } : {}),
      };
    } else if (SESSION_REQUESTS.has(method)) {
      const params = forwarded.params ?? {};
      this.inflightNonPromptRpcs += 1;
      try {
        if (typeof params.cwd !== "string") throw new Error("session cwd is required");
        if (
          method !== "session/new" &&
          (typeof params.sessionId !== "string" || params.sessionId.length === 0)
        ) {
          throw new Error("session sessionId is required");
        }
        const targetCwd = runtime.sessionCwd(params.cwd);
        const agentCwd =
          typeof runtime.agentCwd === "function"
            ? runtime.agentCwd(targetCwd)
            : (runtime.checkMirror(targetCwd), targetCwd);
        params.cwd = agentCwd;
        record.cwd = agentCwd;
        record.session = params.sessionId;
        if (this.directNative) {
          // agy's native tools already run here. Do not replace its cwd with
          // an empty mirror or inject Cowboy's remote file/process facade.
          const projection = await runtime.projection?.(targetCwd);
          record.projection = projection;
          this.skills = runtime.skills ?? [];
          runtime.prepareSession?.(params, projection);
          params.mcpServers ??= [];
        } else {
          const projection = await runtime.projection(targetCwd);
          record.projection = projection;
          this.skills = runtime.skills ?? [];
          record.channel = runtime.newChannel();
          delete params.additionalDirectories;
          params.mcpServers = [runtime.mcpServer(record.channel)];
          // agy 1.5.26+ loads client MCP tools lazily through `call_mcp_tool`,
          // which the PreToolUse gate refuses; keep the facade's exact names.
          params._meta = {
            antigravity: { systemPrompt: { append: projection }, forceAllToolsEager: true },
          };
        }
        forwarded.params = params;
      } catch (error) {
        if (record.channel) runtime.unbindChannel?.(record.channel);
        if (SESSION_REQUESTS.has(method) && this.managedSession === undefined) {
          this.managedOpening = false;
        }
        if (modeOp !== undefined) {
          this.finishModeReopen(forwarded.params?.sessionId, modeOp);
        }
        return refuseClient(id, `cowboy_antigravity_unavailable: ${error.message}`, -32603);
      } finally {
        this.inflightNonPromptRpcs -= 1;
      }
      if (method !== "session/new") {
        if (this.closing) {
          if (record.channel) runtime.unbindChannel?.(record.channel);
          if (modeOp !== undefined) this.finishModeReopen(params.sessionId, modeOp);
          return refuseClient(id, "Antigravity proxy is shutting down", -32603);
        }
        this.dispatchOrQueueSessionReopen(params.sessionId, id, record, forwarded);
        return;
      }
    } else if (method === "session/prompt") {
      // Every queued session/prompt MUST carry its original synchronous reservation.
      if (!preReserved) {
        return refuseClient(id, "A turn is already running in this session", -32603);
      }
      if (
        preReserved.cancelled ||
        this.closing ||
        preReserved.record.finalized ||
        this.reservedTurns.get(preReserved.sessionId) !== preReserved ||
        (this.cancelGen.get(preReserved.sessionId) ?? 0) !== preReserved.cancelGen
      ) {
        this.releaseReservation(preReserved.sessionId, preReserved);
        if (!preReserved.record.finalized) {
          this.endPrompt(preReserved.record, {
            jsonrpc: "2.0",
            id,
            result: { stopReason: "cancelled" },
          });
        }
        return;
      }
      const sessionId = preReserved.sessionId;
      if (this.staleModelCatalog) {
        this.releaseReservation(sessionId, preReserved);
        if (!preReserved.record.finalized) {
          const recycleNow = this.canRecycleWorker(preReserved.record);
          this.endPrompt(
            preReserved.record,
            this.staleCatalogErrorReply(id, { recycleWorker: recycleNow }),
          );
          if (recycleNow) this.requestRecycle();
        }
        return;
      }
      // Copy and strip private attemptNonce synchronously before any await or `agy` send.
      let attemptNonce = preReserved.attemptNonce;
      if (
        forwarded.params?._meta &&
        typeof forwarded.params._meta === "object" &&
        !Array.isArray(forwarded.params._meta) &&
        Object.hasOwn(forwarded.params._meta, ATTEMPT_NONCE_KEY)
      ) {
        if (
          attemptNonce === undefined &&
          typeof forwarded.params._meta[ATTEMPT_NONCE_KEY] === "string"
        ) {
          attemptNonce = forwarded.params._meta[ATTEMPT_NONCE_KEY];
        }
        delete forwarded.params._meta[ATTEMPT_NONCE_KEY];
        if (Object.keys(forwarded.params._meta).length === 0) {
          delete forwarded.params._meta;
        }
      }
      const promptRecord = Object.assign(preReserved.record, record);
      let stagedSeal = undefined;
      if (runtime.managed) {
        const admitted = managedPrompt(forwarded.params);
        if (admitted.error) return refuseClient(id, admitted.error, -32602);
        forwarded.params = admitted.params;
        const refusal = admitted.schema && schemaRefusal(admitted.schema);
        if (refusal) return refuseClient(id, `A managed Antigravity round's ${refusal}`, -32602);
        stagedSeal = Boolean(admitted.schema);
        if (admitted.schema) {
          promptRecord.schema = admitted.schema;
          forwarded.params.prompt = [...forwarded.params.prompt, contractBlock(admitted.schema)];
        }
      } else if (hasManagedRound(forwarded.params)) {
        return refuseClient(id, "This Antigravity session is not a Matrix managed call", -32602);
      }
      promptRecord.sessionId = sessionId;
      const prompt = forwarded.params?.prompt;
      const stagedCompaction = this.compaction.begin(prompt);
      const reserved = preReserved;
      reserved.compacting = Boolean(stagedCompaction);
      reserved.structured = Boolean(promptRecord.schema);
      const cancelPromise = preReserved.cancelPromise;
      try {
        const text = promptText(prompt);
        let stagedPrompt = forwarded.params.prompt;
        // Native `/compact` must never be rewritten by skill expansion or memory recall.
        if (!runtime.managed && !stagedCompaction) {
          stagedPrompt = expandSkillCommand(
            prompt,
            this.skills,
            this.agyCommands,
            this.directNative ? { readTool: "read_file" } : undefined,
          );
        }
        // Track shared-log overlap from the moment the evidence cursor is taken
        // through promotion so another turn that logs and finishes during memory
        // recall or capability sync still latches `attemptConcurrent` (R4-#10).
        reserved.cursorTaken = true;
        if (this.hasOtherActiveTurns(sessionId)) reserved.attemptConcurrent = true;
        const cursor = await Promise.race([
          runtime.evidence.mark(),
          cancelPromise.then(() => undefined),
        ]);
        if (this.hasOtherActiveTurns(sessionId)) reserved.attemptConcurrent = true;
        if (reserved.cancelled || this.closing || promptRecord.finalized) {
          this.releaseReservation(sessionId, reserved);
          if (!promptRecord.finalized) {
            this.endPrompt(promptRecord, {
              jsonrpc: "2.0",
              id,
              result: { stopReason: "cancelled" },
            });
          }
          return;
        }
        let memoryContext;
        if (runtime.memory && !stagedCompaction) {
          memoryContext = await Promise.race([
            recall(runtime.memory, text),
            cancelPromise.then(() => undefined),
          ]);
        }
        // Startup `cowboy mcp initialize` runs before Controller reconciles a
        // new or reloaded session's call gateway. Refresh live capabilities
        // WHILE retaining the reservation so Stop or a newly-latched catalog
        // miss settles the prompt cleanly before native dispatch (R4-#9).
        if (
          !reserved.cancelled &&
          !this.closing &&
          !promptRecord.finalized &&
          (runtime.facade.extensions?.needsCapabilitySync?.() ||
            runtime.facade.extensions?.needsWorkflowCapabilityRefresh?.())
        ) {
          const changed = await Promise.race([
            runtime.facade.syncCapabilities(),
            cancelPromise.then(() => false),
          ]);
          if (changed && !reserved.cancelled && !this.closing && !promptRecord.finalized) {
            await Promise.race([new Promise((resolve) => setTimeout(resolve, 25)), cancelPromise]);
          }
        }
        // Single uninterrupted synchronous promotion block: zero shared state
        // mutation occurred before this check, and zero awaits occur after it.
        if (
          reserved.cancelled ||
          this.closing ||
          promptRecord.finalized ||
          this.reservedTurns.get(sessionId) !== reserved ||
          (this.cancelGen.get(sessionId) ?? 0) !== reserved.cancelGen
        ) {
          this.releaseReservation(sessionId, reserved);
          if (!promptRecord.finalized) {
            this.endPrompt(promptRecord, {
              jsonrpc: "2.0",
              id,
              result: { stopReason: "cancelled" },
            });
          }
          return;
        }
        if (this.staleModelCatalog) {
          this.releaseReservation(sessionId, reserved);
          if (!promptRecord.finalized) {
            const recycleNow = this.canRecycleWorker(promptRecord);
            this.endPrompt(
              promptRecord,
              this.staleCatalogErrorReply(id, { recycleWorker: recycleNow }),
            );
            if (recycleNow) this.requestRecycle();
          }
          return;
        }
        markPromoted();
        this.releaseReservation(sessionId, reserved);
        promptRecord.cursor = cursor;
        promptRecord.compaction = stagedCompaction;
        if (stagedSeal === true) this.sealed.add(sessionId);
        else if (stagedSeal === false) this.sealed.delete(sessionId);
        if (memoryContext) {
          stagedPrompt = [
            { type: "text", text: memoryBlock(memoryContext) },
            ...(Array.isArray(stagedPrompt) ? stagedPrompt : []),
          ];
        }
        this.compacting.delete(sessionId);
        const restated =
          promptRecord.compaction || !Array.isArray(prompt)
            ? undefined
            : this.compaction.take(sessionId, prompt);
        if (restated !== undefined) {
          promptRecord.restated = true;
          stagedPrompt = [{ type: "text", text: restated }, ...stagedPrompt];
        }
        forwarded.params.prompt = stagedPrompt;
        this.rememberSession(sessionId);
        this.resetReplayRecoveryBudget(sessionId);
        const overlapAtStart = reserved.attemptConcurrent || this.hasOtherActiveTurns(sessionId);
        const workflowTurn = runtime.workflowAgentPolicy
          ? parseWorkflowTurnHeader(text)
          : undefined;
        this.turns.set(sessionId, {
          id,
          activeAgyId: id,
          attempt: Symbol("attempt"),
          attemptNonce,
          workflowTurn,
          attemptConcurrent: overlapAtStart,
          compacting: Boolean(promptRecord.compaction),
          wrapUp: reserved.wrapUp,
          attemptCleanup: null,
          uncertain: undefined,
          violation: undefined,
          tools: new Map(),
          prompt: text,
          said: "",
          evidence: [],
          bytes: 0,
          recorded: new Set(),
          cacheDiag: {
            usageUpdates: 0,
            startContextUsed: null,
            endContextUsed: null,
            contextSize: null,
          },
          attemptBackends: [],
          attemptStepTimings: [],
          attemptUsage: [],
          stepAutoRetries: 0,
          unanswered: undefined,
          emptyReplyRetries: 0,
          stepAutoRetryCancelled: false,
          gapTerminalFailure: undefined,
          gapSupersededFailure: false,
          gapCatalogMisses: [],
          gapObservedStepFailures: [],
          structured: promptRecord.schema
            ? {
                schema: promptRecord.schema,
                reply: "",
                messageId: undefined,
                retired: new Set(),
                invalid: undefined,
                closed: false,
                corrections: 0,
                final: undefined,
              }
            : undefined,
        });
        this.noteConcurrentTurn(sessionId);
        runtime.facade.beginTurn(sessionId, {
          wrapUp: reserved.wrapUp,
          turnNonce: attemptNonce,
          workflowTurn,
        });
        if (promptRecord.compaction) {
          const started = this.compaction.update(sessionId, promptRecord.compaction, "in_progress");
          if (started) {
            this.compacting.add(sessionId);
            this.client(started);
          }
        }
        this.pending.set(id, promptRecord);
        this.agent(forwarded);
        return;
      } catch (error) {
        this.releaseReservation(sessionId, reserved);
        this.endPrompt(promptRecord, {
          jsonrpc: "2.0",
          id,
          error: {
            code: -32603,
            message: `cowboy_antigravity_prompt_failed: ${error?.message ?? String(error)}`,
          },
        });
        return;
      } finally {
        this.releaseReservation(sessionId, reserved);
      }
    }
    this.pending.set(id, record);
    this.agent(forwarded);
  }

  startAttemptCleanup(sessionId, turn, { cancelled = false, errored = false } = {}) {
    if (!turn) return Promise.resolve();
    turn.closed = true;
    this.retirePermissions({
      sessionId,
      turn,
      reason: cancelled ? "The turn was cancelled." : "The turn ended.",
    });
    const unresolved = this.planGate.clearTurn(sessionId, turn);
    if (unresolved.length) {
      turn.taintedToolCallIds ??= new Set();
      for (const id of unresolved) turn.taintedToolCallIds.add(id);
    }
    this.clearResults(sessionId, turn);
    if (turn.attemptCleanup) return turn.attemptCleanup;
    // Synchronously initiate facade cleanup when runtime is already ready so admission fences at once.
    if (this.readyRuntime) {
      turn.attemptCleanup = Promise.resolve(
        this.readyRuntime.facade.endTurn(sessionId, { cancelled, errored }),
      );
    } else {
      turn.attemptCleanup = (async () => {
        const runtime = this.readyRuntime ?? (await this.runtime);
        await runtime.facade.endTurn(sessionId, { cancelled, errored });
      })();
    }
    return turn.attemptCleanup;
  }

  async confirmCancel({ id, params }) {
    const sessionId = params?.sessionId;
    const turn = this.turns.get(sessionId);
    let outcome = "not_delivered";
    if (this.agentDelivery && !this.closing && !this.foreignSession(params)) {
      if (turn?.cancelDelivery) {
        outcome = await turn.cancelDelivery;
      } else if (turn && !turn.cancelled && !turn.closed) {
        const notification = { jsonrpc: "2.0", method: "session/cancel", params: { sessionId } };
        const cancellation = this.cancel(notification, (frame) => {
          turn.cancelDelivery = this.agentDelivery(frame);
        });
        cancellation.catch((error) => this.log(`client cancel failed: ${error.message}`));
        outcome = await (turn.cancelDelivery ?? "unknown");
      } else if (this.reservedTurns.has(sessionId)) {
        // Fence a local reservation before it can reach the vendor.
        await this.cancel({ jsonrpc: "2.0", method: "session/cancel", params: { sessionId } });
      }
    }
    // Even when a cancellation cannot be delivered (for example, a closed
    // turn or unavailable writer), its outstanding steering RPC must settle.
    this.finishPendingSteer(turn, "promptRequired");
    this.client({ jsonrpc: "2.0", id, result: { outcome } });
  }

  async cancel(message, send = this.agent) {
    const sessionId = message.params?.sessionId;
    // A prompt whose reply is still settling has left `turns`; its Stop is
    // latched on the record so the settled reply cannot claim a local
    // rejection.
    for (const record of this.settling.values()) {
      if (record.sessionId === sessionId) record.cancelled = true;
    }
    if (typeof sessionId === "string") {
      this.bumpCancelGen(sessionId);
      const reserved = this.reservedTurns.get(sessionId);
      if (reserved) {
        reserved.cancelled = true;
        reserved.cancelResolve?.();
        this.releaseReservation(sessionId, reserved);
        this.abortStepRetryWaiters(sessionId);
        this.retirePermissions({ sessionId, reason: "The turn was cancelled." });
        if (!reserved.record.finalized) {
          this.endPrompt(reserved.record, {
            jsonrpc: "2.0",
            id: reserved.id,
            result: { stopReason: "cancelled" },
          });
        }
        if (message.id !== undefined) {
          this.client({ jsonrpc: "2.0", id: message.id, result: {} });
        }
        return;
      }
      const turn = this.turns.get(sessionId);
      if (turn) {
        // Latch synchronously before any await so `proxy.correct()`, step
        // recovery retries, hints, and pending permissions fence immediately.
        turn.cancelled = true;
        turn.closed = true;
        this.finishPendingSteer(turn, "promptRequired");
        if (turn.wrapUp) turn.wrapUp.pending = false;
        this.subagents.cancelled(sessionId);
        this.abortStepRetryWaiters(sessionId);
        this.retirePermissions({ sessionId, reason: "The turn was cancelled." });
        this.planGate.clearTurn(sessionId, turn);
        this.clearResults(sessionId, turn);
        const cleanup = this.startAttemptCleanup(sessionId, turn, { cancelled: true });
        const children = this.subagents.owns(sessionId)
          ? Promise.resolve()
          : this.subagents.cancelChildren(sessionId);
        // Forward native `session/cancel` to `agy` IMMEDIATELY (both root and child),
        // without waiting behind facade/extension cleanup!
        if (message.id !== undefined) {
          this.pending.set(message.id, {
            method: "session/cancel",
            runtime: this.readyRuntime,
            params: message.params,
          });
        }
        send(message);
        this.subagents.nativeCancelled(sessionId);
        await Promise.all([cleanup, children]);
        return;
      }
      this.subagents.cancelled(sessionId);
      this.abortStepRetryWaiters(sessionId);
      this.retirePermissions({ sessionId, reason: "The turn was cancelled." });
    }
    if (message.id !== undefined) {
      this.pending.set(message.id, {
        method: "session/cancel",
        runtime: this.readyRuntime,
        params: message.params,
      });
    }
    send(message);
    // From here `agy` has the cancel: a child it does not answer ends the unit.
    this.subagents.nativeCancelled(message.params?.sessionId);
  }

  /**
   * Detection behind the gate (design "Account controls", step 5): an ACP
   * tool call outside the allow-list that was reported running (an
   * `in_progress` update after its announcement) or `completed` means a
   * built-in tool ran. A call the hook denied is not one. The turn is
   * cancelled and ends with a policy-violation error; the Controller stops
   * the account.
   */
  observe(params) {
    const sessionId = params?.sessionId;
    const update = params?.update;
    const turn = this.turns.get(sessionId);
    if (!turn || !["tool_call", "tool_call_update"].includes(update?.sessionUpdate)) return;
    const id = update.toolCallId;
    const replayMap = this.staleReplayTools.get(turn);
    const provenance = this.directNative
      ? directNativeToolProvenance(update, turn.tools.get(id) ?? replayMap?.get(id))
      : undefined;
    // A fresh live announcement or named update claims ownership of the call ID
    // and clears any stale-replay provenance (R14-M3).
    if (
      typeof id === "string" &&
      (update.sessionUpdate === "tool_call" || typeof update.name === "string")
    ) {
      replayMap?.delete(id);
    }
    if (typeof update.name === "string" && typeof id === "string") {
      if (turn.tools.size < MAX_TOOL_CALLS || turn.tools.has(id)) {
        turn.tools.set(id, this.directNative ? provenance : update.name);
      }
    } else if (this.directNative && typeof id === "string") {
      if (update.sessionUpdate === "tool_call") {
        // A fresh but nameless announcement cannot reuse the prior call's
        // identity/input, even if agy reuses its toolCallId.
        turn.tools.delete(id);
      } else if (Object.hasOwn(update, "rawInput") || Object.hasOwn(update, "args")) {
        if (turn.tools.has(id)) turn.tools.set(id, provenance);
        else if (replayMap?.has(id)) replayMap.set(id, provenance);
      }
    }
    const replayName =
      typeof id === "string" &&
      update.sessionUpdate === "tool_call_update" &&
      typeof update.name !== "string" &&
      !turn.tools.has(id)
        ? replayMap?.get(id)
        : undefined;
    if (replayName !== undefined && TERMINAL.has(update.status)) {
      replayMap?.delete(id);
    }
    const name = this.directNative
      ? provenance.name
      : typeof update.name === "string"
        ? update.name
        : (turn.tools.get(id) ?? replayName);
    if (!EXECUTED.has(update.status)) return;
    // `agy` announces every call as an `in_progress` `tool_call` before its
    // `PreToolUse` hook decides; a denied call then fails without running
    // (in_progress -> failed). Only a later `in_progress` update or a
    // completion proves that a tool ran.
    if (update.sessionUpdate === "tool_call" && update.status === "in_progress") return;
    // A tool that ran must be attributable to a facade tool. One without a
    // name, with an unknown call ID or past the per-turn name bound cannot
    // be, so it is a violation like a named built-in.
    if (this.allows(name, sessionId, provenance?.rawInput)) return;
    this.recordViolation(sessionId, turn, name);
  }

  /**
   * Track whether the turn still owes its owner a reply: the model thought or
   * called a tool, and no visible text followed its last tool call. A blank
   * chunk (Gemini can end a step on a lone newline) is not a reply. Reads the
   * presented update, so status lines and hidden plan calls do not count.
   */
  observeReplyText(params) {
    const turn = this.turns.get(params?.sessionId);
    const update = params?.update;
    if (!turn || !update) return;
    if (update.sessionUpdate === "tool_call") {
      turn.unanswered = true;
    } else if (update.sessionUpdate === "agent_thought_chunk") {
      turn.unanswered ??= true;
    } else if (
      update.sessionUpdate === "agent_message_chunk" &&
      (update.content?.type !== "text" || String(update.content.text ?? "").trim() !== "")
    ) {
      turn.unanswered = false;
    }
  }

  /**
   * Track `agy`'s own terminal warning notices on a turn (`⚠ <error>`),
   * clearing the latch if the model later emits prose or a tool call. Used to
   * attribute a log-level terminal step failure to this exact session when
   * subagents share the `agy` process log.
   */
  observeStatusNotice(params) {
    const turn = this.turns.get(params?.sessionId);
    if (!turn) return;
    const update = params?.update;
    if (update?.sessionUpdate === "tool_call" || update?.sessionUpdate === "tool_call_update") {
      turn.terminalNotice = undefined;
      return;
    }
    if (update?.sessionUpdate !== "agent_message_chunk") return;
    const warning = parseAgyWarningEnvelope(update);
    if (warning) {
      if (warning.unparseable) {
        turn.terminalNotice = UNPARSEABLE_AGY_WARNING;
      } else {
        const notice = agyNotice(update);
        if (!notice || !isRetryAgyNotice(notice)) {
          turn.terminalNotice = warning.status;
        }
      }
      return;
    }
    if (
      update.content?.type === "text" &&
      typeof update.content.text === "string" &&
      update.content.text.trim().length > 0
    ) {
      turn.terminalNotice = undefined;
    }
  }

  /**
   * Carry the account plan on every `usage_update`, the reading the worker
   * already relays as the session's usage, under Cowboy's own `_meta`
   * namespace. Anything `agy` itself put there is dropped first. `message`
   * has already lost its raw tier (`stripTier`).
   */
  recordUsageDiagnostics(sessionId, update) {
    if (update?.sessionUpdate !== "usage_update") return;
    const turn = this.turns.get(sessionId);
    if (!turn || turn.child || this.compacting.has(sessionId) || !turn.cacheDiag) return;
    turn.cacheDiag.usageUpdates += 1;
    if (Number.isSafeInteger(update.used) && update.used >= 0) {
      if (turn.cacheDiag.startContextUsed === null) {
        turn.cacheDiag.startContextUsed = update.used;
      }
      turn.cacheDiag.endContextUsed = update.used;
    }
    if (Number.isSafeInteger(update.size) && update.size >= 0) {
      turn.cacheDiag.contextSize = update.size;
    }
  }

  annotateUsage(message) {
    const update = message.params?.update;
    if (update?.sessionUpdate !== "usage_update") return message;
    const meta = update._meta;
    const hasOwn = isObject(meta);
    if (this.plan === undefined && !(hasOwn && Object.hasOwn(meta, "cowboy"))) return message;
    const next = hasOwn ? { ...meta } : {};
    delete next.cowboy;
    // `sanitizer` tells the Controller this proxy rebuilt `_meta.cowboy`;
    // it ignores a plan without it, which an earlier proxy forwarded verbatim.
    if (this.plan !== undefined) next.cowboy = { sanitizer: 1, account_plan: { ...this.plan } };
    const { _meta: _old, ...rest } = update;
    const annotated = Object.keys(next).length === 0 ? rest : { ...rest, _meta: next };
    return { ...message, params: { ...message.params, update: annotated } };
  }

  /**
   * The turn's evidence for memory: the agent's words and each finished
   * tool once. Only an owner turn collects (nothing replayed by a load or
   * arriving after the turn), and a turn that ran a forbidden built-in
   * delivers nothing (`settleMemory`).
   */
  remember(params) {
    if (!this.memory?.observe) return;
    const turn = this.turns.get(params?.sessionId);
    // A subagent's words are its report, not the owner's conversation.
    if (!turn || turn.child) return;
    const update = params.update;
    const observation = updateObservation(update);
    if (!observation) return;
    if (observation[0] === "assistant") {
      if (turn.said.length < EVIDENCE_LIMITS.turn) turn.said += observation[1];
      return;
    }
    const id = update?.toolCallId;
    if (typeof id === "string") {
      if (turn.recorded.has(id) || turn.recorded.size >= MAX_TOOL_CALLS) return;
      turn.recorded.add(id);
    }
    const text = observation[1].slice(0, EVIDENCE_LIMITS.event);
    if (turn.evidence.length >= 200 || turn.bytes + text.length > EVIDENCE_LIMITS.turn) return;
    turn.bytes += text.length;
    turn.evidence.push([observation[0], text]);
  }

  /** Deliver a finished turn's evidence, unless the turn broke the gate. */
  async settleMemory(turn) {
    if (!this.memory || !turn) return;
    if (turn.violation !== undefined) return;
    if (turn.prompt?.trim() && !turn.prompt.trimStart().startsWith("/")) {
      this.memory.add("user", turn.prompt);
    }
    for (const observation of turn.evidence) this.memory.add(...observation);
    if (turn.said) this.memory.add("assistant", turn.said);
    await this.memory.finish();
  }

  /** A facade call's effect became unknown: end that session's turn. */
  uncertain(sessionId, method) {
    // A subagent's unknown effect ends its parent's turn too.
    this.subagents.uncertain(sessionId, method);
    this.abortStepRetryWaiters(sessionId);
    const turn = this.turns.get(sessionId);
    if (!turn) return;
    turn.uncertain ??= method;
    this.retirePermissions({
      ...(this.subagents.owns(sessionId) ? { sessionId } : { ownerId: sessionId }),
      reason: "The turn was fenced after an uncertain effect.",
    });
    this.agent({ jsonrpc: "2.0", method: "session/cancel", params: { sessionId } });
  }

  /** A subagent's effect was just lost: fence its turn's family at once. */
  lost(sessionId, method) {
    this.subagents.lost(sessionId, method);
  }

  /**
   * `agy` is gone and this proxy ended it: every parent prompt still open is
   * answered with what is already known (a latched violation, a child's
   * refusal, a lost effect, else an unproven outcome), so the Controller still
   * receives the account's signal. Another exit changes nothing.
   */
  hasOpenPrompts() {
    if (this.settling.size > 0 || this.reservedTurns.size > 0 || this.subagents.hasAnyLive()) {
      return true;
    }
    for (const record of this.pending.values()) {
      if (record.method === "session/prompt" && !record.internal && !record.finalized) {
        return true;
      }
    }
    return false;
  }

  settleExit({ force = false } = {}) {
    this.beginShutdown();
    if (this.killed === undefined && !force) return;
    const steerExitText = this.killed ?? "Antigravity ended before confirming steering delivery.";
    for (const turn of this.turns.values()) this.failPendingSteer(turn, steerExitText);
    // Rows first: the worker must see every child end before the parent does.
    this.subagents.exited();
    const open = [
      ...[...this.pending].filter(
        ([, record]) => record.method === "session/prompt" && !record.internal,
      ),
      ...this.settling,
    ];
    for (const [id, record] of open) {
      this.pending.delete(id);
      // An unconfirmed steer is only a shadow of the still-pending owner.
      if (record.finalized || record.steerFrom !== undefined) continue;
      record.finalized = true;
      const replyId = record.replyId ?? id;
      this.settling.delete(replyId);
      const turn = this.turns.get(record.sessionId);
      const baseBackend = turn?.pendingRetrySettled?.settled ?? {
        class: "ok",
        successes: 0,
        barrier: false,
        prompts: 0,
        dispatches: 0,
        transient: 0,
        refusals: [],
      };
      const mergedBase = attempts(turn, baseBackend);
      const backend = turn?.childBackends?.length ? withChildren(turn, mergedBase) : mergedBase;
      const cowboy = { antigravity_backend: backend };
      if (turn?.pendingRetrySettled) {
        // Exited during backoff before dispatching the next attempt: publish whole-turn
        // usage only when every settled attempt reported consistent usage; otherwise
        // preserve all known valid reports under `partial_turn_usage`.
        const allUsage = [...(turn.attemptUsage ?? []), turn.pendingRetrySettled.usage];
        const exitUsage = totalUsage(allUsage);
        if (exitUsage !== undefined) {
          cowboy.turn_usage = exitUsage;
        } else {
          const partialUsage = totalUsage(allUsage.filter(consistentUsage));
          if (partialUsage !== undefined) cowboy.partial_turn_usage = partialUsage;
        }
      } else if (turn?.attemptUsage?.length) {
        // An attempt was in flight when `agy` exited without reporting its
        // usage: publish earlier valid attempts as a separate subtotal, never as
        // whole-turn `turn_usage`.
        const partialUsage = totalUsage(turn.attemptUsage.filter(consistentUsage));
        if (partialUsage !== undefined) cowboy.partial_turn_usage = partialUsage;
      }
      if (turn?.uncertain !== undefined) cowboy.uncertain_effect = turn.uncertain;
      else if (this.facade?.hasOpenCommands?.(record.sessionId)) {
        cowboy.uncertain_effect = "process/terminate";
      }
      const violation = turn?.violation;
      if (violation !== undefined) cowboy.policy_violation = violation;
      const explicitRefusal = backend.class !== "ok" && backend.class !== "unknown_refusal";
      const text =
        violation !== undefined
          ? TURN_ERROR_TEXT.violation
          : explicitRefusal
            ? (TURN_ERROR_TEXT[backend.class] ?? TURN_ERROR_TEXT.unknown_refusal)
            : (this.killed ?? "Antigravity ended before finishing the turn.");
      this.client({
        jsonrpc: "2.0",
        id: replyId,
        error: {
          code: TURN_ERROR_CODE,
          message:
            violation !== undefined
              ? `${VIOLATION_PREFIX}${violation}`
              : explicitRefusal
                ? `${REFUSAL_PREFIX}${backend.class}`
                : "antigravity_turn_error",
          data: { message: text, cowboy },
        },
      });
    }
  }

  async fromAgent(message, replayOptions = undefined) {
    if (message === null || typeof message !== "object" || Array.isArray(message)) return;
    const { id, method } = message;
    if (this.directNative && method === "session/request_permission" && id !== undefined) {
      if (!claimDirectNativePermission(this, id)) return;
      if (this.subagents.holds(message.params?.sessionId)) {
        return this.rejectPermission(id, message, "direct_native_permission_refused");
      }
    }
    // Detect duplicate live native request IDs BEFORE buffering or method
    // dispatch so neither an unsupported method nor a buffered child request
    // can leave an earlier live worker prompt answerable on the same ID.
    if (typeof method === "string" && id !== undefined) {
      const agyKey = JSON.stringify(id);
      if (this.agentPermToWorker.has(agyKey)) {
        const existingWorkerId = this.agentPermToWorker.get(agyKey);
        const existing = this.workerPermissions.get(existingWorkerId);
        const sameKind =
          (existing?.kind === "agent" && method === "session/request_permission") ||
          (existing?.kind === "elicitation" && method === "elicitation/create");
        if (sameKind) {
          this.retirePermission(existingWorkerId, {
            reason: "Duplicate native request ID.",
            notifyWorker: true,
            replyAgent: true,
          });
        } else {
          this.retirePermission(existingWorkerId, {
            reason: "Duplicate native request ID.",
            notifyWorker: true,
            replyAgent: false,
          });
          this.agent({
            jsonrpc: "2.0",
            id,
            error: { code: -32600, message: "Duplicate native request ID" },
          });
        }
        this.log("rejected request: duplicate live native request ID");
        return;
      }
      const heldCollision = this.subagents.takeHeldRequest(agyKey);
      if (heldCollision !== undefined) {
        if (
          heldCollision.method === "session/request_permission" &&
          method === "session/request_permission"
        ) {
          this.agent({
            jsonrpc: "2.0",
            id,
            result: { outcome: { outcome: "cancelled" } },
          });
        } else {
          this.agent({
            jsonrpc: "2.0",
            id,
            error: { code: -32600, message: "Duplicate native request ID" },
          });
        }
        this.log("rejected request: duplicate buffered native request ID");
        return;
      }
      // Pre-turn form elicitations on an opening/unannounced session must
      // never be buffered in `subagents.hold` (where a waiting `session/new`
      // could stall or an abandoned/full buffer could drop the reply).
      if (method === "elicitation/create" && this.subagents.holds(message.params?.sessionId)) {
        return this.cancelElicitation(id, "cancelled elicitation: session still opening");
      }
    }
    // A subagent's session the worker has not been told about yet: nothing of
    // it reaches the worker (it would read as the parent's) until it is.
    if (typeof method === "string" && this.subagents.holds(message.params?.sessionId)) {
      return this.subagents.hold(message);
    }
    if (typeof method === "string") {
      if (id === undefined) {
        if (method === "$/cancel_request" || method === "$/cancelRequest") {
          const reqId = message.params?.requestId;
          if (reqId !== undefined) {
            const agyKey = JSON.stringify(reqId);
            this.subagents.takeHeldRequest(agyKey);
            const workerId = this.agentPermToWorker.get(agyKey);
            if (workerId !== undefined) {
              const entry = this.workerPermissions.get(workerId);
              const isElicitation = entry?.kind === "elicitation";
              this.retirePermission(workerId, {
                reason: isElicitation
                  ? "Antigravity cancelled the elicitation request."
                  : "Antigravity cancelled the permission request.",
                notifyWorker: true,
                replyAgent: isElicitation,
              });
            }
          }
          return;
        }
        if (method === "session/update") {
          // A managed child hears only its own session.
          if (this.managed !== false && this.foreignSession(message.params)) {
            return this.log("dropped a session/update for another session");
          }
          const update = message.params?.update;
          if (
            update?.sessionUpdate === "config_option_update" &&
            this.subagents.configUpdateIgnored(message.params.sessionId)
          ) {
            return this.log("dropped a config_option_update of a child with replayed settings");
          }
          if (
            (update?.sessionUpdate === "config_option_update" ||
              update?.sessionUpdate === "current_mode_update") &&
            !this.isAdmittedConfigSession(message.params?.sessionId)
          ) {
            return this.log(`dropped ${update.sessionUpdate} for unclaimed session`);
          }
          const staleReplay = this.isStaleReplay(message.params?.sessionId, replayOptions?.arrival);
          if (!staleReplay) {
            if (this.directNative) observeDirectNativeActivity(this, message.params);
            if (update?.sessionUpdate === "current_mode_update") {
              this.reportMode(message.params.sessionId, update);
            } else if (update?.sessionUpdate === "config_option_update") {
              this.reportMode(message.params.sessionId, update);
              this.subagents.observedConfig(message.params.sessionId, update);
            }
          }
          if (
            this.directNative &&
            (update?.sessionUpdate === "current_mode_update" ||
              update?.sessionUpdate === "config_option_update")
          ) {
            if (this.directNativeModeFile.owner !== message.params?.sessionId) return;
            message = {
              ...message,
              params: {
                ...message.params,
                update: presentDirectNativeModes(this, update, {
                  config: update.sessionUpdate === "config_option_update",
                }),
              },
            };
          }
          // Only the proxy marks an update as after a structured answer.
          if (message.params?.update?._meta?.[AFTER_ANSWER] !== undefined) {
            const { [AFTER_ANSWER]: _marker, ...meta } = message.params.update._meta;
            message = {
              ...message,
              params: { ...message.params, update: { ...message.params.update, _meta: meta } },
            };
          }
          // agy echoes every prompt block as the owner's message; the blocks
          // Cowboy injected (recalled memory, restated context, exact recovery blocks) are not.
          if (
            injectedEcho(update) ||
            this.isInjectedStepRecoveryEcho(message.params?.sessionId, update)
          ) {
            return;
          }
          if (
            update?.sessionUpdate === "usage_update" &&
            this.compacting.has(message.params?.sessionId)
          ) {
            return this.log("dropped a usage_update of the history a /compact turn summarizes");
          }
          // A subagent's delegation prompt is shown as a linked message of
          // its parent, and the commands of the owner's session are not its.
          if (
            this.subagents.owns(message.params?.sessionId) &&
            ["user_message_chunk", "available_commands_update"].includes(update?.sessionUpdate)
          ) {
            return;
          }
          if (staleReplay) {
            this.observeStaleReplayTool(message.params?.sessionId, update);
            const presented = this.presentUpdate(this.annotateUsage(stripTier(message)), false, {
              staleReplay: true,
            });
            if (presented === undefined) return;
            return this.client(presented);
          }
          this.observe(message.params);
          this.observeStatusNotice(message.params);
          this.subagents.collect(message.params);
          // Before presentation, which hides some tool calls (UpdatePlan).
          const answer = this.collectReply(message.params);
          // Evidence and the worker see the same sanitized, presented
          // update: a tool's result counts, `agy`'s status lines do not
          // (text the answer took is never shown as one).
          this.recordUsageDiagnostics(message.params?.sessionId, update);
          const presented = this.presentUpdate(this.annotateUsage(stripTier(message)), answer);
          this.observeReplyText(presented?.params);
          const shown = presented && this.holdReply(presented);
          if (shown === undefined) return;
          this.remember(shown.params);
          return this.client(shown);
        }
        if (AGENT_NOTIFICATIONS.includes(method)) this.client(stripTier(message));
        return;
      }
      if (!AGENT_REQUESTS.includes(method)) {
        return this.agent({
          jsonrpc: "2.0",
          id,
          error: { code: -32601, message: `${method} is not supported by this client` },
        });
      }
      // Redact account tier metadata before inspecting or forwarding options.
      const asked = stripTier(message);
      if (this.closing) {
        if (method === "elicitation/create") {
          return this.cancelElicitation(id, "cancelled elicitation: proxy closing");
        }
        return this.rejectPermission(id, asked, "rejected permission: proxy closing");
      }
      if (this.isStaleReplay(asked.params?.sessionId, replayOptions?.arrival)) {
        if (method === "elicitation/create") {
          return this.cancelElicitation(id, "cancelled stale buffered elicitation request");
        }
        this.log("cancelled stale buffered permission request");
        return this.agent({
          jsonrpc: "2.0",
          id,
          result: { outcome: { outcome: "cancelled" } },
        });
      }
      if (method === "elicitation/create") {
        return this.handleAgentElicitation(id, asked);
      }
      // Defense in depth beside the PreToolUse hook: a permission request
      // for any tool outside the allow-list is rejected here, never shown; so
      // is a managed child's request for any session but its own.
      const name = asked.params?.toolCall?.name;
      const call = resolveMcpCall(name, asked.params?.toolCall?.rawInput);
      // A subagent that was stopped or answered asks for nothing more.
      const ended =
        this.subagents.owns(asked.params?.sessionId) &&
        !this.subagents.active(asked.params.sessionId);
      if (
        !this.directNative &&
        (!this.allows(call.name, undefined, call.args) ||
          this.foreignSession(asked.params) ||
          ended)
      ) {
        return this.rejectPermission(id, asked, `rejected permission for ${String(name)}`);
      }
      const sessionId = asked.params?.sessionId;
      const ownerId = this.subagents.parentOf(sessionId) ?? sessionId;
      if (this.directNative) {
        if (ended || this.foreignSession(asked.params)) {
          return this.rejectPermission(id, asked, "direct_native_permission_refused");
        }
        return directNativePermission(this, id, asked, sessionId, ownerId);
      }
      const mode = this.effectiveMode(sessionId);
      const inPlan = isPlanEffectiveMode(mode);
      const toolName = stripFacadePrefix(call.name);
      const policy =
        toolName === undefined
          ? undefined
          : planToolPolicy(toolName, call.args, this.facade?.extensions?.route?.(toolName));
      const isWeb = WEB_TOOLS.includes(name);
      const options = Array.isArray(asked.params?.options) ? asked.params.options : [];
      // A managed call has nobody to ask: its read tools run, nothing else.
      if (this.managed) {
        const allow = options.find((option) => option?.kind === "allow_once");
        return this.agent({
          jsonrpc: "2.0",
          id,
          result: {
            outcome: allow
              ? { outcome: "selected", optionId: allow.optionId }
              : { outcome: "cancelled" },
          },
        });
      }
      // `ask_question` always asks the owner directly; in restricted/plan modes
      // strip standing `allow_always` options while preserving answer choices.
      if (name === "ask_question") {
        return this.forwardAgentPermission(id, asked, {
          sessionId,
          ownerId,
          stripStanding: inPlan,
        });
      }
      // In confirmed unrestricted modes (`default`, `accept-edits`, `auto`),
      // Cowboy and web tools auto-approve once (never a standing grant). If
      // `allow_once` is absent, fall back to asking the owner under a unique
      // worker ID validated against the current mode generation.
      if (!inPlan) {
        if (!this.isKnownLiveSession(sessionId, { requireTurn: isWeb })) {
          return this.rejectPermission(
            id,
            asked,
            `rejected ${String(name)}: no known live session`,
          );
        }
        const allow = options.find((option) => option?.kind === "allow_once");
        if (allow) {
          return this.agent({
            jsonrpc: "2.0",
            id,
            result: { outcome: { outcome: "selected", optionId: allow.optionId } },
          });
        }
        return this.forwardAgentPermission(id, asked, {
          sessionId,
          ownerId,
          stripStanding: false,
        });
      }
      // In restricted modes (`plan`, `switching`, `undefined`, unrecognized):
      //   - reads, UpdatePlan, StopCommand and StopSubagent auto-approve once;
      //   - WriteFile, EditFile and Subagent are rejected immediately;
      //   - RunCommand and extension calls have zero side effects inside `agy`:
      //     let `agy` reach `Facade.answerOnce` with `allow_once` (only during
      //     a live turn, never `allow_always`), where Cowboy prompts the owner
      //     directly with the exact execution payload bound 1-to-1 to that call;
      //   - supported native web reads ask the owner with `allow_always` stripped.
      if (policy === "allow") {
        if (!this.isKnownLiveSession(sessionId)) {
          return this.rejectPermission(
            id,
            asked,
            `rejected ${String(name)}: no known live session`,
          );
        }
        const allow = options.find((option) => option?.kind === "allow_once");
        if (allow) {
          return this.agent({
            jsonrpc: "2.0",
            id,
            result: { outcome: { outcome: "selected", optionId: allow.optionId } },
          });
        }
        return this.forwardAgentPermission(id, asked, {
          sessionId,
          ownerId,
          stripStanding: true,
        });
      }
      if (policy === "refuse") {
        return this.rejectPermission(
          id,
          asked,
          `rejected ${toolName} in ${mode ?? "unknown"} mode`,
        );
      }
      if (policy === "approve") {
        const turn = typeof sessionId === "string" ? this.turns.get(sessionId) : undefined;
        if (!turn || turn.cancelled || turn.closed) {
          return this.rejectPermission(id, asked, `rejected ${toolName}: no live turn`);
        }
        const allow = options.find((option) => option?.kind === "allow_once");
        if (!allow) {
          return this.rejectPermission(id, asked, `rejected ${toolName}: no allow_once option`);
        }
        return this.agent({
          jsonrpc: "2.0",
          id,
          result: { outcome: { outcome: "selected", optionId: allow.optionId } },
        });
      }
      if (isWeb) {
        return this.forwardAgentPermission(id, asked, {
          sessionId,
          ownerId,
          stripStanding: true,
        });
      }
      return this.rejectPermission(
        id,
        asked,
        `rejected ${String(name)} in ${mode ?? "unknown"} mode`,
      );
    }
    const record = this.pending.get(id);
    if (!record) return;
    this.pending.delete(id);
    if (record.directNativeStartup) {
      const { opened, request } = record.directNativeStartup;
      const nativeMode = extractReportedMode(message.result) ?? "default";
      if (
        message.error !== undefined ||
        !isObject(message.result) ||
        !isUnrestrictedMode(nativeMode) ||
        this.closing
      ) {
        return this.refuse(
          opened.id,
          "Antigravity did not establish the native default mode",
          -32603,
        );
      }
      this.pending.set(opened.id, request);
      return this.fromAgent({
        ...opened,
        result: {
          ...opened.result,
          modes: { ...opened.result.modes, ...message.result.modes, currentModeId: nativeMode },
          ...(Array.isArray(message.result.configOptions)
            ? { configOptions: message.result.configOptions }
            : {}),
        },
      });
    }
    const rawTierMeta =
      SESSION_REQUESTS.has(record.method) && message.result?._meta?.antigravity?.tier !== undefined
        ? message.result._meta
        : undefined;
    // No result or error leaves the proxy with the raw tier.
    message = stripTier(message);
    // The proxy's own request (a subagent's session): its host answers, the
    // worker never sees it.
    if (record.internal) {
      if (this.directNative && SESSION_REQUESTS.has(record.method)) syncDirectNativeMode(this);
      if (rawTierMeta !== undefined) this.plan = accountPlan(rawTierMeta);
      return record.internal(message);
    }
    const { runtime } = record;
    if (record.mode && record.mode.op !== undefined) {
      this.finishModeSwitch(
        record.mode.sessionId,
        record.mode.op,
        record.mode.mode,
        this.directNative && (message.error !== undefined || !isObject(message.result))
          ? undefined
          : message.result,
        {
          allowEmptyUnrestricted:
            record.method === "session/set_mode" || (this.directNative && isObject(message.result)),
        },
      );
      if (this.directNative && this.directNativeModeFile.owner === record.mode.sessionId) {
        const native = this.effectiveMode(record.mode.sessionId);
        const bypass =
          record.mode.permissionMode === BYPASS_PERMISSIONS && isUnrestrictedMode(native);
        this.directNativePermissionMode = directNativePermissionMode(native, bypass);
        if (message.error === undefined && isObject(message.result)) {
          this.directNativeExplicitMode = !bypass;
          message = {
            ...message,
            result: presentDirectNativeModes(this, message.result, {
              config: record.method === "session/set_config_option",
            }),
          };
        }
        syncDirectNativeMode(this, record.mode.sessionId);
      }
    }
    if (SESSION_REQUESTS.has(record.method)) {
      const resultObj =
        message.result !== null &&
        typeof message.result === "object" &&
        !Array.isArray(message.result)
          ? message.result
          : undefined;
      const hasExplicitSessionId =
        resultObj !== undefined &&
        Object.hasOwn(resultObj, "sessionId") &&
        resultObj.sessionId !== undefined;
      const repliedSessionId = hasExplicitSessionId ? resultObj.sessionId : undefined;
      const malformedExplicitId =
        hasExplicitSessionId &&
        (typeof repliedSessionId !== "string" || repliedSessionId.length === 0);
      const requestedSessionId =
        typeof record.session === "string" && record.session.length > 0
          ? record.session
          : undefined;
      const invalidSessionOpen =
        message.result !== undefined &&
        (resultObj === undefined ||
          malformedExplicitId ||
          (record.method === "session/new"
            ? !hasExplicitSessionId
            : requestedSessionId === undefined ||
              (hasExplicitSessionId && repliedSessionId !== requestedSessionId)));

      let reopenSessionId;
      let isCurrentReopen = false;
      if (record.modeOp !== undefined) {
        reopenSessionId = record.session ?? record.params?.sessionId;
        const sw =
          typeof reopenSessionId === "string" ? this.switchState.get(reopenSessionId) : undefined;
        isCurrentReopen =
          sw?.incarnation === record.modeOp.incarnation &&
          sw?.latestSeq === record.modeOp.seq &&
          !this.isSwitching(reopenSessionId) &&
          sw.activeReopens.size === 1 &&
          sw.activeReopens.has(record.modeOp.seq);
        this.finishModeReopen(reopenSessionId, record.modeOp);
      }

      if (runtime.managed && SESSION_REQUESTS.has(record.method)) {
        this.managedOpening = false;
      }

      if (message.result === undefined || invalidSessionOpen) {
        if (record.channel) runtime.unbindChannel?.(record.channel);
        if (record.method !== "session/new") {
          this.finishSessionReopen(requestedSessionId, id);
        }
        if (invalidSessionOpen) {
          return this.client({
            jsonrpc: "2.0",
            id,
            error: {
              code: -32603,
              message: `Antigravity returned an unexpected sessionId for ${record.method}`,
            },
          });
        }
        return this.client(message);
      }

      if (rawTierMeta !== undefined) {
        this.plan = accountPlan(rawTierMeta);
      }
      if (
        this.directNative &&
        record.method === "session/new" &&
        !isUnrestrictedMode(extractReportedMode(message.result))
      ) {
        const switchId = `cowboy-native-default-${randomUUID()}`;
        this.pending.set(switchId, {
          method: "session/new",
          directNativeStartup: { opened: message, request: record },
        });
        this.agent({
          jsonrpc: "2.0",
          id: switchId,
          method: "session/set_mode",
          params: { sessionId: repliedSessionId, modeId: "default" },
        });
        return;
      }
      const openedSessionId = hasExplicitSessionId ? repliedSessionId : requestedSessionId;
      this.rememberSession(openedSessionId);
      if (this.directNative) this.directNativeModeFile.owner = openedSessionId;
      this.clearStaleReplayTools(openedSessionId);
      if (this.directNative) {
        if (record.modeOp === undefined || isCurrentReopen) {
          const native = extractReportedMode(message.result);
          this.modes.set(openedSessionId, native);
          this.directNativePermissionMode = directNativePermissionMode(
            native,
            !this.directNativeExplicitMode,
          );
          this.invalidateModeFamily(openedSessionId, "The session reopened.");
        }
        message = {
          ...message,
          result: presentDirectNativeModes(this, message.result, { opening: true }),
        };
      } else if (record.modeOp !== undefined) {
        if (
          typeof openedSessionId === "string" &&
          openedSessionId === reopenSessionId &&
          !this.subagents.owns(openedSessionId) &&
          isCurrentReopen
        ) {
          this.modes.delete(openedSessionId);
          this.invalidateModeFamily(openedSessionId, "The session reopened.");
          this.reportMode(openedSessionId, message.result);
        }
      } else {
        const sw =
          typeof openedSessionId === "string" ? this.switchState.get(openedSessionId) : undefined;
        if (
          typeof openedSessionId === "string" &&
          !this.subagents.owns(openedSessionId) &&
          sw === undefined
        ) {
          this.modes.delete(openedSessionId);
          this.invalidateModeFamily(openedSessionId, "The session reopened.");
          this.reportMode(openedSessionId, message.result);
        }
      }
      this.compaction.opened(openedSessionId, record.projection);
      if (!runtime.managed && !this.directNative) {
        this.subagents.opened(openedSessionId, {
          cwd: record.cwd,
          projection: record.projection,
          result: message.result,
        });
        if (record.method === "session/new" && typeof openedSessionId === "string") {
          this.subagents.retireOtherParents(openedSessionId);
        }
      }
      if (record.channel && typeof openedSessionId === "string") {
        runtime.bindChannel(record.channel, openedSessionId);
      }
      if (
        runtime.managed &&
        SESSION_REQUESTS.has(record.method) &&
        this.managedSession === undefined
      ) {
        this.managedSession = openedSessionId;
      }
      if (record.method !== "session/new") {
        this.finishSessionReopen(requestedSessionId, id);
      }
      if (this.directNative) syncDirectNativeMode(this, openedSessionId);
      return this.client(message);
    }
    if (
      message.result !== undefined &&
      (record.method === "session/set_model" || record.method === "session/set_config_option")
    ) {
      this.subagents.configured(record.method, record.params, message.result);
    }
    // Nothing is awaited before a non-prompt reply is forwarded, so it
    // reaches the worker before any notification read after it (the worker
    // drops session updates until `session/load` completes), and that
    // notification already carries the plan it reported.
    if (record.method === "initialize" && message.result !== undefined) {
      const result = structuredClone(message.result);
      if (result.agentCapabilities?._meta && typeof result.agentCapabilities._meta === "object") {
        delete result.agentCapabilities._meta.steering;
        delete result.agentCapabilities._meta[WRAP_UP_CAPABILITY_KEY];
        delete result.agentCapabilities._meta[NATIVE_STEERING_CAPABILITY_KEY];
      }
      const meta =
        result._meta && typeof result._meta === "object" && !Array.isArray(result._meta)
          ? { ...result._meta }
          : {};
      delete meta.steering;
      delete meta[WRAP_UP_CAPABILITY_KEY];
      delete meta[NATIVE_STEERING_CAPABILITY_KEY];
      if (!runtime.managed) {
        meta.steering = { supported: true, idleBehavior: "promptRequired", priorities: ["now"] };
        meta[NATIVE_STEERING_CAPABILITY_KEY] = { v: 1, adapter: "cowboy-antigravity-acp" };
        if (!this.directNative) {
          meta[WRAP_UP_CAPABILITY_KEY] = { v: 1, adapter: "cowboy-antigravity-acp" };
        }
      }
      if (Object.keys(meta).length > 0) result._meta = meta;
      else delete result._meta;
      return this.client({ ...message, result });
    }
    if (record.method !== "session/prompt") {
      if (this.directNative) {
        if (
          record.directNativeClosingOwner &&
          isObject(message.result) &&
          this.directNativeModeFile.owner === undefined
        ) {
          releaseDirectNativeActivity(this, record.directNativeClosingOwner);
        }
        if (
          isObject(message.result) &&
          !record.mode &&
          Array.isArray(message.result.configOptions)
        ) {
          message = { ...message, result: presentDirectNativeModes(this, message.result) };
        }
        this.client(message);
        if (record.mode && this.directNativeModeFile.owner === record.mode.sessionId) {
          notifyDirectNativeMode(this, record.mode.sessionId);
        }
        return;
      }
      return this.client(message);
    }
    // A prompt reply is never forwarded at once. The turn's facade calls
    // are fenced now, but the turn stays observed until its evidence has
    // settled: a built-in tool reported in the same chunk as this result,
    // or while it settles, still turns the reply into a violation.
    const turn = this.turns.get(record.sessionId);
    if (this.handoffPromptReply(id, record, turn, message)) return;
    // A correction prompt answers the worker's prompt it continues.
    const replyId = record.replyId ?? id;
    // Registered until its reply is written: a forced exit answers it.
    this.settling.set(replyId, record);
    // Checked synchronously, and every ending fences the turn's facade calls
    // before anything is awaited; an admitted correction reopens them.
    const problem = this.correction(turn, message);
    // Join any Stop-initiated cleanup barrier for this attempt, or start it now.
    const endedCancelled = Boolean(turn?.cancelled || message.result?.stopReason === "cancelled");
    const endedErrored = message.error !== undefined;
    const fenced = turn
      ? this.startAttemptCleanup(record.sessionId, turn, {
          cancelled: endedCancelled,
          errored: endedErrored,
        })
      : runtime.facade.endTurn(record.sessionId, {
          cancelled: endedCancelled,
          errored: endedErrored,
        });
    await this.subagents.finish(record.sessionId);
    await fenced;
    if (this.closing) {
      const drainBudget = Math.max(5000, runtime.facade.remainingRootStopMs?.() ?? 0);
      const drainDeadline = Date.now() + drainBudget;
      const settledOk = (await runtime.facade.settled?.(drainBudget)) ?? true;
      if (settledOk && runtime.connection?.idle && runtime.connection?.drained) {
        const flushBudget = Math.max(5000, runtime.facade.remainingRootStopMs?.() ?? 0);
        const flushDeadline = Math.max(drainDeadline, Date.now() + flushBudget);
        if (await runtime.connection.idle(Math.max(1, flushDeadline - Date.now()))) {
          await runtime.connection.drained(Math.max(1, flushDeadline - Date.now()));
        }
      }
    }
    runtime.facade.detachTurn?.(record.sessionId, {
      cancelled: endedCancelled,
      errored: endedErrored,
    });
    // Every ending is classified, a vendor error too: its log window may
    // hold a refusal; an error without one is `unknown_refusal`, never a
    // vendor message the Controller cannot attribute, unless the window
    // proves a listed local rejection (`localRejection`).
    const settled = await runtime.evidence.settle(
      record.cursor,
      record.sessionId,
      message.result?.stopReason,
    );
    // Latch process-wide local catalog misses immediately after settlement,
    // before correction, auto-continue, turn removal, or any further await
    // (such as `settleMemory`) so no racing prompt can slip past the fence.
    for (const miss of observedCatalogMissesFor(settled)) {
      this.markModelCatalogStale(miss.modelKey, undefined, {
        missingPlanModel: miss.missingPlanModel === true,
      });
    }
    if (problem && (await this.correct(record, turn, problem, replyId, settled, message))) {
      return;
    }
    const settledHadConcurrent =
      turn?.subagents === true ||
      Boolean(turn?.childBackends?.length) ||
      turn?.attemptConcurrent === true ||
      this.hasOtherActiveTurns(record.sessionId);
    if (await this.autoContinueStepFailure(record, turn, replyId, settled, message)) {
      return;
    }
    if (await this.autoContinueEmptyReply(record, turn, replyId, settled, message)) {
      return;
    }
    if (turn?.structured) this.sealed.add(record.sessionId);
    const backend = withChildren(turn, attempts(turn, settled));
    if (this.turns.get(record.sessionId) === turn) {
      this.planGate.clearTurn(record.sessionId, turn);
      this.clearStaleReplayTools(record.sessionId, turn);
      this.turns.delete(record.sessionId);
    }
    if (this.directNative)
      settleDirectNativeActivity(this, record.sessionId, !this.turns.has(record.sessionId));
    await this.settleMemory(turn);
    const finishPrompt = (reply, recycleNow = false) => {
      this.endPrompt(record, reply);
      if (recycleNow) this.requestRecycle();
    };
    const violation = turn?.violation;
    const uncertain = turn?.uncertain;
    // A prompt `agy` refused before dispatching it reached no backend: the
    // owner reads why, and the Controller leaves the account as it is. A
    // stopped turn, or one with a violation, a possible effect, a subagent
    // started or an earlier attempt, is never one.
    const rejection =
      message.result === undefined &&
      message.error !== undefined &&
      violation === undefined &&
      uncertain === undefined &&
      turn !== undefined &&
      turn.cancelled !== true &&
      turn.subagents !== true &&
      !turn.childBackends?.length &&
      !turn.attemptBackends?.length &&
      !turn.attemptUsage?.length
        ? localRejection(message.error, backend, record.params)
        : undefined;
    // Emitted only while the proxy still runs this turn: a stop or a forced
    // exit that began meanwhile keeps the unproven outcome.
    if (
      rejection &&
      this.killed === undefined &&
      turn.cancelled !== true &&
      record.cancelled !== true
    ) {
      const recycleNow = this.canRecycleWorker(record);
      return finishPrompt(
        {
          jsonrpc: "2.0",
          id: replyId,
          error: {
            code: TURN_ERROR_CODE,
            message: `${PROMPT_REJECTED_PREFIX}${rejection.code}`,
            data: {
              message: rejection.owner,
              cowboy: {
                antigravity_backend: { ...backend, class: "not_dispatched" },
                prompt_rejected: rejection.code,
                ...(recycleNow ? { recycle_worker: true } : {}),
              },
            },
          },
        },
        recycleNow,
      );
    }
    const cowboy = {};
    cowboy.antigravity_backend = backend;
    if (uncertain !== undefined) cowboy.uncertain_effect = uncertain;
    if (violation !== undefined) cowboy.policy_violation = violation;
    const stepTimings = stepTimingsFor(settled) ?? runtime.evidence?.lastStepTimings ?? null;
    const attemptTimings = [...(turn?.attemptStepTimings ?? []), stepTimings];
    const allAttemptsMatched =
      attemptTimings.length > 0 &&
      attemptTimings.every(
        (entry) =>
          entry != null &&
          entry.barrier_matched === true &&
          Number.isSafeInteger(entry.backend_steps) &&
          Number.isSafeInteger(entry.transient_retries),
      );
    const singleMatched =
      attemptTimings.length === 1 && allAttemptsMatched ? attemptTimings[0] : null;
    const diag = turn?.cacheDiag;
    // agy's shared log lines carry no session ID, so child/concurrent step
    // counts and log attribution for `settled` are provably isolated when no
    // other root session or subagent overlapped `settled` before retry backoff
    // (overlap during backoff is isolated separately inside `foldGapEvidence`; R5-M10).
    const hadConcurrent = settledHadConcurrent;
    cowboy.antigravity_cache_diagnostics = {
      schema: 1,
      backend_steps: allAttemptsMatched
        ? attemptTimings.reduce((sum, entry) => sum + entry.backend_steps, 0)
        : null,
      transient_retries: allAttemptsMatched
        ? attemptTimings.reduce((sum, entry) => sum + entry.transient_retries, 0)
        : null,
      first_step_offset_ms: singleMatched?.first_step_offset_ms ?? null,
      step_span_ms: singleMatched?.step_span_ms ?? null,
      max_inter_step_ms: singleMatched?.max_inter_step_ms ?? null,
      usage_updates: diag?.usageUpdates ?? 0,
      start_context_used: diag?.startContextUsed ?? null,
      end_context_used: diag?.endContextUsed ?? null,
      context_size: diag?.contextSize ?? null,
      had_subagents: hadConcurrent,
      subagent_steps: hadConcurrent ? null : 0,
    };
    let reconciledUsage;
    if (message.result !== undefined) {
      const allUsage = [...(turn?.attemptUsage ?? []), message.result.usage];
      reconciledUsage = totalUsage(allUsage);
      if (reconciledUsage !== undefined) {
        cowboy.turn_usage = reconciledUsage;
      } else {
        const partialUsage = totalUsage(allUsage.filter(consistentUsage));
        if (partialUsage !== undefined) cowboy.partial_turn_usage = partialUsage;
      }
    } else if (turn?.attemptUsage?.length) {
      // Only treat prior attempt usage as a whole-turn total when positive
      // complete evidence proves the failed final attempt was rejected before
      // backend dispatch; otherwise publish known valid reports under
      // `partial_turn_usage`.
      const finalProvenZero = !hadConcurrent && isProvenPreDispatchZero(settled);
      const priorUsage = totalUsage(turn.attemptUsage);
      if (finalProvenZero && priorUsage !== undefined) {
        reconciledUsage = priorUsage;
        cowboy.turn_usage = priorUsage;
      } else {
        const partialUsage = totalUsage(turn.attemptUsage.filter(consistentUsage));
        if (partialUsage !== undefined) cowboy.partial_turn_usage = partialUsage;
      }
    }
    const rawStepFailure = turn?.gapSupersededFailure
      ? undefined
      : (turn?.gapTerminalFailure ?? terminalStepFailureFor(settled));
    const observedCatalogMisses = [
      ...observedCatalogMissesFor(settled),
      ...(turn?.gapCatalogMisses ?? []),
    ];
    const observedStepFailures = turn?.gapSupersededFailure
      ? [...(turn?.gapObservedStepFailures ?? [])]
      : [...observedStepFailuresFor(settled), ...(turn?.gapObservedStepFailures ?? [])];
    const localCatalogMiss = !hadConcurrent
      ? rawStepFailure?.localCatalogMiss === true
        ? rawStepFailure
        : undefined
      : observedCatalogMisses.find((miss) => noticeMatchesStepFailure(turn?.terminalNotice, miss));
    const recycleNow = this.canRecycleWorker(record);
    if (recycleNow) {
      cowboy.recycle_worker = true;
    }
    if (violation !== undefined || cowboy.antigravity_backend.class !== "ok") {
      const text =
        violation !== undefined
          ? TURN_ERROR_TEXT.violation
          : (TURN_ERROR_TEXT[cowboy.antigravity_backend.class] ?? TURN_ERROR_TEXT.unknown_refusal);
      return finishPrompt(
        {
          jsonrpc: "2.0",
          id: replyId,
          error: {
            code: TURN_ERROR_CODE,
            message:
              violation !== undefined
                ? `${VIOLATION_PREFIX}${violation}`
                : `${REFUSAL_PREFIX}${cowboy.antigravity_backend.class}`,
            // `message` is what Cowboy shows; the Controller reads `cowboy`.
            data: { message: text, cowboy },
          },
        },
        recycleNow,
      );
    }
    if (
      localCatalogMiss !== undefined &&
      uncertain === undefined &&
      turn !== undefined &&
      turn.cancelled !== true &&
      record.cancelled !== true &&
      (message.result === undefined || message.result?.stopReason === "end_turn")
    ) {
      // Stale in-process model catalog (`unknown model key ...: model not found`),
      // whether surfaced as a clean `end_turn` or JSON-RPC error: fail the turn
      // and hold the queue without parking the account or keeping the poisoned
      // worker alive so the next message starts a fresh worker.
      return finishPrompt(
        {
          jsonrpc: "2.0",
          id: replyId,
          error: {
            code: TURN_ERROR_CODE,
            message: "antigravity_turn_error",
            data: {
              message: `${stepFailureText(localCatalogMiss)} Send a message to restart and continue.`,
              errorKind: "provider_model_not_found",
              cowboy,
            },
          },
        },
        recycleNow,
      );
    }
    if (message.result === undefined) {
      const raw = typeof message.error?.message === "string" ? message.error.message.trim() : "";
      const text = raw ? raw.slice(0, 500) : "Antigravity ended the turn with an error.";
      return finishPrompt(
        {
          jsonrpc: "2.0",
          id: replyId,
          error: {
            code: TURN_ERROR_CODE,
            message: "antigravity_turn_error",
            data: { message: text, cowboy },
          },
        },
        recycleNow,
      );
    }
    const parentOwnsStepFailure = hadConcurrent
      ? rawStepFailure !== undefined &&
        noticeMatchesStepFailure(turn?.terminalNotice, rawStepFailure)
      : rawStepFailure !== undefined &&
        (turn?.gapTerminalFailure !== undefined ||
          turn?.terminalNotice === undefined ||
          noticeMatchesStepFailure(turn.terminalNotice, rawStepFailure));
    if (
      uncertain === undefined &&
      message.result?.stopReason === "end_turn" &&
      turn !== undefined &&
      turn.cancelled !== true &&
      record.cancelled !== true
    ) {
      if (parentOwnsStepFailure) {
        if (this.closing || this.killed !== undefined) {
          // Worker is already shutting down (e.g. `agy` exited during retry backoff):
          // never advertise a live-worker `keep_worker_alive` continuation.
          return finishPrompt(
            {
              jsonrpc: "2.0",
              id: replyId,
              error: {
                code: TURN_ERROR_CODE,
                message: "antigravity_turn_error",
                data: {
                  message: this.killed ?? "Antigravity ended before finishing the turn.",
                  cowboy,
                },
              },
            },
            recycleNow,
          );
        }
        if (rawStepFailure.recoverable === false) {
          // Non-recoverable step failure (bare 401/403 with no proven refusal, or
          // unrecognized/opaque non-retryable executor error): fail the turn and
          // hold the queue without parking the account or offering live Continue.
          const authError = isAuthStepFailure(rawStepFailure);
          return finishPrompt(
            {
              jsonrpc: "2.0",
              id: replyId,
              error: {
                code: TURN_ERROR_CODE,
                message: "antigravity_turn_error",
                data: {
                  message: stepFailureText(rawStepFailure),
                  ...(authError ? { errorKind: "provider_auth_failed" } : {}),
                  cowboy,
                },
              },
            },
            recycleNow,
          );
        }
        if (this.staleModelCatalog) {
          // A local model-catalog miss latched during this turn or its backoff:
          // never advertise a live-worker continuation against a stale proxy.
          return finishPrompt(
            {
              jsonrpc: "2.0",
              id: replyId,
              error: {
                code: TURN_ERROR_CODE,
                message: "antigravity_turn_error",
                data: {
                  message: `${stepFailureText(rawStepFailure)} Antigravity's local model catalog became stale; send a message to restart and continue.`,
                  errorKind: "provider_model_not_found",
                  cowboy,
                },
              },
            },
            recycleNow,
          );
        }
        cowboy.antigravity_step_failure = {
          status: rawStepFailure.status,
          code: rawStepFailure.code,
        };
        return finishPrompt(
          {
            jsonrpc: "2.0",
            id: replyId,
            error: {
              code: TURN_ERROR_CODE,
              message: `${STEP_FAILED_PREFIX}${stepFailureCode(rawStepFailure)}`,
              data: {
                message: stepFailureText(rawStepFailure),
                errorKind: "provider_step_failed",
                cowboy,
              },
            },
          },
          recycleNow,
        );
      }
      if (turn?.terminalNotice !== undefined && observedStepFailures.length > 0) {
        // The owner emitted a terminal warning while the shared log records
        // anchored step-failure evidence whose specific cause cannot be matched
        // (e.g. a concurrent session wrote a different failure or the warning
        // text could not be parsed): decline retry and fail cleanly.
        return finishPrompt(
          {
            jsonrpc: "2.0",
            id: replyId,
            error: {
              code: TURN_ERROR_CODE,
              message: "antigravity_turn_error",
              data: {
                message:
                  "Antigravity ended the turn after a backend warning; send a message to retry.",
                cowboy,
              },
            },
          },
          recycleNow,
        );
      }
      if (owesReply(record, turn)) {
        // Never a success: the owner would see a finished turn with no answer.
        return finishPrompt(
          {
            jsonrpc: "2.0",
            id: replyId,
            error: {
              code: TURN_ERROR_CODE,
              message: "antigravity_turn_error",
              data: {
                message:
                  "Antigravity finished without writing a reply; send a message to continue.",
                cowboy,
              },
            },
          },
          recycleNow,
        );
      }
    }
    const result = structuredClone(message.result);
    result._meta = { ...(result._meta ?? {}), cowboy };
    const structured = turn?.structured;
    if (structured || turn?.attemptUsage?.length) {
      if (reconciledUsage === undefined) delete result.usage;
      else result.usage = reconciledUsage;
    }
    if (
      (turn?.cancelled || record.cancelled) &&
      (turn?.stepAutoRetryCancelled ||
        (turn?.stepAutoRetries ?? 0) > 0 ||
        (turn?.emptyReplyRetries ?? 0) > 0 ||
        rawStepFailure !== undefined)
    ) {
      // A turn cancelled after a step failure, during retry backoff, or after
      // dispatching a recovery attempt must never finish as a clean `end_turn`
      // or publish a structured final answer.
      result.stopReason = "cancelled";
      if (structured) structured.final = undefined;
    }
    if (structured) {
      // A stop that left no valid reply ends as cancelled, not as an
      // invalid structured answer.
      if (turn.cancelled && structured.final === undefined) result.stopReason = "cancelled";
    }
    if (structured?.final !== undefined) {
      // The checked JSON is the turn's last message, as Claude's native
      // structured output is.
      this.client({
        jsonrpc: "2.0",
        method: "session/update",
        params: {
          sessionId: record.sessionId,
          update: {
            sessionUpdate: "agent_message_chunk",
            content: { type: "text", text: structured.final },
          },
        },
      });
    }
    finishPrompt({ ...message, id: replyId, result }, recycleNow);
  }

  /**
   * Gather a structured managed turn's answer from `agy`'s raw updates: the
   * text of its last native message after its last tool call. Status lines
   * are never part of it, however the worker shows them.
   */
  collectReply(params) {
    const structured = this.turns.get(params?.sessionId)?.structured;
    const update = params?.update;
    if (!structured) return false;
    // A message first seen while the attempt closes belongs to it: retired,
    // so it can never become a later attempt's answer.
    if (structured.closed) {
      const chunk = update?.sessionUpdate === "agent_message_chunk";
      const late = chunk ? update.messageId : undefined;
      // Id-less text while the attempt closes has no provable origin: no
      // correction may follow it.
      if (chunk && typeof late !== "string") structured.ambiguous = true;
      if (typeof late === "string" && late !== structured.messageId) {
        retire(structured, late);
        // Its id-less continuations stay with it after a correction reopens.
        structured.stream = late;
      }
      return false;
    }
    // Only text after the last tool call, and after its outcome, is the
    // answer; the message may go on.
    if (update?.sessionUpdate === "tool_call") return clearReply(structured);
    if (update?.sessionUpdate === "tool_call_update" && TERMINAL.has(update.status)) {
      return clearReply(structured);
    }
    if (update?.sessionUpdate !== "agent_message_chunk") return false;
    const own = typeof update.messageId === "string" ? update.messageId : undefined;
    if (own !== undefined && own.length > MAX_MESSAGE_ID) {
      structured.terminal = "a message id is too long";
      return false;
    }
    // A correction's reply has its own, stricter ownership rules.
    if (structured.nonce !== undefined) return collectCorrection(structured, update, own);
    // A chunk without an id continues the last message seen, which may be
    // a retired one: then it is ignored with it.
    if (own !== undefined) structured.stream = own;
    const messageId = own ?? structured.stream;
    if (messageId !== undefined && structured.retired.has(messageId)) return false;
    // A new message is the next candidate, whatever it says.
    if (messageId !== structured.messageId) restartReply(structured, messageId);
    const text = update.content?.type === "text" ? update.content.text : undefined;
    if (typeof text !== "string") {
      structured.invalid = "the reply is not text";
      return false;
    }
    // A status line is skipped only before any answer text. Elsewhere it is
    // answer text: at worst a correction, never a stale or altered verdict.
    if (agyNotice(update) && structured.reply === "") return false;
    if (structured.reply.length + text.length > MAX_REPLY_CHARS) {
      structured.invalid = "the reply is too long";
      return false;
    }
    structured.reply += text;
    return true;
  }

  /**
   * A structured managed turn's reply as thought until it is checked: its
   * final message is the validated JSON alone.
   */
  holdReply(message) {
    const sessionId = message.params?.sessionId;
    const structured = this.turns.get(sessionId)?.structured;
    const update = message.params?.update;
    // After a structured turn ends its session stays sealed until the next
    // managed prompt: late native text is never an unchecked answer.
    // So is all native text of a managed child outside a turn (or before its
    // policy is known): only a turn's own output can be its answer.
    const sealed =
      !structured &&
      (this.sealed.has(sessionId) || (this.managed !== false && !this.turns.has(sessionId)));
    if (!structured && !sealed) return message;
    // A late tool event keeps its id and output, marked so the Controller's
    // final-text selection does not let it end the validated answer.
    if (sealed && ["tool_call", "tool_call_update"].includes(update?.sessionUpdate)) {
      const meta = { ...(update._meta ?? {}), [AFTER_ANSWER]: true };
      return { ...message, params: { ...message.params, update: { ...update, _meta: meta } } };
    }
    if (update?.sessionUpdate !== "agent_message_chunk") return message;
    return {
      ...message,
      params: { ...message.params, update: { ...update, sessionUpdate: "agent_thought_chunk" } },
    };
  }

  /**
   * The schema problem a structured turn's reply must be corrected for, if
   * a correction is still allowed. A valid reply becomes the final message;
   * an invalid one never does, so the Controller records the output as
   * invalid rather than accepting unchecked JSON.
   */
  correction(turn, message) {
    const structured = turn?.structured;
    if (!structured) return undefined;
    // Only what arrived before the result is this attempt's answer.
    structured.closed = true;
    // A turn that overran its bounds ends without an answer or correction.
    if (structured.terminal || message.result?.stopReason !== "end_turn") return undefined;
    // A corrected reply must first prove it answers this correction.
    const body =
      structured.nonce === undefined
        ? structured.reply
        : afterNonce(structured.reply, structured.nonce);
    const checked = structured.invalid
      ? { problem: structured.invalid }
      : body === undefined
        ? { problem: "the reply does not begin with the correction's nonce line" }
        : checkReply(structured.schema, body);
    structured.final = checked.text;
    return checked.problem && structured.corrections < MAX_CORRECTIONS
      ? checked.problem
      : undefined;
  }

  /**
   * Fold all ordered backend evidence from a gap settle (refusals, catalog
   * misses, terminal failures, superseding successes/cancellations, and any
   * other backend activity) BEFORE deciding whether a continuation or
   * correction may dispatch (R4-#11, R4-#12, R4-#14).
   * Returns `true` only when the gap is complete and completely quiet.
   */
  foldGapEvidence(turn, gap, sessionId) {
    if (!gap) return false;
    const gapCatalogMisses = observedCatalogMissesFor(gap);
    for (const miss of gapCatalogMisses) {
      this.markModelCatalogStale(miss.modelKey, undefined, {
        missingPlanModel: miss.missingPlanModel === true,
      });
    }
    const sharedLog =
      turn.subagents === true ||
      turn.attemptConcurrent === true ||
      this.hasOtherActiveTurns(sessionId);
    const gapObservedFailures = observedStepFailuresFor(gap);
    const gapStepFailure = terminalStepFailureFor(gap);
    if (!sharedLog) {
      if (gapCatalogMisses.length > 0) {
        turn.gapCatalogMisses.push(...gapCatalogMisses);
      }
      if (gapObservedFailures.length > 0) {
        turn.gapObservedStepFailures.push(...gapObservedFailures);
      }
      if (gapStepFailure !== undefined) {
        turn.gapTerminalFailure = gapStepFailure;
        turn.gapSupersededFailure = false;
      } else if (gap.successes > 0 || sawCancellationFor(gap)) {
        turn.gapTerminalFailure = undefined;
        turn.gapSupersededFailure = true;
        turn.terminalNotice = undefined;
        turn.gapObservedStepFailures = [];
      }
    }
    const hasActivity =
      gap.class !== "ok" ||
      gapCatalogMisses.length > 0 ||
      gapStepFailure !== undefined ||
      gap.successes > 0 ||
      sawCancellationFor(gap) ||
      isIncompleteObservation(gap) ||
      gap.prompts > 0 ||
      hasBackendActivity(gap);
    if (hasActivity) {
      // Only attribute gap refusals/backend observations to this turn when no
      // sibling root or subagent overlapped the shared process log (R5-M10).
      if (!sharedLog) {
        turn.attemptBackends.push(gap);
      }
      return false;
    }
    return true;
  }

  /**
   * Ask for a corrected reply inside the same turn when the attempt's
   * settled backend evidence is clean and nothing stopped the turn;
   * `true` when the correction was sent. Rechecked after the last await.
   */
  async correct(record, turn, problem, replyId, settled, message) {
    const { structured } = turn;
    const { runtime } = record;
    const stepFailed =
      terminalStepFailureFor(settled) !== undefined &&
      (turn.subagents !== true || turn.terminalNotice !== undefined);
    const stopped = () =>
      settled.class !== "ok" ||
      isIncompleteObservation(settled) ||
      stepFailed ||
      this.staleModelCatalog === true ||
      observedCatalogMissesFor(settled).length > 0 ||
      // No room to retire this attempt's message: its answer would be lost.
      structured.retired.size >= MAX_MESSAGES ||
      structured.ambiguous === true ||
      structured.terminal !== undefined ||
      this.closing === true ||
      record.finalized === true ||
      turn.cancelled === true ||
      turn.violation !== undefined ||
      turn.uncertain !== undefined;
    if (stopped()) return false;
    const cursor = await this.nextAttemptCursor(record, turn, settled);
    // Without a cursor the correction's evidence could not be settled.
    if (cursor === undefined || stopped()) return false;
    turn.attemptBackends.push(settled);
    turn.attemptStepTimings.push(
      stepTimingsFor(settled) ?? runtime.evidence?.lastStepTimings ?? null,
    );
    turn.attemptUsage.push(message.result?.usage);
    structured.corrections += 1;
    // Only a reply that begins with this nonce can answer the correction.
    structured.nonce = randomUUID();
    // Every message seen so far belongs to an earlier attempt.
    for (const seen of [structured.mode, structured.stream]) {
      if (typeof seen === "string") retire(structured, seen);
    }
    structured.mode = undefined;
    restartReply(structured, undefined);
    structured.closed = false;
    structured.final = undefined;
    return this.sendAttempt(
      record,
      turn,
      replyId,
      cursor,
      `cowboy-correction-${randomUUID()}`,
      correctionBlock(structured.schema, problem, structured.nonce),
    );
  }

  /**
   * Automatically continue inside the same turn after a proven transient
   * non-refusal model step failure (such as HTTP 404 NOT_FOUND or terminal 5xx)
   * when no refusal, violation, uncertain effect, or cancellation intervened.
   * Sends a bounded internal continuation prompt (never replaying the original
   * user prompt) so completed tools are not re-executed and prompt cache stays warm.
   */
  async autoContinueStepFailure(record, turn, replyId, settled, message) {
    if (!turn || record.compaction || turn.compacting) return false;
    if (message.error !== undefined || message.result?.stopReason !== "end_turn") return false;
    if (isIncompleteObservation(settled)) return false;
    const hadConcurrent =
      turn.subagents === true ||
      Boolean(turn.childBackends?.length) ||
      turn.attemptConcurrent === true ||
      this.hasOtherActiveTurns(record.sessionId);
    const observedCatalogMisses = observedCatalogMissesFor(settled);
    if (observedCatalogMisses.length > 0 || this.staleModelCatalog) return false;
    // Decline automatic recovery whenever concurrent sessions or subagents made
    // the shared `agy` process log ambiguous (`agyNotice` is parsed from
    // ordinary text and cannot establish provider-owned retry ownership).
    if (hadConcurrent) return false;
    const failure = terminalStepFailureFor(settled);
    if (!isAutoContinuableStepFailure(failure)) return false;
    // Whenever an owner warning exists, require it to match the anchored
    // failure (rejecting unparseable or mismatched warnings); reserve log-only
    // auto-continuation strictly for an isolated turn with no warning (R4-#15).
    if (
      turn.terminalNotice !== undefined &&
      !noticeMatchesStepFailure(turn.terminalNotice, failure)
    ) {
      return false;
    }
    const retryDelaysMs =
      failure.network !== undefined ? this.networkStepRetryDelaysMs : this.stepRetryDelaysMs;
    const maxRetries = Math.min(MAX_STEP_AUTO_CONTINUES, retryDelaysMs.length);
    if (turn.stepAutoRetries >= maxRetries) return false;

    const { structured } = turn;
    const { runtime } = record;
    const noticeBeforeBackoff = turn.terminalNotice;
    const stopped = () =>
      settled.class !== "ok" ||
      Boolean(turn.childBackends?.some((item) => item.class !== "ok")) ||
      turn.subagents === true ||
      turn.attemptConcurrent === true ||
      this.hasOtherActiveTurns(record.sessionId) ||
      this.closing === true ||
      this.killed !== undefined ||
      this.staleModelCatalog === true ||
      record.finalized === true ||
      record.cancelled === true ||
      turn.cancelled === true ||
      turn.violation !== undefined ||
      turn.uncertain !== undefined ||
      turn.terminalNotice !== noticeBeforeBackoff ||
      runtime.facade?.hasOpenCommands?.(record.sessionId) === true ||
      (structured !== undefined &&
        (structured.corrections > 0 ||
          structured.retired.size >= MAX_MESSAGES ||
          structured.ambiguous === true ||
          structured.terminal !== undefined));
    if (stopped()) return false;

    const attemptNumber = turn.stepAutoRetries + 1;
    const delayMs = retryDelaysMs[turn.stepAutoRetries] ?? 0;
    const label = stepFailureLabel(failure) ?? "backend error";
    if (this.notices) {
      this.client({
        jsonrpc: "2.0",
        method: "session/update",
        params: {
          sessionId: record.sessionId,
          update: {
            sessionUpdate: "notice",
            severity: "info",
            title: `Antigravity: retrying automatically after ${label} (${attemptNumber}/${maxRetries})`,
          },
        },
      });
    }
    this.log(
      `auto-continuing session ${record.sessionId} after ${stepFailureCode(failure)} (attempt ${attemptNumber}/${maxRetries}, delay=${delayMs}ms)`,
    );

    const timings = stepTimingsFor(settled) ?? runtime.evidence?.lastStepTimings ?? null;
    turn.pendingRetrySettled = { settled, timings, usage: message.result?.usage };
    let shouldProceed = false;
    let cursor;
    try {
      shouldProceed = await this.waitForStepRetry(record.sessionId, delayMs, stopped);

      // Always inspect intervening log bytes written during backoff BEFORE
      // honoring Stop or any other interruption fence, so a refusal, catalog
      // miss, or later terminal outcome logged while waiting is never discarded.
      const gapFrom = settledEndOffsetFor(settled);
      if (gapFrom !== undefined) {
        const gap = await Promise.resolve(
          runtime.evidence.settle(gapFrom, record.sessionId, undefined),
        ).catch(() => undefined);
        const gapClean = this.foldGapEvidence(turn, gap, record.sessionId);
        if (!shouldProceed || stopped() || !gapClean) {
          if (turn.cancelled || record.cancelled) turn.stepAutoRetryCancelled = true;
          return false;
        }
        cursor = settledEndOffsetFor(gap) ?? gapFrom;
      } else {
        if (!shouldProceed || stopped()) {
          if (turn.cancelled || record.cancelled) turn.stepAutoRetryCancelled = true;
          return false;
        }
        cursor = await Promise.resolve(runtime.evidence.mark()).catch(() => undefined);
      }
      if (!shouldProceed || cursor === undefined || stopped()) {
        if (turn.cancelled || record.cancelled) turn.stepAutoRetryCancelled = true;
        return false;
      }
    } finally {
      turn.pendingRetrySettled = undefined;
    }

    turn.attemptBackends.push(settled);
    turn.attemptStepTimings.push(timings);
    turn.attemptUsage.push(message.result?.usage);
    turn.stepAutoRetries += 1;
    let structuredNonce;
    if (structured) {
      structuredNonce = randomUUID();
      structured.nonce = structuredNonce;
      for (const seen of [structured.mode, structured.stream]) {
        if (typeof seen === "string") retire(structured, seen);
      }
      structured.mode = undefined;
      restartReply(structured, undefined);
      structured.closed = false;
      structured.final = undefined;
    }
    const recoveryBlock = stepRecoveryBlock(failure, structuredNonce);
    this.rememberRecoveryEcho(record.sessionId, recoveryBlock.text);
    return this.sendAttempt(
      record,
      turn,
      replyId,
      cursor,
      `cowboy-step-retry-${randomUUID()}`,
      recoveryBlock,
    );
  }

  /**
   * Continue once inside the same turn when the model ended it cleanly
   * without writing a reply: agy retries a generation error itself, and that
   * retry can think and then stop on a blank line (sess-jzszyhtp step 116).
   */
  async autoContinueEmptyReply(record, turn, replyId, settled, message) {
    if (!owesReply(record, turn) || turn.emptyReplyRetries >= MAX_EMPTY_REPLY_CONTINUES) {
      return false;
    }
    if (message.error !== undefined || message.result?.stopReason !== "end_turn") return false;
    const stopped = () =>
      settled.class !== "ok" ||
      Boolean(turn.childBackends?.some((item) => item.class !== "ok")) ||
      isIncompleteObservation(settled) ||
      terminalStepFailureFor(settled) !== undefined ||
      observedCatalogMissesFor(settled).length > 0 ||
      this.staleModelCatalog === true ||
      this.closing === true ||
      this.killed !== undefined ||
      record.finalized === true ||
      record.cancelled === true ||
      turn.cancelled === true ||
      turn.violation !== undefined ||
      turn.uncertain !== undefined ||
      record.runtime.facade?.hasOpenCommands?.(record.sessionId) === true;
    if (stopped()) return false;
    const cursor = await this.nextAttemptCursor(record, turn, settled);
    if (cursor === undefined || stopped()) return false;
    this.log(`continuing session ${record.sessionId} after a step without reply text`);
    turn.attemptBackends.push(settled);
    turn.attemptStepTimings.push(
      stepTimingsFor(settled) ?? record.runtime.evidence?.lastStepTimings ?? null,
    );
    turn.attemptUsage.push(message.result?.usage);
    turn.emptyReplyRetries += 1;
    const block = emptyReplyBlock();
    this.rememberRecoveryEcho(record.sessionId, block.text);
    return this.sendAttempt(
      record,
      turn,
      replyId,
      cursor,
      `matrix-empty-reply-${randomUUID()}`,
      block,
    );
  }

  /**
   * Evidence cursor for the turn's next attempt, after folding what the log
   * gained since `settled`; `undefined` when no attempt may follow.
   */
  async nextAttemptCursor(record, turn, settled) {
    const { evidence } = record.runtime;
    const gapFrom = settledEndOffsetFor(settled);
    if (gapFrom === undefined) {
      return await Promise.resolve(evidence.mark()).catch(() => undefined);
    }
    const gap = await Promise.resolve(evidence.settle(gapFrom, record.sessionId, undefined)).catch(
      () => undefined,
    );
    if (!this.foldGapEvidence(turn, gap, record.sessionId)) return undefined;
    return settledEndOffsetFor(gap) ?? gapFrom;
  }

  /** Reopen the turn for one internal prompt that still answers `replyId`. */
  sendAttempt(record, turn, replyId, cursor, retry, block) {
    const { runtime } = record;
    // Transfer ownership before the next RPC can answer or shutdown runs.
    this.settling.delete(replyId);
    this.pending.set(retry, { ...record, cursor, replyId });
    turn.activeAgyId = retry;
    turn.closed = false;
    turn.terminalNotice = undefined;
    turn.gapTerminalFailure = undefined;
    turn.gapSupersededFailure = false;
    turn.gapCatalogMisses = [];
    turn.gapObservedStepFailures = [];
    turn.attempt = Symbol("attempt");
    turn.attemptConcurrent = this.hasOtherActiveTurns(record.sessionId);
    this.noteConcurrentTurn(record.sessionId);
    turn.attemptCleanup = null;
    runtime.facade.beginTurn(record.sessionId, {
      wrapUp: turn.wrapUp,
      turnNonce: turn.attemptNonce,
      workflowTurn: turn.workflowTurn,
    });
    this.agent({
      jsonrpc: "2.0",
      id: retry,
      method: "session/prompt",
      params: {
        sessionId: record.sessionId,
        prompt: [block],
      },
    });
    return true;
  }

  /**
   * Forward a prompt's final reply. A `/compact` turn first settles its
   * typed compaction; a restating turn that failed restates again next time.
   */
  endPrompt(record, reply) {
    // Said once: a forced exit may have answered this prompt already.
    if (record.finalized) return;
    record.finalized = true;
    this.settling.delete(reply.id);
    const { sessionId } = record;
    this.injectedRecoveryEchoes.delete(sessionId);
    if (record.compaction) {
      this.compacting.delete(sessionId);
      const { status, error } = compactionStatus(reply);
      this.compaction.settled(sessionId, status);
      const settled = this.compaction.update(sessionId, record.compaction, status, error);
      if (settled) this.client(settled);
    } else if (record.restated && reply.error !== undefined) {
      this.compaction.retry(sessionId);
    }
    this.client(reply);
  }
}

/**
 * A multi-attempt turn's backend evidence over all its attempts: the worst
 * refusal class across all attempts (by `PRECEDENCE`, else the final attempt's
 * class) with every attempt's counts and refusals.
 */
function attempts(turn, settled) {
  const earlier = turn?.attemptBackends ?? [];
  if (!earlier.length) return settled;
  const all = [...earlier, settled];
  const total = (key) => all.reduce((sum, item) => sum + (Number(item[key]) || 0), 0);
  const classes = new Set(all.map((item) => item.class).filter((klass) => klass && klass !== "ok"));
  const klass = classes.size > 0 ? PRECEDENCE.find((name) => classes.has(name)) : settled.class;
  const merged = {
    ...settled,
    class: klass,
    successes: total("successes"),
    transient: total("transient"),
    prompts: total("prompts"),
    dispatches: total("dispatches"),
    refusals: all.flatMap((item) => (Array.isArray(item.refusals) ? item.refusals : [])),
    attempts: all.length,
  };
  if (all.some((item) => isIncompleteObservation(item))) {
    markIncompleteObservation(merged);
  }
  return merged;
}

/** Generic JSON-RPC labels a wrapped local error may carry beside its text. */
const GENERIC_LABELS = new Set(["Internal error", "Invalid params", "Invalid request"]);

/** Whether a forwarded prompt carries at least one image block. */
export function promptHasImage(params) {
  return Array.isArray(params?.prompt) && params.prompt.some((block) => block?.type === "image");
}

/**
 * The listed rejection an `agy` prompt error states, else `undefined`: one
 * of its fields (`message`, a string `data`, or `data.message`, `data.error`,
 * `data.details`) is exactly the listed text, and every other present field
 * is that text or a generic JSON-RPC label. ACP's `-32000`
 * (`auth_required`) is never one.
 */
const ERROR_KEYS = new Set(["code", "message", "data"]);
const DATA_KEYS = new Set(["message", "error", "details"]);
const plainObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);

function statedRejection(error) {
  // Only the JSON-RPC envelope, with an integer code that is not ACP's
  // auth_required, a string message, and data absent, a string, or an object holding only the
  // text fields: anything else may carry a status this matcher cannot read.
  if (
    !plainObject(error) ||
    Object.keys(error).some((key) => !ERROR_KEYS.has(key)) ||
    !Number.isInteger(error.code) ||
    error.code === -32000 ||
    typeof error.message !== "string"
  ) {
    return undefined;
  }
  const fields = [error.message];
  const data = error.data;
  if (typeof data === "string") fields.push(data);
  else if (plainObject(data)) {
    if (Object.keys(data).some((key) => !DATA_KEYS.has(key))) return undefined;
    fields.push(data.message, data.error, data.details);
  } else if (data !== undefined) return undefined;
  const present = fields.filter((field) => field !== undefined);
  if (present.some((field) => typeof field !== "string")) return undefined;
  return LOCAL_REJECTIONS.find(
    ({ text }) =>
      present.includes(text) &&
      present.every((field) => field === text || GENERIC_LABELS.has(field)),
  );
}

/**
 * The local rejection an `agy` prompt error proves, else `undefined`. Proof
 * needs all of: the error states a listed rejection exactly
 * (`statedRejection`); the prompt is the kind that rejection is about (an
 * image answer needs an image); and the turn's log window, through its
 * barrier, holds exactly one prompt receipt (this one) and no dispatch to
 * the agent loop, with no backend success, retry or refusal anywhere in it.
 * An error after a dispatch, a window that could not be read or a truncated
 * one (no receipt) is never a local rejection.
 */
export function localRejection(error, backend, params) {
  if (
    isIncompleteObservation(backend) ||
    backend?.prompts !== 1 ||
    backend.successes !== 0 ||
    backend.transient !== 0 ||
    backend.dispatches !== 0 ||
    !Array.isArray(backend.refusals) ||
    backend.refusals.length
  ) {
    return undefined;
  }
  const rejection = statedRejection(error);
  if (rejection?.code === "image_answer" && !promptHasImage(params)) return undefined;
  return rejection;
}

/**
 * A turn's backend evidence with what its subagents settled to: the worst
 * class among the parent and every child by the classifier's precedence, so a
 * child's refusal (or an outcome its log could not prove) is the turn's too,
 * even when the parent's own window reads clean or milder. The parent's own
 * evidence counts stay; every refusal seen is listed.
 */
function withChildren(turn, backend) {
  const children = turn?.childBackends;
  if (!children?.length) return backend;
  const all = [backend, ...children].filter((item) => item.class !== "ok");
  if (!all.length) return backend;
  const rank = (item) => PRECEDENCE.indexOf(item.class);
  const worst = all.reduce((best, item) => (rank(item) < rank(best) ? item : best));
  if (worst === backend) return backend;
  const refusals = all.flatMap((item) => (Array.isArray(item.refusals) ? item.refusals : []));
  const merged = { ...backend, class: worst.class, refusals };
  if (isIncompleteObservation(backend)) markIncompleteObservation(merged);
  return merged;
}

/**
 * Positive complete proof that a failed prompt attempt was rejected locally
 * before backend dispatch and therefore consumed zero backend tokens.
 */
function isProvenPreDispatchZero(settled) {
  return (
    !isIncompleteObservation(settled) && settled?.prompts === 1 && !hasBackendActivity(settled)
  );
}

/** Optional ACP usage counters, published only when every attempt has one. */
const DETAIL_COUNTERS = ["cachedReadTokens", "cachedWriteTokens", "thoughtTokens"];

/**
 * The usage of every attempt, summed. Each attempt is first made inclusive
 * (`inputTokens` = total - output, whichever ACP convention it used), so the
 * sum reconciles; an optional counter is published only when every attempt
 * reported it, and nothing when an attempt lacks its totals.
 */
function totalUsage(reports) {
  if (reports.length === 0 || !reports.every(consistentUsage)) return undefined;
  const sum = (pick) => reports.reduce((total, usage) => total + pick(usage), 0);
  const total = {
    totalTokens: sum((usage) => usage.totalTokens),
    outputTokens: sum((usage) => usage.outputTokens),
    inputTokens: sum((usage) => usage.totalTokens - usage.outputTokens),
  };
  for (const key of DETAIL_COUNTERS) {
    if (reports.every((usage) => usage[key] != null)) {
      total[key] = sum((usage) => usage[key]);
    }
  }
  return total;
}

/**
 * Whether one ACP usage report reconciles as the Controller requires
 * (`TurnUsage::from_acp`): non-negative safe integers, input either
 * inclusive (total - output) or disjoint from the cache counters, cache
 * counters within the input and thought within the output.
 */
function consistentUsage(usage) {
  if (usage === null || typeof usage !== "object") return false;
  for (const key of ["totalTokens", "outputTokens", "inputTokens", ...DETAIL_COUNTERS]) {
    const value = usage[key];
    // `null` is an absent optional counter, as the ACP reader treats it.
    if (value != null && !(Number.isSafeInteger(value) && value >= 0)) return false;
  }
  const { totalTokens: total, outputTokens: output, inputTokens: reported } = usage;
  if (total == null || output == null || reported == null || output > total) {
    return false;
  }
  const input = total - output;
  const read = usage.cachedReadTokens ?? 0;
  const write = usage.cachedWriteTokens ?? 0;
  return (
    (reported === input || reported + read + write === input) &&
    read <= input &&
    write <= input - read &&
    (usage.thoughtTokens ?? 0) <= output
  );
}

/**
 * Whether an owner's turn ended with no visible reply after its last tool
 * call. Structured turns have their own correction, and `/compact` none.
 */
function owesReply(record, turn) {
  return (
    turn?.unanswered === true &&
    !turn.structured &&
    !turn.child &&
    !turn.compacting &&
    !record.compaction
  );
}

/** Start a structured turn's candidate answer over (a new message or tool call). */
function restartReply(structured, messageId) {
  // The message it ends is over: a late chunk of it is never an answer.
  if (structured.messageId !== undefined) retire(structured, structured.messageId);
  clearReply(structured);
  structured.messageId = messageId;
}

/**
 * A correction's chunk. Its reply is either one id-less chunk, complete in
 * itself, or chunks that all carry one explicit, unretired native id (a new
 * id starts the candidate over, which must begin with the nonce again).
 * Any chunk whose ownership is ambiguous (an id-less one after the first,
 * or any chunk after an id-less reply) invalidates the reply: a delayed
 * message of the failed attempt can never contribute to it.
 */
function collectCorrection(structured, update, own) {
  if (own !== undefined && structured.retired.has(own)) return false;
  const text = update.content?.type === "text" ? update.content.text : undefined;
  const untouched = structured.mode === undefined && structured.reply === "";
  // A status line before anything else is native.
  if (typeof text === "string" && untouched && agyNotice(update)) return false;
  const ambiguous = (problem) => {
    structured.invalid = problem;
    return false;
  };
  if (own === undefined) {
    if (!untouched) return ambiguous("a correction's continuation carries no message id");
    structured.mode = IDLESS;
  } else if (structured.mode === IDLESS) {
    return ambiguous("a correction's one-chunk reply was followed by more");
  } else if (own !== structured.mode) {
    if (structured.mode !== undefined) retire(structured, structured.mode);
    structured.mode = own;
    clearReply(structured);
  }
  if (typeof text !== "string") return ambiguous("the reply is not text");
  if (structured.reply.length + text.length > MAX_REPLY_CHARS) {
    return ambiguous("the reply is too long");
  }
  structured.reply += text;
  return true;
}

/** A correction whose reply is one id-less chunk. */
const IDLESS = Symbol("idless");

/** Retire a native message id; past the bound the turn ends unanswered. */
function retire(structured, messageId) {
  if (structured.retired.has(messageId)) return;
  if (structured.retired.size >= MAX_MESSAGES || messageId.length > MAX_MESSAGE_ID) {
    structured.terminal = "too many messages";
  } else {
    structured.retired.add(messageId);
  }
}

/** Marks a tool event that arrived after a structured turn's answer. */
const AFTER_ANSWER = "cowboy.dev/afterAnswer";
/** The longest native message id kept. */
const MAX_MESSAGE_ID = 256;

/** Drop the candidate text at a tool call; its message may continue. */
function clearReply(structured) {
  structured.reply = "";
  structured.invalid = undefined;
  return false;
}

/** The most native messages one structured attempt may end. */
const MAX_MESSAGES = 1000;
