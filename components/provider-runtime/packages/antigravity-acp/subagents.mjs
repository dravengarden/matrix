// Subagents of an Antigravity session (design "Subagents"). `agy` 1.5.x
// declares no ACP subagent capability and its own `invoke_subagent` runs past
// the turn, where the facade is closed and Cowboy sees nothing, so the hook
// denies it. The proxy runs the delegation itself instead: the facade's
// `Subagent` tool starts another native `agy` session in the same process,
// inside the turn of the session that called it, and reports it to the worker
// as the ACP subagent it is (`subagent_update`, the linked delegation
// `session_message`, the child's own `session/update`s and its permission
// requests), so Cowboy shows, stops and records it like Claude's and Codex's.
//
// Everything a child may do is what its parent may: the same `agy` process,
// hook policy, facade (its own channel and turn on the one execution
// connection) and the parent's current mode. It never starts a subagent, and
// nothing outlives the parent's turn: a parent that ends, is cancelled or
// breaks the gate takes its children with it, and a child that breaks the
// gate, loses an effect or meets a backend refusal ends the parent's turn the
// same way. Every stop fails closed: a child `agy` does not confirm stopped
// ends the unit's `agy` process, so no native work can go on unseen.
import { randomUUID } from "node:crypto";
import { syncDirectNativeMode } from "./direct-native-mode-file.mjs";
import { childConfinement } from "./direct-native-policy.mjs";
import { pinDirectNativeActivity, settleDirectNativeActivity } from "./direct-native-pins.mjs";
import { isCompactionPrompt } from "./compaction.mjs";
import {
  noticeMatchesStepFailure,
  observedCatalogMissesFor,
  observedStepFailuresFor,
  stepFailureText,
  terminalStepFailureFor,
} from "./evidence.mjs";
import { LIMITS, ToolError } from "./facade-tools.mjs";
import { isUnrestrictedMode } from "./plan-gate.mjs";
import {
  agyNotice,
  isRetryAgyNotice,
  parseAgyWarningEnvelope,
  UNPARSEABLE_AGY_WARNING,
} from "./presentation.mjs";
import { childProjection } from "./projection.mjs";
import { SubagentDefinitions } from "./subagent-definitions.mjs";

/** What a child is told beside the projection its parent got. */
export const SUBAGENT_GUIDANCE = [
  "You are a subagent: another Antigravity session of the same owner started you for one",
  "self-contained task, in the same workspace and with the same Matrix tools.",
  "Do the task, then finish with a message that is your complete report: what you did or found,",
  "with file paths, and anything left undone. That message is all the session that started you",
  "sees. You cannot start subagents (mcp_matrix_Subagent will refuse) or ask the owner anything;",
  "swarm and run-workflow are unavailable to you as well, so do the work yourself with the cowboy",
  "tools. If something blocks you, say so in the report.",
].join("\n");

/** How long a native request waits for `agy` before the start fails. */
const REQUEST_TIMEOUT_MS = 30_000;
/** How long `agy` has to confirm a stopped child before the unit is ended. */
const SETTLE_TIMEOUT_MS = 10_000;
/** How long an answered child's backend evidence may take to settle (its log barrier waits 10 s). */
const EVIDENCE_WAIT_MS = 15_000;
/** Settled children kept for a later wait or stop, per proxy. */
const MAX_KEPT = 64;
/** Idle reusable Tier A children kept alive per parent across turns (LRU). */
export const MAX_IDLE_CHILDREN = 16;
/** The most configuration replays a child gets from its parent. */
const MAX_CONFIG = 16;
/** Frames of a child held until the worker knows it (bounded). */
const MAX_HELD = 256;
/** The most configuration options a reply may list before it is not trusted. */
const MAX_OPTIONS = 64;
/** The largest choice list of the model option that is forwarded. */
const MODEL_CHOICES_BYTES = 32 * 1024;

const TURN_ENDED = "The turn ended before the subagent started.";
const MODE_CHANGED = "The session's mode changed before the subagent started.";
/** How long a session request that timed out may still be answered before the unit is ended. */
const LATE_REPLY_MS = 120_000;

const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const RUNNING = new Set(["starting", "running"]);

/**
 * The `model` option of a reply's full `configOptions` set (a `session/new`
 * result, or the answer to a `session/set_config_option`), as a complete ACP
 * select option the worker can decode; `undefined` when the reply carries no
 * model option with a current value. A reply that lists no model proves nothing
 * about it. A choice list too large to forward is sent empty: the worker then
 * labels the child by its current value instead of its display name.
 */
export function modelOption(result) {
  const options = result?.configOptions;
  if (!Array.isArray(options) || options.length > MAX_OPTIONS) return undefined;
  const option = options.find(
    (candidate) =>
      isObject(candidate) && (candidate.id === "model" || candidate.category === "model"),
  );
  if (!option || typeof option.currentValue !== "string" || option.currentValue === "") {
    return undefined;
  }
  const choices = Array.isArray(option.options) ? option.options : [];
  return {
    id: typeof option.id === "string" ? option.id : "model",
    name: typeof option.name === "string" ? option.name : "Model",
    category: "model",
    type: "select",
    currentValue: option.currentValue,
    options: Buffer.byteLength(JSON.stringify(choices)) <= MODEL_CHOICES_BYTES ? choices : [],
  };
}

/** Whether `modelId` is an Antigravity Orchestrator model. */
export function isOrchestratorModel(modelId) {
  return typeof modelId === "string" && modelId.trim().toLowerCase().includes("orchestrator");
}

/**
 * Quota group of an Antigravity model ID, matching
 * `components/store/src/account_controls.rs::quota_group`.
 * Gemini and third-party (Claude/GPT) models draw on separate account quotas;
 * Argon, Orchestrator, and unknown models belong to no shared group.
 */
export function modelQuotaGroup(modelId) {
  if (typeof modelId !== "string") return undefined;
  const normalized = modelId.trim().toLowerCase();
  if (!normalized || normalized.includes("argon") || normalized.includes("orchestrator")) {
    return undefined;
  }
  if (normalized.startsWith("gemini")) return "gemini";
  if (normalized.startsWith("claude") || normalized.startsWith("gpt")) return "claude_gpt";
  return undefined;
}

/** Confirmed model IDs advertised by a select `modelOption`. */
export function confirmedModelChoices(option) {
  const choices = new Set();
  if (!isObject(option)) return choices;
  if (typeof option.currentValue === "string" && option.currentValue) {
    choices.add(option.currentValue);
  }
  const collect = (list) => {
    if (!Array.isArray(list)) return;
    for (const item of list) {
      if (!isObject(item)) continue;
      if (typeof item.value === "string" && item.value) choices.add(item.value);
      if (Array.isArray(item.options)) collect(item.options);
    }
  };
  collect(option.options);
  return choices;
}

/**
 * Validate an optional subagent `model` override against the parent session's
 * confirmed model option: must be an already-confirmed choice within the same
 * admitted quota group (preserving exact 429 attribution in controls.rs).
 */
function resolveModelOverride(setup, requestedModel, { orchestratorAccepted = false } = {}) {
  if (requestedModel === undefined) return undefined;
  if (isOrchestratorModel(requestedModel) && !orchestratorAccepted) {
    throw new ToolError(
      `Orchestrator model "${requestedModel}" requires an explicit (account_id, agy_build) acceptance grant.`,
    );
  }
  const parentOption = setup.model;
  const parentModel = parentOption?.currentValue;
  if (typeof parentModel !== "string" || !parentModel) {
    throw new ToolError(
      "Cannot override subagent model because the parent session's model has not been confirmed.",
    );
  }
  const choices = confirmedModelChoices(parentOption);
  if (!choices.has(requestedModel)) {
    throw new ToolError(`Model "${requestedModel}" is not among this session's confirmed models.`);
  }
  if (requestedModel !== parentModel) {
    const parentGroup = modelQuotaGroup(parentModel);
    const requestedGroup = modelQuotaGroup(requestedModel);
    if (!parentGroup || !requestedGroup || parentGroup !== requestedGroup) {
      throw new ToolError(
        `Model "${requestedModel}" is outside the parent session's quota group (${parentGroup ?? "unknown"}); subagents must stay within the same quota group.`,
      );
    }
  }
  if (setup.config.has("model") && !setup.config.has("option:model")) {
    return {
      method: "session/set_model",
      params: { modelId: requestedModel },
      requestedModel,
    };
  }
  return {
    method: "session/set_config_option",
    params: { configId: parentOption.id || "model", value: requestedModel },
    requestedModel,
  };
}

/** `text` cut to `limit` characters, marked when it was. */
function bounded(text, limit) {
  return text.length > limit ? `${text.slice(0, limit)}\n[cowboy: report truncated]` : text;
}

/** A title of at most `LIMITS.subagentTitleChars` characters. */
function titleOf(description, prompt) {
  const pick = (value) => (typeof value === "string" ? value.replace(/\s+/gu, " ").trim() : "");
  const label = pick(description) || pick(prompt.split("\n", 1)[0]) || "Subagent";
  const chars = [...label];
  return chars.length > LIMITS.subagentTitleChars
    ? `${chars.slice(0, LIMITS.subagentTitleChars - 1).join("")}…`
    : label;
}

/** A promise that settles after `ms` or when `signal` aborts, whichever is first. */
function pause(ms, signal) {
  return new Promise((done) => {
    if (signal?.aborted) return done();
    const timer = setTimeout(finish, ms);
    function finish() {
      clearTimeout(timer);
      signal?.removeEventListener("abort", finish);
      done();
    }
    signal?.addEventListener("abort", finish, { once: true });
  });
}

export class Subagents {
  /**
   * @param proxy the `AcpProxy` this host serves: its `agent` and `client`
   *   writers, `pending`, `turns` and `modes` maps, its `runtime` and
   *   `facade`, and `terminate` (ends `agy`)
   * @param refusalText the owner-facing text of a backend refusal class
   * @param settleMs how long `agy` has to confirm a stopped child
   * @param requestMs how long a native request waits for `agy`
   */
  constructor(
    proxy,
    {
      refusalText = (klass) => `Antigravity refused the request (${klass}).`,
      settleMs = SETTLE_TIMEOUT_MS,
      requestMs = REQUEST_TIMEOUT_MS,
      evidenceMs = EVIDENCE_WAIT_MS,
      orchestratorAccepted = false,
    } = {},
  ) {
    this.proxy = proxy;
    this.refusalText = refusalText;
    this.settleMs = settleMs;
    this.requestMs = requestMs;
    this.evidenceMs = evidenceMs;
    /** Whether `(account_id, agy_build)` was explicitly accepted for Orchestrator models. */
    this.orchestratorAccepted = orchestratorAccepted === true;
    /** Whether the worker's `initialize` declared `clientCapabilities.subagents`. */
    this.supported = false;
    /** Per parent session: the setup a child repeats and what it configured. */
    this.setups = new Map();
    /** Child session id -> child. */
    this.children = new Map();
    /** Per parent session: the live children and this turn's counters. */
    this.groups = new Map();
    /**
     * Native sessions `agy` opened for a start that the worker does not know
     * yet: their frames wait here until the child is announced.
     */
    this.opening = new Map();
    /** Buffered pre-open/quarantined frame -> arrival-time `{ turn, attempt }` (R12-L3). */
    this.heldTurns = new WeakMap();
    /** Native JSON-RPC request ID key -> buffered request frame currently held in `opening`/`quarantine`. */
    this.heldRequests = new Map();
    /** `session/new` requests of this host that `agy` has not answered. */
    this.pendingOpens = 0;
    /** Frames of sessions nobody knows while a start is opening one (bounded). */
    this.quarantine = [];
    /**
     * Native sessions this host opened whose own `config_option_update` frames
     * the worker must not hear (see `configUpdateIgnored`). Never evicted while
     * the session may still speak: an id leaves only when agy confirms
     * `session/close`, after which it emits nothing for it. Independent of
     * `children`, which prunes settled children while the worker keeps their row.
     */
    this.configFence = new Set();
    /** Built-in (`self`, `research`) and custom (`DefineSubagent`) types. */
    this.definitions = new SubagentDefinitions();
  }

  /** Register a custom subagent type for this session. */
  defineType(spec) {
    return this.definitions.define(spec);
  }

  /** List built-in and custom subagent types. */
  listTypes() {
    return this.definitions.list();
  }

  /** Whether `typeName` resolves to a strictly read-only, no-MCP subagent type. */
  isStrictlyReadOnlyType(typeName) {
    return this.definitions.isStrictlyReadOnly(typeName);
  }

  /** Whether an existing child of `parentId` is strictly read-only and no-MCP. */
  isStrictlyReadOnlyChild(parentId, id) {
    const child = this.children.get(id);
    if (!child || child.parent !== parentId) return false;
    return Boolean(
      child.definition && !child.definition.enableWriteTools && !child.definition.enableMcpTools,
    );
  }

  /** The worker's `initialize` request. */
  initialize(params) {
    this.supported = isObject(params?.clientCapabilities?.subagents);
    if (params?.clientCapabilities?.subagents?.orchestratorAccepted === true) {
      this.orchestratorAccepted = true;
    }
  }

  /** Whether `sessionId` is one of this host's children. */
  owns(sessionId) {
    return this.children.has(sessionId);
  }

  /** Whether `(account_id, agy_build)` was accepted via initialize capability or Cowboy extensions. */
  isOrchestratorAccepted() {
    return (
      this.orchestratorAccepted || this.proxy?.facade?.extensions?.supportsOrchestrator?.() === true
    );
  }

  /** The parent of a child session, else `undefined`. */
  parentOf(sessionId) {
    return this.children.get(sessionId)?.parent;
  }

  /**
   * Whether `child`'s turn still admits anything: running, not stopped and
   * its prompt not answered. Closed synchronously when either happens, before
   * its settlement completes.
   */
  isOpen(child) {
    return child !== undefined && RUNNING.has(child.state) && !child.cancelled && !child.replied;
  }

  /** Whether `sessionId` is a child whose turn is open. */
  active(sessionId) {
    return this.isOpen(this.children.get(sessionId));
  }

  /**
   * Whether agy's own `config_option_update` for `sessionId` is withheld. Only a
   * child that started and had no settings replayed onto it hears agy's updates,
   * which then describe its unchanged default. Once settings were replayed no
   * such update can be ordered against them (a delayed one may still describe
   * the model from before), and an abandoned or late session has no worker row to
   * take it: a frame for a session the worker does not know would be read as the
   * parent's. Its label is the confirmed one `start` sent, or none.
   */
  configUpdateIgnored(sessionId) {
    return this.configFence.has(sessionId);
  }

  /** The child of `sessionId`, if it is one. */
  childOf(sessionId) {
    return this.children.get(sessionId);
  }

  /** Native session IDs of every child belonging to `parentId`. */
  childIdsOf(parentId) {
    const ids = [];
    for (const [id, child] of this.children) {
      if (child.parent === parentId) ids.push(id);
    }
    return ids;
  }

  /** A session `agy` opened for the worker: what a child of it repeats. */
  opened(sessionId, { cwd, projection, result } = {}) {
    if (typeof sessionId !== "string" || this.owns(sessionId)) return;
    const previous = this.setups.get(sessionId);
    const model = modelOption(result) ?? previous?.model;
    this.setups.set(sessionId, { cwd, projection, config: previous?.config ?? new Map(), model });
  }

  /** Record a confirmed `config_option_update` on a root session (model choices/currentValue). */
  observedConfig(sessionId, update) {
    if (typeof sessionId !== "string" || this.owns(sessionId)) return;
    const setup = this.setups.get(sessionId);
    if (!setup) return;
    const model = modelOption(update);
    if (model) setup.model = model;
  }

  /**
   * A configuration change `agy` accepted for a session (a model or effort,
   * never the mode): a child gets the same, so it does not silently run on
   * the account's default.
   */
  configured(method, params, result) {
    const setup = this.setups.get(params?.sessionId);
    if (!setup) return;
    const updatedModel = modelOption(result);
    if (updatedModel) setup.model = updatedModel;
    let key;
    let replay;
    if (method === "session/set_model" && typeof params.modelId === "string") {
      key = "model";
      replay = { method, params: { modelId: params.modelId } };
    } else if (
      method === "session/set_config_option" &&
      typeof params.configId === "string" &&
      params.configId !== "mode" &&
      params.value !== undefined
    ) {
      key = `option:${params.configId}`;
      replay = { method, params: { configId: params.configId, value: params.value } };
    } else return;
    if (setup.config.size >= MAX_CONFIG && !setup.config.has(key)) return;
    setup.config.delete(key);
    setup.config.set(key, replay);
  }

  group(parentId) {
    let group = this.groups.get(parentId);
    if (!group) {
      group = { epoch: 0, started: 0, ids: new Set() };
      this.groups.set(parentId, group);
    }
    return group;
  }

  count(group) {
    let count = 0;
    for (const id of group.ids) if (RUNNING.has(this.children.get(id)?.state)) count += 1;
    return count;
  }

  /**
   * One request to `agy` and its reply. `onReply` runs synchronously when the
   * reply is read, before anything is awaited. Without a reply in time it
   * fails; a session `agy` still opens afterwards is closed (and the unit
   * ended if it cannot be), never left behind.
   */
  request(method, params, timeoutMs = this.requestMs, onReply = () => {}) {
    const { proxy } = this;
    const id = `cowboy-subagent-${randomUUID()}`;
    const creating = method === "session/new";
    return new Promise((done, fail) => {
      let timer;
      if (creating) this.pendingOpens += 1;
      let counted = creating;
      const uncount = () => {
        if (!counted) return;
        counted = false;
        this.pendingOpens -= 1;
        if (this.pendingOpens === 0) this.releaseQuarantine();
      };
      proxy.pending.set(id, {
        method,
        ...(proxy.directNative ? { params } : {}),
        internal: (message) => {
          clearTimeout(timer);
          // Before anything else runs, a new session's frames are held: the
          // worker must hear of the child before any of its traffic.
          const opened = message.result?.sessionId;
          if (creating && typeof opened === "string") this.adopt(opened);
          onReply(message);
          uncount();
          done(message);
        },
      });
      if (timeoutMs !== null) {
        timer = setTimeout(() => {
          if (!creating) {
            proxy.pending.delete(id);
            return fail(new Error(`${method} timed out`));
          }
          // The open stays counted until it is reconciled: frames of the
          // session it may still create stay held, never read as the parent's.
          // A session `agy` may still open: close it when it does, and end
          // the unit if no answer ever comes or the close fails.
          const late = {
            method,
            internal: (message) => {
              clearTimeout(expiry);
              const sessionId = message.result?.sessionId;
              if (typeof sessionId === "string") {
                this.adopt(sessionId);
                this.closeById(sessionId, true);
              }
              uncount();
            },
          };
          const expiry = setTimeout(() => {
            if (proxy.pending.get(id) !== late) return;
            proxy.pending.delete(id);
            uncount();
            this.terminate("a subagent session request was never answered");
          }, LATE_REPLY_MS);
          expiry.unref?.();
          proxy.pending.set(id, late);
          fail(new Error(`${method} timed out`));
        }, timeoutMs);
      }
      if (proxy.directNative && creating) syncDirectNativeMode(proxy);
      proxy.agent({ jsonrpc: "2.0", id, method, params });
    });
  }

  /** A new native session: its frames wait, those already quarantined with them. */
  adopt(sessionId) {
    // Fenced from the start: only a child that started, with nothing replayed
    // onto it, is let through (`start`). One that is abandoned, or whose answer
    // came after its request timed out, never reaches the worker's configuration.
    this.configFence.add(sessionId);
    const held = [];
    this.quarantine = this.quarantine.filter((frame) => {
      if (frame.params?.sessionId !== sessionId) return true;
      held.push(frame);
      return false;
    });
    // What arrived before agy's answer is older than that answer's own
    // configuration; the rest is newer (`release` keeps that order).
    held.beforeReply = held.length;
    this.opening.set(sessionId, held);
  }

  /** Drop any held-request ID reservation for a frame. */
  untrackHeldFrame(frame) {
    if (typeof frame?.method === "string" && frame.id !== undefined) {
      const key = JSON.stringify(frame.id);
      if (this.heldRequests.get(key) === frame) this.heldRequests.delete(key);
    }
  }

  /** Settle a buffered JSON-RPC request that cannot be stored or replayed. */
  settleDroppedRequest(frame, reason) {
    if (typeof frame?.method !== "string" || frame.id === undefined) return;
    if (frame.method === "session/request_permission") {
      this.proxy.agent({
        jsonrpc: "2.0",
        id: frame.id,
        result: { outcome: { outcome: "cancelled" } },
      });
    } else if (frame.method === "elicitation/create") {
      this.proxy.agent({
        jsonrpc: "2.0",
        id: frame.id,
        result: { action: "cancel" },
      });
    } else {
      this.proxy.agent({
        jsonrpc: "2.0",
        id: frame.id,
        error: { code: -32603, message: reason },
      });
    }
  }

  /** Discard buffered frames of an abandoned/closed opening session and settle any held requests. */
  discardOpening(sessionId) {
    const frames = this.opening.get(sessionId);
    if (frames) {
      this.opening.delete(sessionId);
      for (const frame of frames) {
        const isHeldReq =
          typeof frame?.method === "string" &&
          frame.id !== undefined &&
          this.heldRequests.get(JSON.stringify(frame.id)) === frame;
        this.untrackHeldFrame(frame);
        this.heldTurns.delete(frame);
        if (isHeldReq) this.settleDroppedRequest(frame, "Subagent session abandoned");
      }
    }
  }

  /**
   * If `agyKey` matches a buffered JSON-RPC request in `opening`, `quarantine`,
   * or a scheduled replay queue, remove its reservation and frame so it never
   * replays later and return it.
   */
  takeHeldRequest(agyKey) {
    const frame = this.heldRequests.get(agyKey);
    if (frame === undefined) return undefined;
    this.heldRequests.delete(agyKey);
    this.heldTurns.delete(frame);
    const qIdx = this.quarantine.indexOf(frame);
    if (qIdx >= 0) {
      this.quarantine.splice(qIdx, 1);
      return frame;
    }
    const sid = frame.params?.sessionId;
    const frames = typeof sid === "string" ? this.opening.get(sid) : undefined;
    if (frames) {
      const idx = frames.indexOf(frame);
      if (idx >= 0) {
        frames.splice(idx, 1);
        if (typeof frames.beforeReply === "number" && idx < frames.beforeReply) {
          frames.beforeReply -= 1;
        }
      }
    }
    return frame;
  }

  /** Dispatch one previously buffered frame, skipping requests already consumed by collision/cancel. */
  replayHeldFrame(frame) {
    const arrival = this.heldTurns.get(frame);
    this.heldTurns.delete(frame);
    if (typeof frame?.method === "string" && frame.id !== undefined) {
      const key = JSON.stringify(frame.id);
      if (this.heldRequests.get(key) !== frame) return undefined;
      this.heldRequests.delete(key);
    }
    return this.proxy.fromAgent(frame, arrival ? { arrival } : undefined);
  }

  /** No start is opening a session any more: unclaimed frames take the ordinary path. */
  releaseQuarantine() {
    // A configuration update of a session nobody claimed (its open was refused,
    // or never answered) would be read as the parent's: it is dropped. The root
    // session's own configuration also arrives in its `session/new` answer.
    // Keep held request ID reservations intact until each frame is dispatched.
    const frames = [];
    for (const frame of this.quarantine) {
      if (frame.params?.update?.sessionUpdate === "config_option_update") {
        this.untrackHeldFrame(frame);
        this.heldTurns.delete(frame);
      } else {
        frames.push(frame);
      }
    }
    this.quarantine = [];
    frames
      .reduce((done, frame) => done.then(() => this.replayHeldFrame(frame)), Promise.resolve())
      .catch(() => {});
  }

  /** Whether `sessionId` is a native session the worker must not hear from yet. */
  holds(sessionId) {
    if (typeof sessionId !== "string") return false;
    if (this.opening.has(sessionId)) return true;
    // While a start waits for `agy` to open a session, a frame of a session
    // nobody has opened yet may be that session's: it waits for the answer.
    return this.pendingOpens > 0 && !this.setups.has(sessionId) && !this.children.has(sessionId);
  }

  /** Keep one frame of a session still opening, bounded; settle any request that overflows. */
  hold(message) {
    const sid = message.params?.sessionId;
    const arrivalTurn = typeof sid === "string" ? this.proxy.turns.get(sid) : undefined;
    const recordArrival = () => {
      this.heldTurns.set(message, { turn: arrivalTurn, attempt: arrivalTurn?.attempt });
      if (typeof message.method === "string" && message.id !== undefined) {
        this.heldRequests.set(JSON.stringify(message.id), message);
      }
    };
    const frames = this.opening.get(sid);
    if (frames) {
      if (frames.length < MAX_HELD) {
        recordArrival();
        frames.push(message);
      } else {
        this.settleDroppedRequest(message, "Opening buffer full");
      }
    } else if (this.quarantine.length < MAX_HELD) {
      recordArrival();
      this.quarantine.push(message);
    } else {
      this.settleDroppedRequest(message, "Quarantine buffer full");
    }
  }

  /** The child is announced: its held frames now take the ordinary path. */
  release(sessionId, publish = () => {}) {
    const frames = this.opening.get(sessionId) ?? [];
    this.opening.delete(sessionId);
    const before = frames.beforeReply ?? 0;
    const drain = (done, list) =>
      list.reduce((chain, frame) => chain.then(() => this.replayHeldFrame(frame)), done);
    // In the order agy spoke: what it sent before its answer, then what that
    // answer confirmed (`publish`), then what it sent after.
    drain(
      drain(Promise.resolve(), frames.slice(0, before)).then(publish),
      frames.slice(before),
    ).catch(() => {});
  }

  /**
   * Start a subagent for `parentId`, which must be in a turn. Returns its
   * session id once it runs; nothing is left behind when it cannot.
   */
  async start(
    parentId,
    { prompt, description, model, typeName, role },
    { parentFacadeTurn = undefined, decision = undefined, signal = undefined } = {},
  ) {
    const { proxy } = this;
    if (!this.supported) throw new ToolError("This Matrix client does not support subagents.");
    if (this.owns(parentId)) throw new ToolError("A subagent cannot start subagents.");
    const def = this.definitions.resolve(typeName);
    if (
      proxy.directNative &&
      childConfinement({ write: def.enableWriteTools, mcp: def.enableMcpTools }).fs ===
        "read_only_separate"
    ) {
      throw new ToolError("child_confinement_unavailable");
    }
    const strictlyReadOnly = !def.enableWriteTools && !def.enableMcpTools;
    const setup = this.setups.get(parentId);
    const parentTurn = proxy.turns.get(parentId);
    const facadeTurn = parentFacadeTurn ?? proxy.facade?.sessions?.get(parentId)?.turn;
    if (
      !setup ||
      !parentTurn ||
      parentTurn.cancelled ||
      parentTurn.closed ||
      parentTurn.uncertain !== undefined ||
      facadeTurn?.cancelled ||
      facadeTurn?.ended ||
      facadeTurn?.uncertain !== undefined ||
      signal?.aborted
    ) {
      throw new ToolError("Subagents can only be started inside a running turn.");
    }
    const mode = proxy.effectiveMode(parentId);
    if (!isUnrestrictedMode(mode)) {
      if (mode === "plan" && strictlyReadOnly) {
        // Strictly read-only, no-MCP subagent types (e.g. `research`) are permitted in plan mode.
      } else if (mode === "plan") {
        throw new ToolError(
          "Only strictly read-only subagent types (such as 'research') are available in plan mode.",
        );
      } else {
        throw new ToolError("The session's mode is not known yet.");
      }
    }
    // Validate optional same-quota-group model override and Orchestrator acceptance
    // grant before opening any native session.
    const orchestratorAccepted = this.isOrchestratorAccepted();
    const modelOverride = resolveModelOverride(setup, model, {
      orchestratorAccepted,
    });
    const effectiveChildModel =
      modelOverride?.requestedModel ??
      setup.config.get("model")?.params?.modelId ??
      setup.config.get("option:model")?.params?.value ??
      setup.model?.currentValue;
    if (isOrchestratorModel(effectiveChildModel) && !orchestratorAccepted) {
      throw new ToolError(
        `Orchestrator model "${effectiveChildModel}" requires an explicit (account_id, agy_build) acceptance grant for child subagent replay.`,
      );
    }
    if (proxy.isModelCatalogStale?.(effectiveChildModel)) {
      throw new ToolError(
        "Antigravity lost the selected model from its local catalog (MODEL_NOT_FOUND); the worker must restart before reusing this model.",
      );
    }
    const group = this.group(parentId);
    group.started += 1;
    // Latched whatever the child settles to: its traffic shares the log.
    parentTurn.subagents = true;
    const epoch = group.epoch;
    const trimmedRole =
      typeof role === "string" && role.trim() ? role.trim().slice(0, 80) : undefined;
    const title = titleOf(trimmedRole || description, prompt);
    const childPolicy = Object.freeze({
      isSubagent: true,
      readOnly: !def.enableWriteTools,
      allowMcp: def.enableMcpTools,
    });
    const child = {
      id: undefined,
      parent: parentId,
      parentTurn,
      epoch,
      title,
      role: trimmedRole,
      definition: def,
      policy: childPolicy,
      effectiveModel: effectiveChildModel,
      prompt,
      compaction: isCompactionPrompt([{ type: "text", text: prompt }]),
      state: "starting",
      reopening: false,
      reopenToken: undefined,
      reopenCancelled: false,
      activeAttempt: undefined,
      announced: false,
      text: "",
      messageId: undefined,
      terminalNotice: undefined,
      report: "",
      error: undefined,
      stopReason: undefined,
      cancelled: false,
      keepIdleOnCancel: false,
      lastOutcomeState: undefined,
      replied: false,
      closed: false,
      replayed: false,
      channel: undefined,
      cursor: undefined,
      killTimer: undefined,
      facadeCleanup: undefined,
      stepAutoRetries: 0,
      turnCount: 1,
      lastUsedAt: Date.now(),
      settled: undefined,
      done: undefined,
    };
    child.done = new Promise((done) => {
      child.settled = done;
    });
    // The turn that may start this child is still the one that asked, and
    // its mode still allows a subagent (a mode switch may begin meanwhile).
    const check = () => {
      if (
        child.cancelled ||
        group.epoch !== epoch ||
        proxy.turns.get(parentId) !== parentTurn ||
        parentTurn.cancelled ||
        parentTurn.closed ||
        parentTurn.uncertain !== undefined ||
        facadeTurn?.cancelled ||
        facadeTurn?.ended ||
        facadeTurn?.uncertain !== undefined ||
        signal?.aborted
      ) {
        throw new ToolError(TURN_ENDED);
      }
      if (typeof decision?.confirm === "function" && !decision.confirm()) {
        throw new ToolError(MODE_CHANGED);
      }
      const now = proxy.effectiveMode(parentId);
      if (!isUnrestrictedMode(now) && !(now === "plan" && strictlyReadOnly)) {
        throw new ToolError(MODE_CHANGED);
      }
      if (proxy.isModelCatalogStale?.(child.effectiveModel)) {
        throw new ToolError(
          "Antigravity lost the selected model from its local catalog (MODEL_NOT_FOUND); the worker must restart before reusing this model.",
        );
      }
    };
    const placeholder = `starting-${randomUUID()}`;
    group.ids.add(placeholder);
    this.children.set(placeholder, child);
    const abandon = () => {
      group.ids.delete(placeholder);
      this.children.delete(placeholder);
    };
    let runtime;
    let nativeId;
    try {
      runtime = await proxy.runtime;
      check();
      child.channel = runtime.newChannel(childPolicy);
      const created = await this.request("session/new", {
        cwd: setup.cwd,
        mcpServers: [runtime.mcpServer(child.channel)],
        _meta: {
          antigravity: {
            systemPrompt: {
              append: [childProjection(setup.projection), SUBAGENT_GUIDANCE, def.systemPrompt]
                .filter(Boolean)
                .join("\n\n"),
            },
            // Facade tools keep their exact names under agy 1.5.26+ (see proxy.mjs).
            forceAllToolsEager: true,
          },
        },
      });
      nativeId = created.result?.sessionId;
      if (typeof nativeId !== "string" || !nativeId) {
        nativeId = undefined;
        throw new ToolError(
          `Antigravity could not start the subagent${created.error?.message ? `: ${String(created.error.message).slice(0, 200)}` : "."}`,
        );
      }
      // Checked before the session is bound or registered anywhere.
      check();
      child.id = nativeId;
      abandon();
      group.ids.add(nativeId);
      this.children.set(nativeId, child);
      runtime.bindChannel(child.channel, nativeId);
      runtime.facade.link?.(nativeId, parentId, childPolicy);
      // The child's model as agy itself confirmed it: the new session's
      // configuration, then the full configuration the last replay answered
      // with. A replay whose answer lists no model leaves it unknown.
      let confirmed = modelOption(created.result);
      const replays = [];
      for (const [key, replay] of setup.config.entries()) {
        if (
          modelOverride &&
          (key === "model" ||
            key === "option:model" ||
            key === `option:${setup.model?.id ?? "model"}`)
        ) {
          continue;
        }
        replays.push(replay);
      }
      if (modelOverride) {
        replays.push({ method: modelOverride.method, params: modelOverride.params });
      }
      for (const replay of replays) {
        child.replayed = true;
        confirmed = undefined;
        const reply = await this.request(replay.method, { sessionId: nativeId, ...replay.params });
        if (reply.error !== undefined) {
          throw new ToolError(
            "Antigravity refused the session's model settings for the subagent; nothing was started.",
          );
        }
        confirmed = modelOption(reply.result);
        check();
      }
      if (modelOverride && confirmed?.currentValue !== modelOverride.requestedModel) {
        throw new ToolError(
          `Antigravity did not confirm the requested subagent model "${modelOverride.requestedModel}"; nothing was started.`,
        );
      }
      if (typeof confirmed?.currentValue === "string" && confirmed.currentValue.length > 0) {
        child.effectiveModel = confirmed.currentValue;
      }
      child.cursor = await runtime.evidence.mark();
      check();
      child.state = "running";
      child.announced = true;
      this.announce(child, {
        title,
        description: "Antigravity subagent",
        capabilities: { cancel: {} },
        state: { state: "running" },
      });
      proxy.client({
        jsonrpc: "2.0",
        method: "session/update",
        params: {
          sessionId: parentId,
          update: {
            sessionUpdate: "session_message",
            messageId: `cowboy-subagent-${nativeId}`,
            senderSessionId: parentId,
            recipientSessionId: nativeId,
            recipientMessageId: `cowboy-subagent-${nativeId}`,
            content: [{ type: "text", text: prompt }],
          },
        },
      });
      proxy.turns.set(nativeId, this.childTurn(nativeId, prompt));
      proxy.noteConcurrentTurn?.(nativeId);
      runtime.facade.beginTurn(nativeId);
      // The one model label the worker gets for a replayed child, and only
      // when it is confirmed. A child nothing was replayed onto also gets
      // agy's own updates, which describe the unchanged default.
      const publish = () => {
        if (confirmed === undefined) return;
        proxy.client({
          jsonrpc: "2.0",
          method: "session/update",
          params: {
            sessionId: nativeId,
            update: { sessionUpdate: "config_option_update", configOptions: [confirmed] },
          },
        });
      };
      // A child nothing was replayed onto hears agy's own updates from here.
      if (!child.replayed) this.configFence.delete(nativeId);
      // The worker knows the child now: what `agy` sent while it opened.
      this.release(nativeId, publish);
      // A prompt has no timeout of its own: it ends when the turn does.
      this.dispatchPrompt(child, runtime, [{ type: "text", text: prompt }]);
      return nativeId;
    } catch (error) {
      abandon();
      const text = String(error?.message ?? error).slice(0, 200);
      if (nativeId !== undefined && child.id === undefined) {
        // `agy` opened a session this start never registered.
        this.closeById(nativeId);
      }
      if (child.id === undefined) {
        // A reservation belongs to the turn that made it.
        if (group.epoch === epoch) group.started -= 1;
        if (child.channel !== undefined) runtime?.unbindChannel?.(child.channel);
        child.state = "failed";
        child.error = text;
        child.settled();
      } else if (RUNNING.has(child.state)) {
        // It exists natively but never ran: close it and its row.
        const failedTurn = proxy.turns.get(child.id);
        proxy.planGate?.clearTurn(child.id, failedTurn);
        proxy.clearStaleReplayTools?.(child.id, failedTurn);
        proxy.turns.delete(child.id);
        this.discardOpening(child.id);
        this.finishChild(child, "failed", { stopReason: "error", error: text });
      }
      if (error instanceof ToolError) throw error;
      throw new ToolError(`Could not start the subagent: ${text}`);
    }
  }

  /** The proxy's turn record of a child: what detection and settlement read. */
  childTurn(id, prompt) {
    return {
      id,
      child: true,
      attempt: Symbol("attempt"),
      uncertain: undefined,
      violation: undefined,
      cancelled: false,
      closed: false,
      tools: new Map(),
      prompt,
      said: "",
      evidence: [],
      bytes: 0,
      recorded: new Set(),
      structured: undefined,
    };
  }

  /** A `subagent_update` of `child` on its parent's transcript. */
  announce(child, fields) {
    this.proxy.client({
      jsonrpc: "2.0",
      method: "session/update",
      params: {
        sessionId: child.parent,
        update: {
          sessionUpdate: "subagent_update",
          sessionId: child.id,
          ...fields,
          _meta: { cowboy: { assignment_generation: child.turnCount ?? 1 } },
        },
      },
    });
  }

  /**
   * Keep what a child says as its report: the text since its last tool call.
   * `agy`'s own status lines are not part of it.
   */
  collect(params) {
    const child = this.children.get(params?.sessionId);
    if (!child || !RUNNING.has(child.state)) return;
    const update = params.update;
    switch (update?.sessionUpdate) {
      case "tool_call":
        child.text = "";
        child.messageId = undefined;
        child.terminalNotice = undefined;
        break;
      case "tool_call_update":
        child.terminalNotice = undefined;
        break;
      case "agent_message_chunk": {
        const warning = parseAgyWarningEnvelope(update);
        if (warning) {
          if (warning.unparseable) {
            child.terminalNotice = UNPARSEABLE_AGY_WARNING;
          } else {
            const notice = agyNotice(update);
            if (!notice || !isRetryAgyNotice(notice)) {
              child.terminalNotice = warning.status;
            }
          }
          break;
        }
        if (update.content?.type !== "text") break;
        const text = update.content.text;
        if (typeof text !== "string") break;
        if (text.trim().length > 0) child.terminalNotice = undefined;
        const own = typeof update.messageId === "string" ? update.messageId : undefined;
        if (own !== undefined && own !== child.messageId) {
          child.text = "";
          child.messageId = own;
        }
        if (child.text.length < LIMITS.subagentReportChars) child.text += text;
        break;
      }
      default:
    }
  }

  /** Whether the parent's current mode (including pending switches) still allows `child` to run. */
  modeAllowsChild(child) {
    const mode = this.proxy.effectiveMode?.(child.parent);
    const strictlyReadOnly = Boolean(
      child.definition && !child.definition.enableWriteTools && !child.definition.enableMcpTools,
    );
    return isUnrestrictedMode(mode) || (mode === "plan" && strictlyReadOnly);
  }

  /** Dispatch one native `session/prompt` on `child` with attempt-bound end-of-attempt fencing. */
  dispatchPrompt(child, runtime, promptBlocks) {
    const { proxy } = this;
    const nativeId = child.id;
    proxy.noteConcurrentTurn?.(nativeId);
    const attempt = Symbol("child-attempt");
    const expectedTurn = proxy.turns.get(nativeId);
    child.activeAttempt = attempt;
    if (proxy.directNative) pinDirectNativeActivity(proxy, child.parent);
    this.request(
      "session/prompt",
      { sessionId: nativeId, prompt: promptBlocks },
      null,
      // Synchronously: agy answered this exact attempt, so the child closes
      // its turn, fences its facade immediately, retires pending permissions
      // and UI bindings, and disarms the stop watchdog.
      () => {
        if (child.activeAttempt !== attempt) return;
        child.replied = true;
        clearTimeout(child.killTimer);
        child.killTimer = undefined;
        const childTurn = proxy.turns.get(nativeId);
        if (childTurn && (expectedTurn === undefined || childTurn === expectedTurn)) {
          childTurn.closed = true;
          proxy.retirePermissions?.({
            sessionId: nativeId,
            turn: childTurn,
            reason: "The subagent finished.",
          });
          proxy.planGate?.clearTurn(nativeId, childTurn);
          proxy.clearResults?.(nativeId, childTurn);
        }
        child.facadeCleanup ??= Promise.resolve(
          (proxy.facade ?? runtime.facade)?.endTurn(nativeId),
        ).catch(() => ({ ok: false, unresolved: "cleanup_error" }));
      },
    )
      .then((message) => {
        if (child.activeAttempt !== attempt) return;
        return this.settle(child, message, attempt);
      })
      .catch((error) => {
        if (child.activeAttempt !== attempt) return;
        const failedTurn = proxy.turns.get(nativeId);
        if (failedTurn && (expectedTurn === undefined || failedTurn === expectedTurn)) {
          proxy.clearStaleReplayTools?.(nativeId, failedTurn);
          proxy.turns.delete(nativeId);
        }
        this.finishChild(child, "failed", {
          stopReason: "error",
          error: String(error?.message ?? error).slice(0, 200),
        });
      });
  }

  /** The child's prompt ended: classify it and settle its row and waiters. */
  async settle(child, message, attempt = child.activeAttempt) {
    const { proxy } = this;
    if (child.activeAttempt !== attempt || !RUNNING.has(child.state)) return;
    const turn = proxy.turns.get(child.id);
    proxy.planGate?.clearTurn(child.id, turn);
    // Fenced first, as for any ending turn: join the synchronous endTurn
    // started when agy answered (or start it now if not yet running).
    await (child.facadeCleanup ??
      proxy.facade.endTurn(child.id).catch(() => ({ ok: false, unresolved: "cleanup_error" })));
    const runtime = await proxy.runtime;
    const settled = await runtime.evidence
      .settle(child.cursor, child.id, message.result?.stopReason)
      .catch(() => ({
        class: "ok",
        successes: 0,
        barrier: false,
        prompts: 0,
        dispatches: 0,
        transient: 0,
        refusals: [],
      }));
    // Any anchored local model-catalog miss observed in the shared `agy` log
    // indicates the process-wide catalog cache is stale: latch immediately
    // after settle resolves BEFORE child ownership checks so a timed-out or
    // retired child never discards process-wide catalog staleness (R4-#18).
    const observedCatalogMisses = observedCatalogMissesFor(settled);
    for (const miss of observedCatalogMisses) {
      proxy.markModelCatalogStale?.(miss.modelKey, undefined, {
        missingPlanModel: miss.missingPlanModel === true,
      });
    }
    const clearTurn = () => {
      if (proxy.turns.get(child.id) === turn) {
        proxy.clearStaleReplayTools?.(child.id, turn);
        proxy.turns.delete(child.id);
      }
    };
    if (child.activeAttempt !== attempt || !RUNNING.has(child.state)) {
      clearTurn();
      return;
    }
    const violation = turn?.violation;
    // The parent's reply carries the worst of what its children settled to.
    if (settled.class !== "ok") (child.parentTurn.childBackends ??= []).push(settled);
    if (violation !== undefined) {
      clearTurn();
      return this.finishChild(child, "failed", {
        stopReason: "error",
        error: "a built-in Antigravity tool ran despite Matrix's gate",
      });
    }
    if (settled.class !== "ok") {
      clearTurn();
      this.finishChild(child, "failed", {
        stopReason: "error",
        error: this.refusalText(settled.class),
      });
      // The account is refusing: nothing more is sent from this turn.
      return this.endParent(child.parent);
    }
    const stepFailure = terminalStepFailureFor(settled);
    const observedStepFailures = observedStepFailuresFor(settled);
    const localCatalogMiss = observedCatalogMisses.find((miss) =>
      noticeMatchesStepFailure(child.terminalNotice, miss),
    );
    if (localCatalogMiss !== undefined) {
      if (child.cancelled || turn?.cancelled || message.result?.stopReason === "cancelled") {
        clearTurn();
        return this.finishChild(child, "cancelled", { stopReason: "cancelled" });
      }
      clearTurn();
      return this.finishChild(child, "failed", {
        stopReason: "error",
        error: stepFailureText(localCatalogMiss),
      });
    }
    if (message.error !== undefined) {
      clearTurn();
      const text = String(
        message.error?.message ?? "Antigravity ended the subagent with an error",
      ).slice(0, 300);
      return this.finishChild(child, "failed", { stopReason: "error", error: text });
    }
    if (child.cancelled || turn?.cancelled || message.result?.stopReason === "cancelled") {
      clearTurn();
      return this.finishChild(child, "cancelled", { stopReason: "cancelled" });
    }
    // Subagents always share `agy`'s process log with their active parent turn
    // (and potentially concurrent siblings), and `agy` emits no provider-owned
    // session-scoped failure event (`agyNotice` is parsed from ordinary text).
    // Decline automatic recovery in concurrent sessions and fail cleanly when a
    // warning is corroborated by anchored log failure evidence.
    if (message.result?.stopReason === "end_turn") {
      if (
        stepFailure !== undefined &&
        noticeMatchesStepFailure(child.terminalNotice, stepFailure)
      ) {
        clearTurn();
        return this.finishChild(child, "failed", {
          stopReason: "error",
          error: stepFailureText(stepFailure),
        });
      }
      if (child.terminalNotice !== undefined && observedStepFailures.length > 0) {
        const matched = observedStepFailures.find((failure) =>
          noticeMatchesStepFailure(child.terminalNotice, failure),
        );
        clearTurn();
        return this.finishChild(child, "failed", {
          stopReason: "error",
          error: matched
            ? stepFailureText(matched)
            : "Antigravity ended the subagent after a backend warning.",
        });
      }
    }
    clearTurn();
    return this.finishChild(child, "completed", {
      stopReason: message.result?.stopReason ?? "end_turn",
    });
  }

  /** Invalidate any in-flight `reopen()` reservation on `child`. */
  invalidateReopen(child) {
    if (!child) return;
    child.reopenToken = undefined;
    if (child.reopening) {
      child.reopening = false;
      child.reopenCancelled = true;
      child.cancelled = true;
    }
  }

  /** Whether any subagent across any parent is currently starting, running, or reopening. */
  hasAnyLive() {
    for (const child of this.children.values()) {
      if (RUNNING.has(child.state) || child.reopening) return true;
    }
    return false;
  }

  /** End `child` for good, or park it `idle` when a Tier A turn finishes cleanly. */
  finishChild(child, state, { stopReason, error } = {}) {
    this.invalidateReopen(child);
    if (child.id !== undefined) {
      this.proxy.retirePermissions?.({ sessionId: child.id, reason: "The subagent ended." });
      this.proxy.planGate?.clearTurn(child.id);
      this.proxy.clearStaleReplayTools?.(child.id);
      this.proxy.clearResults?.(child.id);
    }
    if (!RUNNING.has(child.state)) return;
    clearTimeout(child.killTimer);
    child.killTimer = undefined;
    child.stopReason = stopReason;
    child.error = error;
    child.report = bounded(child.text.trim(), LIMITS.subagentReportChars);
    if (
      (state === "completed" || (state === "cancelled" && child.keepIdleOnCancel)) &&
      child.id !== undefined &&
      !child.closed
    ) {
      child.keepIdleOnCancel = false;
      child.lastOutcomeState = state;
      child.state = "idle";
      child.lastUsedAt = Date.now();
      if (child.announced) {
        const idle = {
          state: "idle",
          stopReason: stopReason ?? (state === "cancelled" ? "cancelled" : "end_turn"),
        };
        this.announce(child, { capabilities: { cancel: null }, state: idle });
      }
      child.settled();
      this.evictIdle(child.parent);
      this.prune();
      if (this.proxy.directNative) settleDirectNativeActivity(this.proxy, child.parent);
      return;
    }
    child.keepIdleOnCancel = false;
    child.lastOutcomeState = state;
    child.state = state;
    if (child.id !== undefined) {
      if (child.announced) {
        const idle = { state: "idle", stopReason: stopReason ?? "end_turn" };
        if (error !== undefined) idle.error = { code: -32603, message: error };
        this.announce(child, { capabilities: { cancel: null }, state: idle });
      }
      this.closeNative(child);
      this.retire(child);
    }
    child.settled();
    this.prune();
    if (this.proxy.directNative) settleDirectNativeActivity(this.proxy, child.parent);
  }

  /** Evict oldest idle Tier A children of `parentId` beyond `MAX_IDLE_CHILDREN`. */
  evictIdle(parentId) {
    const group = this.groups.get(parentId);
    if (!group) return;
    const idles = [...group.ids]
      .map((id) => this.children.get(id))
      .filter((child) => child?.state === "idle" && !child.reopening)
      .sort((a, b) => (a.lastUsedAt ?? 0) - (b.lastUsedAt ?? 0));
    const excess = idles.length - MAX_IDLE_CHILDREN;
    for (const evicted of idles.slice(0, Math.max(0, excess))) {
      this.invalidateReopen(evicted);
      evicted.state = "completed";
      this.closeNative(evicted);
      this.retire(evicted);
    }
  }

  /**
   * Revoke what a settled child held: its facade channel (a later call on it
   * finds nothing), its facade session and its mode and call bookkeeping.
   */
  retire(child) {
    this.invalidateReopen(child);
    const { proxy } = this;
    proxy.modes.delete(child.id);
    proxy.waiting?.delete(child.id);
    this.discardOpening(child.id);
    Promise.resolve(proxy.runtime).then(
      (runtime) => {
        runtime.unbindChannel?.(child.channel);
        runtime.facade.forgetSession?.(child.id);
      },
      () => {},
    );
  }

  /**
   * Best effort: `agy` keeps its conversation on disk, only the live session
   * goes.
   */
  closeNative(child) {
    this.invalidateReopen(child);
    if (child.id === undefined || child.closed) return;
    child.closed = true;
    this.closeById(child.id);
  }

  closeById(id, strict = false) {
    this.request("session/close", { sessionId: id }, 5000)
      .then((reply) => {
        if (strict && reply.error !== undefined) throw new Error("close refused");
        // Closed: agy emits nothing more for it, so its fence entry can go.
        if (reply.error === undefined) this.configFence.delete(id);
      })
      .catch(() => {
        // A session that never ran a prompt does nothing, but one `agy` will
        // not close after a failed start is not left unreconciled.
        if (strict) this.terminate("a late subagent session could not be closed");
      })
      .finally(() => this.discardOpening(id));
  }

  /**
   * Forget the oldest settled children beyond what a later wait can need.
   * Children settled during a parent's currently active turn stay retrievable
   * until that turn finishes, then `finish()` prunes them down to `MAX_KEPT`.
   */
  prune() {
    let idleCount = 0;
    const settled = [...this.children].filter(([, child]) => {
      if (RUNNING.has(child.state)) return false;
      if (child.state === "idle") {
        idleCount += 1;
        return false;
      }
      const group = this.groups.get(child.parent);
      const activeInCurrentTurn =
        group !== undefined && child.epoch === group.epoch && this.proxy.turns.has(child.parent);
      return !activeInCurrentTurn;
    });
    const keepTerminal = Math.max(0, MAX_KEPT - idleCount);
    for (const [id, child] of settled.slice(0, Math.max(0, settled.length - keepTerminal))) {
      this.children.delete(id);
      this.groups.get(child.parent)?.ids.delete(id);
    }
  }

  /** `child` as the model sees it. */
  outcome(child) {
    if (RUNNING.has(child.state)) return { state: "running" };
    if (child.state === "idle") {
      return {
        state: child.lastOutcomeState ?? "completed",
        report: child.report,
        error: undefined,
      };
    }
    return { state: child.state, report: child.report, error: child.error };
  }

  /** Send a follow-up turn to an `idle` Tier A child, keeping its conversation context. */
  async reopen(
    parentId,
    id,
    message,
    { parentFacadeTurn = undefined, decision = undefined, signal = undefined } = {},
  ) {
    const { proxy } = this;
    const child = this.owned(parentId, id);
    const def = child.definition;
    if (
      proxy.directNative &&
      childConfinement({ write: def.enableWriteTools, mcp: def.enableMcpTools }).fs ===
        "read_only_separate"
    ) {
      throw new ToolError("child_confinement_unavailable");
    }
    if (RUNNING.has(child.state) || child.reopening) {
      throw new ToolError(
        `Subagent ${id} is currently running; wait for it or stop it before sending another message.`,
      );
    }
    if (child.state !== "idle" || child.closed) {
      throw new ToolError(`Subagent ${id} is closed and cannot receive follow-up messages.`);
    }
    if (proxy.isModelCatalogStale?.(child.effectiveModel)) {
      throw new ToolError(
        "Antigravity lost the selected model from its local catalog (MODEL_NOT_FOUND); the worker must restart before reusing this model.",
      );
    }
    const parentTurn = proxy.turns.get(parentId);
    const facadeTurn = parentFacadeTurn ?? proxy.facade?.sessions?.get(parentId)?.turn;
    if (
      !parentTurn ||
      parentTurn.cancelled ||
      parentTurn.closed ||
      parentTurn.uncertain !== undefined ||
      facadeTurn?.cancelled ||
      facadeTurn?.ended ||
      facadeTurn?.uncertain !== undefined ||
      signal?.aborted
    ) {
      throw new ToolError("Subagents can only receive messages inside a running turn.");
    }
    const strictlyReadOnly = Boolean(
      child.definition && !child.definition.enableWriteTools && !child.definition.enableMcpTools,
    );
    const mode = proxy.effectiveMode(parentId);
    if (!isUnrestrictedMode(mode) && !(mode === "plan" && strictlyReadOnly)) {
      if (mode === "plan") {
        throw new ToolError(
          "Only strictly read-only subagents can receive follow-up messages in plan mode.",
        );
      }
      throw new ToolError("The session's mode is not known yet.");
    }
    if (typeof decision?.confirm === "function" && !decision.confirm()) {
      throw new ToolError(MODE_CHANGED);
    }
    // Synchronously reserve the child with a cancellable token before the first
    // await so concurrent follow-ups, Stop, Kill, or retirement cannot race it.
    const group = this.group(parentId);
    const epoch = group.epoch;
    const reopenToken = Symbol("reopen");
    child.reopening = true;
    this.proxy.noteConcurrentTurn?.(child.id);
    child.reopenToken = reopenToken;
    child.reopenCancelled = false;
    const assertReopenValid = () => {
      if (
        this.children.get(id) !== child ||
        child.parent !== parentId ||
        child.state !== "idle" ||
        child.closed ||
        child.reopenToken !== reopenToken ||
        child.reopenCancelled ||
        group.epoch !== epoch ||
        proxy.turns.get(parentId) !== parentTurn ||
        parentTurn.cancelled ||
        parentTurn.closed ||
        parentTurn.uncertain !== undefined ||
        facadeTurn?.cancelled ||
        facadeTurn?.ended ||
        facadeTurn?.uncertain !== undefined ||
        signal?.aborted
      ) {
        throw new ToolError(TURN_ENDED);
      }
      if (
        !this.modeAllowsChild(child) ||
        (typeof decision?.confirm === "function" && !decision.confirm())
      ) {
        throw new ToolError(MODE_CHANGED);
      }
      if (proxy.isModelCatalogStale?.(child.effectiveModel)) {
        throw new ToolError(
          "Antigravity lost the selected model from its local catalog (MODEL_NOT_FOUND); the worker must restart before reusing this model.",
        );
      }
    };
    try {
      const runtime = await proxy.runtime;
      assertReopenValid();
      const cursor = await runtime.evidence.mark();
      assertReopenValid();
      // Complete Tier A reopen reset (§4.3).
      child.reopening = false;
      child.reopenToken = undefined;
      child.reopenCancelled = false;
      clearTimeout(child.killTimer);
      child.killTimer = undefined;
      child.parentTurn = parentTurn;
      child.epoch = group.epoch;
      parentTurn.subagents = true;
      child.state = "running";
      child.cancelled = false;
      child.keepIdleOnCancel = false;
      child.lastOutcomeState = undefined;
      child.replied = false;
      child.text = "";
      child.messageId = undefined;
      child.terminalNotice = undefined;
      child.compaction = isCompactionPrompt([{ type: "text", text: message }]);
      child.report = "";
      child.error = undefined;
      child.stopReason = undefined;
      child.facadeCleanup = undefined;
      child.stepAutoRetries = 0;
      child.cursor = cursor;
      child.turnCount = (child.turnCount ?? 1) + 1;
      child.lastUsedAt = Date.now();
      child.done = new Promise((done) => {
        child.settled = done;
      });
      runtime.facade.relinkParentTurn?.(child.id, parentId, facadeTurn);
      this.announce(child, {
        capabilities: { cancel: {} },
        state: { state: "running" },
      });
      const messageId = `cowboy-subagent-${child.id}-t${child.turnCount}`;
      proxy.client({
        jsonrpc: "2.0",
        method: "session/update",
        params: {
          sessionId: parentId,
          update: {
            sessionUpdate: "session_message",
            messageId,
            senderSessionId: parentId,
            recipientSessionId: child.id,
            recipientMessageId: messageId,
            content: [{ type: "text", text: message }],
          },
        },
      });
      proxy.turns.set(child.id, this.childTurn(child.id, message));
      proxy.noteConcurrentTurn?.(child.id);
      runtime.facade.beginTurn(child.id);
      this.dispatchPrompt(child, runtime, [{ type: "text", text: message }]);
      return child.id;
    } finally {
      if (child.reopenToken === reopenToken) {
        child.reopening = false;
        child.reopenToken = undefined;
        child.reopenCancelled = false;
      }
    }
  }

  /** List live (`starting`/`running`) and reusable (`idle`) Tier A children of `parentId`. */
  listLocal(parentId) {
    const group = this.groups.get(parentId);
    if (!group) return [];
    const items = [];
    for (const id of group.ids) {
      const child = this.children.get(id);
      if (!child || child.id === undefined) continue;
      if (!RUNNING.has(child.state) && child.state !== "idle") continue;
      items.push({
        subagent_id: child.id,
        type_name: child.definition?.name ?? "self",
        role: child.role ?? child.title,
        state: child.state,
        workspace: "inherit",
        tier: "in-turn",
        turns: child.turnCount ?? 1,
      });
    }
    return items;
  }

  /** Inspect one Tier A child owned by `parentId`. */
  statusLocal(parentId, id) {
    const child = this.children.get(id);
    if (!child || child.parent !== parentId || child.id === undefined) return undefined;
    return {
      subagent_id: child.id,
      type_name: child.definition?.name ?? "self",
      role: child.role ?? child.title,
      state: child.state,
      workspace: "inherit",
      tier: "in-turn",
      turns: child.turnCount ?? 1,
      report: child.report || undefined,
      error: child.error,
    };
  }

  /** Permanently terminate one Tier A child (running or idle). */
  async kill(parentId, id) {
    const child = this.owned(parentId, id);
    this.invalidateReopen(child);
    child.keepIdleOnCancel = false;
    if (RUNNING.has(child.state)) {
      await this.cancelChild(child);
      await Promise.race([child.done, pause(this.settleMs + 1000)]);
    }
    if (child.state === "idle" || !child.closed) {
      child.state = "cancelled";
      this.closeNative(child);
      this.retire(child);
    }
    return id;
  }

  /** Permanently terminate all running and idle Tier A children of `parentId`. */
  async killAll(parentId) {
    const group = this.groups.get(parentId);
    if (!group) return [];
    const targets = [...group.ids]
      .map((id) => this.children.get(id))
      .filter((child) => child && (RUNNING.has(child.state) || child.state === "idle"));
    const killed = [];
    for (const child of targets) {
      if (child.id !== undefined) {
        await this.kill(parentId, child.id);
        killed.push(child.id);
      } else {
        child.cancelled = true;
      }
    }
    return killed;
  }

  /** Permanently terminate all Tier A children belonging to superseded parent sessions. */
  async retireOtherParents(activeParentId) {
    const otherParents = [...this.groups.keys()].filter((pid) => pid !== activeParentId);
    for (const pid of otherParents) {
      await this.killAll(pid);
      this.groups.delete(pid);
    }
  }

  owned(parentId, id) {
    const child = this.children.get(id);
    if (!child || child.parent !== parentId) throw new ToolError(`No subagent ${String(id)}`);
    return child;
  }

  /** The `Subagent` tool's wait: until `child` ends, `ms` pass or `signal` aborts. */
  async wait(parentId, id, ms, signal) {
    const child = this.owned(parentId, id);
    if (RUNNING.has(child.state) && ms > 0) {
      await Promise.race([child.done, pause(ms, signal)]);
    }
    return this.outcome(child);
  }

  /** The `StopSubagent` tool: cancels the active turn while keeping the child idle for follow-up. */
  async stop(parentId, id) {
    const child = this.owned(parentId, id);
    this.invalidateReopen(child);
    if (RUNNING.has(child.state)) {
      child.keepIdleOnCancel = true;
      await this.cancelChild(child);
      await Promise.race([child.done, pause(this.settleMs + 1000)]);
    }
    return this.outcome(child);
  }

  /** The owner (or the worker) stopped a child's session: it admits nothing more. */
  cancelled(sessionId) {
    const child = this.children.get(sessionId);
    if (child) {
      this.invalidateReopen(child);
      child.cancelled = true;
      this.proxy.abortStepRetryWaiters?.(child.id);
    }
  }

  /** The worker's cancel of a child was forwarded to `agy`: the watchdog starts. */
  nativeCancelled(sessionId) {
    const child = this.children.get(sessionId);
    if (child) this.armKill(child);
  }

  /**
   * `agy` has `settleMs`, from the moment the cancel reached it, to answer a
   * stopped child's prompt; if it does not, nothing can show that native work
   * stopped, so the unit's `agy` is ended. An answer disarms it at once.
   */
  armKill(child) {
    child.cancelled = true;
    if (child.killTimer !== undefined || child.replied) return;
    const armedAttempt = child.activeAttempt;
    child.killTimer = setTimeout(() => {
      if (child.activeAttempt !== armedAttempt || !RUNNING.has(child.state) || child.replied) {
        return;
      }
      this.terminate("a subagent did not confirm it stopped");
    }, this.settleMs);
  }

  terminate(reason) {
    this.proxy.log(`ending agy: ${reason}`);
    this.proxy.terminate(reason);
  }

  /**
   * Stop one child: its facade turn is fenced and `agy` is asked to stop in
   * the same tick, so nothing it starts is admitted meanwhile. Its settlement
   * ends the row; without one the unit is ended.
   */
  cancelChild(child) {
    this.invalidateReopen(child);
    if (!RUNNING.has(child.state)) return Promise.resolve();
    child.cancelled = true;
    if (child.id === undefined) return Promise.resolve();
    const turn = this.proxy.turns.get(child.id);
    if (turn) {
      turn.cancelled = true;
      turn.closed = true;
    }
    this.proxy.abortStepRetryWaiters?.(child.id);
    this.proxy.retirePermissions?.({ sessionId: child.id, reason: "The subagent was cancelled." });
    this.proxy.planGate?.clearTurn(child.id, turn);
    const fence = this.proxy.facade?.endTurn(child.id, { cancelled: true });
    this.proxy.agent({ jsonrpc: "2.0", method: "session/cancel", params: { sessionId: child.id } });
    this.armKill(child);
    return Promise.resolve(fence).catch(() => {});
  }

  /** Every running child of `parentId`, a start still opening included. */
  live(parentId) {
    const group = this.groups.get(parentId);
    return group
      ? [...group.ids]
          .map((id) => this.children.get(id))
          .filter((child) => RUNNING.has(child?.state))
      : [];
  }

  /** Invalidate any in-flight `reopen()` reservations owned by `parentId`. */
  invalidateReopens(parentId) {
    const group = this.groups.get(parentId);
    if (!group) return;
    for (const id of group.ids) {
      const child = this.children.get(id);
      if (child?.reopening) this.invalidateReopen(child);
    }
  }

  /** The parent's turn was cancelled: so are its children. */
  async cancelChildren(parentId) {
    this.invalidateReopens(parentId);
    await Promise.all(this.live(parentId).map((child) => this.cancelChild(child)));
  }

  /**
   * Fence `parentId`'s turn at once: its starts still opening see a stale
   * turn, its facade admits nothing more and every child is stopped, all
   * before anything is awaited.
   */
  halt(parentId) {
    const group = this.groups.get(parentId);
    if (group) group.epoch += 1;
    this.invalidateReopens(parentId);
    const turn = this.proxy.turns.get(parentId);
    if (turn) {
      turn.cancelled = true;
      turn.closed = true;
    }
    this.proxy.retirePermissions?.({ sessionId: parentId, reason: "The turn was halted." });
    this.proxy.planGate?.clearTurn(parentId, turn);
    Promise.resolve(this.proxy.facade?.endTurn(parentId, { cancelled: true })).catch(() => {});
    for (const child of this.live(parentId)) this.cancelChild(child);
  }

  /**
   * The parent's turn is ending: stop what still runs and wait for `agy` to
   * confirm. A child it does not confirm ends the unit rather than being
   * reported stopped.
   */
  async finish(parentId) {
    const group = this.groups.get(parentId);
    if (!group) return;
    group.epoch += 1;
    group.started = 0;
    this.invalidateReopens(parentId);
    const running = this.live(parentId);
    if (!running.length) {
      this.prune();
      return;
    }
    await Promise.all(running.map((child) => this.cancelChild(child)));
    await Promise.race([
      Promise.all(running.map((child) => child.done)),
      pause(this.settleMs + 500),
    ]);
    // The native watchdog is the only kill deadline: `agy` that never answered
    // the prompt ends the unit; one that answered gets its own, separate time
    // to settle the child's evidence.
    const silent = running.filter((child) => RUNNING.has(child.state) && !child.replied);
    if (silent.some((child) => child.id !== undefined)) {
      this.terminate("a subagent did not confirm it stopped");
    }
    const answered = running.filter((child) => RUNNING.has(child.state) && child.replied);
    if (answered.length) {
      await Promise.race([
        Promise.all(answered.map((child) => child.done)),
        pause(this.evidenceMs),
      ]);
    }
    for (const child of running.filter((item) => RUNNING.has(item.state))) {
      this.proxy.clearStaleReplayTools?.(child.id);
      this.proxy.turns.delete(child.id);
      this.finishChild(child, "failed", {
        stopReason: "error",
        error: "Antigravity did not confirm the subagent stopped",
      });
      // A start still opening ends through its own stale check.
      if (child.id === undefined) child.settled();
    }
    this.prune();
  }

  /** `agy` is gone: every row still running ends as failed, and idle children are retired. */
  exited() {
    for (const child of [...this.children.values()]) {
      if (child.state === "idle") {
        child.state = "completed";
        child.closed = true;
        this.retire(child);
        continue;
      }
      if (!RUNNING.has(child.state)) continue;
      this.proxy.clearStaleReplayTools?.(child.id);
      this.proxy.turns.delete(child.id);
      this.finishChild(child, "failed", {
        stopReason: "error",
        error: "Antigravity ended before the subagent finished",
      });
      if (child.id === undefined) child.settled();
    }
  }

  /**
   * A child ran a built-in tool the gate should have stopped: the parent's
   * turn ends as a policy violation, so the Controller stops the account.
   */
  violated(sessionId, code) {
    const child = this.children.get(sessionId);
    const parentId = child ? child.parent : sessionId;
    if (child) {
      const parentTurn = this.proxy.turns.get(parentId);
      if (parentTurn && child.parentTurn === parentTurn && parentTurn.violation === undefined) {
        parentTurn.violation = code;
      }
    }
    this.halt(parentId);
    if (child) this.endParent(parentId);
  }

  /**
   * A child's effect was just lost (before the ledger report is awaited): the
   * turn that started it, its other children and its starts are fenced now.
   */
  lost(sessionId, method) {
    const child = this.children.get(sessionId);
    if (child) {
      if (this.proxy.turns.get(child.parent) !== child.parentTurn) return;
      child.parentTurn.uncertain ??= method;
      this.halt(child.parent);
      return;
    }
    const parentTurn = this.proxy.turns.get(sessionId);
    if (!parentTurn) return;
    parentTurn.uncertain ??= method;
    const group = this.groups.get(sessionId);
    if (group) group.epoch += 1;
    this.proxy.retirePermissions?.({
      sessionId,
      reason: "The turn was fenced after an uncertain effect.",
    });
    for (const liveChild of this.live(sessionId)) {
      if (liveChild.state === "starting") liveChild.cancelled = true;
      else this.cancelChild(liveChild);
    }
  }

  /** A child's effect on the target became unknown: the parent's turn ends too. */
  uncertain(sessionId, method) {
    const child = this.children.get(sessionId);
    if (!child) return false;
    // Only the turn that started the child: a late report never ends a later one.
    if (this.proxy.turns.get(child.parent) !== child.parentTurn) return true;
    this.halt(child.parent);
    this.proxy.uncertain(child.parent, method);
    return true;
  }

  /** Stop the parent's turn and every child of it. */
  endParent(parentId) {
    this.halt(parentId);
    this.proxy.agent({ jsonrpc: "2.0", method: "session/cancel", params: { sessionId: parentId } });
  }
}
