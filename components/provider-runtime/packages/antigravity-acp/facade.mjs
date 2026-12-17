// The Cowboy tool facade of an Antigravity account unit (design "Phase 4:
// split execution" and amendments R1-5, R1-10, R1-16, R2-16, R3-17).
//
// `agy` runs on OVH; every workspace tool runs on the session's development
// Machine through the one execution `Connection` the proxy owns. Paths are
// canonicalized on the target; reads reach any file the target user can
// read, as Claude's and Codex's do, and writes are confined to the
// workspace root. That confinement is a guardrail against mistakes, not an
// isolation boundary:
// `RunCommand` already gives the model a shell on the same Machine, and a
// path can change between the check and its use (design "Revision 5
// simplification"). A mutation
// whose reply is lost after it may have been admitted is never retried or
// resolved by observation: the tool reports `outcome unknown` and the proxy
// ends the turn (the worker's trusted ledger records `uncertain_effect`).
// A process the executor itself reports forgotten has ended (evidence rule
// E1, docs/uncertain-effect-recovery.md); that answered request is not a
// lost one.
import { createHash, randomUUID } from "node:crypto";
import { lstat, readFile } from "node:fs/promises";
import { posix } from "node:path";
import { performance } from "node:perf_hooks";

/** Monotonic millisecond clock immune to wall-clock steps (R18-L2). */
const nowMs = () => performance.now();
import { fileURLToPath } from "node:url";
import {
  APPLY,
  applyAgyToolBudget,
  CwdMarkerFilter,
  decodeText,
  ENV_POLICY,
  FILE_BUFFER_DEFAULTS,
  FILE_BUFFERS_DISABLED,
  fileBufferMatcher,
  forgotten,
  formatLineRange,
  notSent,
  imageType,
  INLINE_APPLY,
  inside,
  LIMITS,
  lost,
  missing,
  parsePdfPages,
  READ_ONLY_SUBAGENT_TOOLS,
  Retained,
  RUN_WORKFLOW_TOOL,
  STOP_WORKFLOW_TOOL,
  SUBAGENT_TOOL_NAMES,
  SWARM_BOARD_TOOL,
  SWARM_TOOL,
  SWARM_TOOL_NAMES,
  WORKFLOW_CHILD_TOOL_NAMES,
  WORKFLOW_FINISH_TOOL,
  WORKFLOW_ROOT_TOOL_NAMES,
  WRITABLE_SUBAGENT_TOOLS,
  remoteMessage,
  sha256,
  splice,
  TOOLS,
  ToolError,
  UncertainEffect,
  unknownOutcome,
  unreachable,
  url,
  validFileBufferPolicy,
} from "./facade-tools.mjs";
import {
  isDurableSubagentId,
  killAllDurableSubagents,
  killDurableSubagents,
  listDurableSubagents,
  readDurableSubagent,
  sendDurableSubagentMessage,
  startDurableSubagent,
  stopDurableSubagent,
  syncDurableDefinition,
  waitDurableSubagent,
} from "./subagent-durable.mjs";
import { handleSwarmBoardTool, handleSwarmTool } from "./swarm-durable.mjs";
import {
  handleRunWorkflowTool,
  handleStopWorkflowTool,
  handleWorkflowFinishTool,
} from "./workflow-durable.mjs";
import { MANAGED_FACADE_TOOLS } from "./managed.mjs";
import {
  formatPostEditNote,
  lfSha256,
  PostEditDedupe,
  postEditDedupeKey,
} from "../../post-edit-notes.mjs";
import { planUpdate } from "./presentation.mjs";
import {
  BackgroundCommandInvocations,
  isCommandResponse,
  parseCommandReply,
} from "./background-command-invocations.mjs";

/** MCP tool `_meta` asking agy 1.5.26+ to load a tool eagerly, so the model
 *  calls it by its exact `mcp_<server>_<tool>` name. */
export const ALWAYS_LOAD_META = "antigravity/alwaysLoad";
export function alwaysLoad(tool) {
  return { ...tool, _meta: { ...(tool?._meta ?? {}), [ALWAYS_LOAD_META]: true } };
}

/** The worker endpoint's own request recording an uncertain effect the
 * facade detected (`src/worker_execution/ledger.rs`); never forwarded. */
export const UNCERTAIN_REPORT = "cowboy/uncertainEffect";
/** Thrown ONLY when `beforeSend` refuses a request positively before `socket.send()`. */
class PreDispatchRefusal extends ToolError {}

/** Fixed Cowboy-authored advisory note appended once per root turn on wrap-up hint. */
export const WRAP_UP_NOTE =
  "[Matrix note: the owner asked you to wrap up your current step briefly so they can follow up next.]";

/** The process id prefix of readiness probes (diagnostic only: the worker
 * authorizes the probe from its own state, never from this id). */
export const READINESS_PREFIX = "cowboy-agy-readiness-";

/** Maximum byte length of one JSON apply request fed to `APPLY_STDIN`. */
const MAX_STDIN_APPLY_BYTES = 5 * 1024 * 1024;
/** Private Symbol channel for trusted WriteFile/EditFile post-edit receipts (unforgeable by JSON MCP results). */
const POST_EDIT_META = Symbol("postEditMeta");
/**
 * Exact worker-side `-32000` messages that prove a request was refused before
 * transport admission and MAY be retried on cleanup (never matches `unavailable()` unknown outcomes).
 */
const WORKER_PRE_ADMISSION_MESSAGES = new Set([
  "Execution request capacity reached; this request was not admitted",
  "Execution unavailable; the request was not sent",
]);
/**
 * Exact worker-side `-32000` refusals proving non-admission that must NOT be
 * retried because the session or turn is already fenced (R20-M2).
 */
const WORKER_DEFINITIVE_REFUSAL_MESSAGES = new Set([
  "The session is ending; this request was not admitted",
  "the execution ledger cannot be written; the change was refused",
  "that process belongs to the worker; request refused",
  "no Cowboy turn is running; the process mutation was refused",
  "no Matrix turn is running; the process mutation was refused",
  "no Cowboy turn is running; the filesystem change was refused",
  "no Matrix turn is running; the filesystem change was refused",
  "the turn was cancelled or ended; process start refused",
  "no Cowboy turn is running; process start refused",
  "no Matrix turn is running; process start refused",
]);

function workerNotAdmitted(error) {
  return (
    error?.remote?.code === -32000 &&
    WORKER_PRE_ADMISSION_MESSAGES.has(error.remote.message) &&
    !unknownOutcome(error)
  );
}

function workerDefinitivelyRefused(error) {
  return (
    error?.remote?.code === -32000 &&
    (WORKER_PRE_ADMISSION_MESSAGES.has(error.remote.message) ||
      WORKER_DEFINITIVE_REFUSAL_MESSAGES.has(error.remote.message)) &&
    !unknownOutcome(error)
  );
}

function retryablePreAdmission(error) {
  return notSent(error) || workerNotAdmitted(error);
}
/**
 * Stdin-fed large-edit wrapper: confirms the execution helper exists and execs
 * `apply --request-file -`, which reads one bounded newline-delimited JSON
 * request directly from stdin without creating any scratch payload file.
 */
const APPLY_STDIN = [
  "set -eu",
  '[ -n "${COWBOY_EXECUTION_FILE_HELPER:-}" ] && [ -f "$COWBOY_EXECUTION_FILE_HELPER" ] && [ -x "$COWBOY_EXECUTION_FILE_HELPER" ] || exit 127',
  'exec "$COWBOY_EXECUTION_FILE_HELPER" apply --request-file -',
].join("\n");
/** A publish settled by the file's bytes alone (E1, see `publishOnce`). */
const VERIFIED =
  "the requested content is verified on the target; the write helper's own report was lost";

/** `resolveOnce`: a missing component appeared while it resolved. */
const APPEARED = Symbol("appeared");

/** Shells whose `-c` script is POSIX shell syntax. */
const POSIX_SHELLS = new Set(["sh", "bash", "zsh", "dash", "ksh", "mksh"]);
/** `value` as one single-quoted POSIX shell word. */
const posixLiteral = (value) => `'${value.replaceAll("'", "'\\''")}'`;
/** `value` as one single-quoted fish word. */
const fishLiteral = (value) => `'${value.replaceAll("\\", "\\\\").replaceAll("'", "\\'")}'`;

export {
  inside,
  LIMITS,
  Retained,
  TOOL_NAMES,
  ToolError,
  UncertainEffect,
} from "./facade-tools.mjs";

export class Facade {
  /**
   * @param connection the proxy's execution `Connection`
   * @param root the canonical workspace root on the target
   * @param shell the target user's shell
   * @param onUncertain called with (sessionId, method) when a turn must end
   * @param onLost called with (sessionId, method) at the moment an effect is
   *   lost, before anything is awaited, so a subagent's parent turn and its
   *   other children are fenced at once
   * @param onResult called with (call, result) once a tool call is answered,
   *   before `agy` receives the answer (`call` is `{ sessionId, name, args }`,
   *   one object per call, so a presentation can correlate it)
   * @param onProgress called with (call, text) while `RunCommand` runs: the
   *   output retained so far, at most every `LIMITS.progressMs`
   * @param managed a managed read-only child: only `MANAGED_FACADE_TOOLS`
   *   exist and no extension is ever attached
   */
  constructor(
    connection,
    {
      root,
      shell,
      onUncertain = () => {},
      onLost = () => {},
      onResult = () => {},
      onProgress = () => {},
      onAdmit = () => {},
      authorize = () => ({ allowed: true }),
      managed = false,
      subagentPolicy = undefined,
      swarmPolicy = undefined,
      workflowAgentPolicy = undefined,
      stopConfirmMs = LIMITS.stopConfirmMs,
      publishTimeoutMs = LIMITS.publishTimeoutMs,
      diagnostics = undefined,
      postEditInlineWaitMs = null,
      canaryTrace = false,
      fileBuffersPath = undefined,
      settleMs = LIMITS.settleMs,
      settleAfterMs = LIMITS.settleAfterMs,
      now = nowMs,
    },
  ) {
    this.connection = connection;
    this.now = now;
    this.managed = managed;
    this.subagentPolicy = subagentPolicy;
    this.swarmPolicy = swarmPolicy;
    this.workflowAgentPolicy = workflowAgentPolicy;
    this.stopConfirmMs = stopConfirmMs;
    this.publishTimeoutMs = publishTimeoutMs;
    this.diagnostics = diagnostics;
    this.postEditInlineWaitMs =
      typeof postEditInlineWaitMs === "number" &&
      Number.isFinite(postEditInlineWaitMs) &&
      postEditInlineWaitMs >= 0
        ? postEditInlineWaitMs
        : null;
    this.fileBuffersPath =
      typeof fileBuffersPath === "string" && posix.isAbsolute(fileBuffersPath)
        ? fileBuffersPath
        : undefined;
    this.fileBufferPolicyRead = undefined;
    this.settleMs = settleMs;
    this.settleAfterMs = settleAfterMs;
    this.canaryTrace = Boolean(canaryTrace);
    this.canaryNonce =
      typeof canaryNonce === "string" && canaryNonce.length > 0 ? canaryNonce : undefined;
    this.startWaitMs = 10_000;
    this.root = root;
    this.shell = shell;
    this.onUncertain = onUncertain;
    this.onLost = onLost;
    this.onResult = onResult;
    this.onProgress = onProgress;
    this.onAdmit = onAdmit;
    this.authorize = authorize;
    this.sessions = new Map();
    /** Per canonical path, how often a publish of it became uncertain. */
    this.invalidations = new Map();
    /** Per canonical path serialization locks for WriteFile/EditFile. */
    this.fileLocks = new Map();
    /** Per canonical path count of in-flight writes. */
    this.activeWrites = new Map();
    /** Per canonical path monotonic write dispatch generation. */
    this.writeDispatchGen = new Map();
    /** Per canonical path monotonic committed publish revision. */
    this.committedRevision = new Map();
    /** Per canonical path latest observation generation + raw SHA-256 digest (H-Proxy-3). */
    this.fileObservation = new Map();
    /** Tokenized deduplication of delivered post-edit diagnostic notes. */
    this.postEditDedupe = new PostEditDedupe();
    /** Active `endTurn` promises kept visible to `settled()` even after turn detach. */
    this.activeCleanups = new Set();
    /** Active root `endTurn` command-stop deadlines for shutdown drain budgeting. */
    this.rootCleanupDeadlines = new Set();
    /** Open MCP relay streams (`relayId -> sessionOf`). */
    this.relays = new Map();
    /** Open root (non-subagent) MCP relay notifiers (`relayId -> send`). */
    this.rootRelayNotifiers = new Map();
    this.nextRelayId = 1;
    /** The session's extension tools (`extensions.mjs`), once started. */
    this.extensions = undefined;
    this.backgroundInvocations = new BackgroundCommandInvocations();
    /**
     * The proxy's subagent host (`subagents.mjs`): `start(sessionId, {prompt,
     * description})`, `wait(sessionId, id, ms, signal)` and `stop(sessionId,
     * id)`. Absent until the proxy attaches (and in a managed child).
     */
    this.subagents = undefined;
  }

  /** Canonicalize the binding's workspace root and build the facade. */
  static async create(connection, options = {}) {
    const workspace = connection.descriptor.binding.workspace.cwd;
    const canonical = await connection.call("fs/canonicalize", { path: url(workspace) });
    const root = fileURLToPath(canonical.path);
    const shell = connection.info?.shell?.path;
    if (typeof shell !== "string" || !posix.isAbsolute(shell)) {
      throw new Error("Execution environment has no shell");
    }
    return new Facade(connection, { root, shell, ...options });
  }

  /** Attach or replace the dispatch authorizer (e.g. `AcpProxy`). */
  setAuthorizer(authorize) {
    this.authorize = typeof authorize === "function" ? authorize : () => ({ allowed: true });
  }

  /** Attach or replace the admission hook capturing call turn lifetime for UI binding. */
  setAdmitter(onAdmit) {
    this.onAdmit = typeof onAdmit === "function" ? onAdmit : () => {};
  }

  effectiveChannelPolicy(session, channelPolicy) {
    if (this.subagentPolicy) {
      return {
        isSubagent: true,
        isSwarmWorker: false,
        readOnly: Boolean(this.subagentPolicy.read_only),
        allowMcp: Boolean(this.subagentPolicy.allow_mcp),
      };
    }
    if (this.workflowAgentPolicy) {
      return {
        isSubagent: false,
        isSwarmWorker: false,
        isWorkflowAgent: true,
        readOnly: Boolean(this.workflowAgentPolicy.read_only),
        allowMcp: Boolean(this.workflowAgentPolicy.allow_mcp),
      };
    }
    if (this.swarmPolicy) {
      return {
        isSubagent: false,
        isSwarmWorker: true,
        depth: this.swarmPolicy.depth,
        readOnly: Boolean(this.swarmPolicy.read_only),
        allowMcp: Boolean(this.swarmPolicy.allow_mcp),
      };
    }
    const local = channelPolicy ?? session?.policy;
    if (local?.isSubagent || session?.parent !== undefined) {
      return {
        isSubagent: true,
        isSwarmWorker: false,
        readOnly: Boolean(local?.readOnly),
        allowMcp: local?.allowMcp !== false,
      };
    }
    return undefined;
  }

  tools(channelPolicy = undefined) {
    if (this.managed) {
      // The keeper refuses writes anyway; a managed child is never offered
      // them, and RunCommand's description names no StopCommand.
      return structuredClone(TOOLS)
        .filter((tool) => MANAGED_FACADE_TOOLS.includes(tool.name))
        .map((tool) =>
          tool.name === "RunCommand"
            ? {
                ...tool,
                description:
                  "Run a read-only shell command without network in the workspace root (commands cannot change files). Waits up to wait_seconds (default: until it ends); a command still running returns its command_id, which RunCommand continues. Output keeps at most 256 KiB (head and tail).",
              }
            : tool,
        );
    }
    const policy = this.effectiveChannelPolicy(undefined, channelPolicy);
    if (policy?.isWorkflowAgent) {
      const allowed = policy.readOnly ? READ_ONLY_SUBAGENT_TOOLS : WRITABLE_SUBAGENT_TOOLS;
      const base = structuredClone(TOOLS).filter((tool) => allowed.includes(tool.name));
      base.push(structuredClone(WORKFLOW_FINISH_TOOL));
      const extTools = policy.allowMcp ? (this.extensions?.childTools() ?? []) : [];
      return applyAgyToolBudget(base, extTools, this.extensions);
    }
    if (policy?.isSwarmWorker) {
      const allowed = policy.readOnly ? READ_ONLY_SUBAGENT_TOOLS : WRITABLE_SUBAGENT_TOOLS;
      const base = structuredClone(TOOLS).filter((tool) => allowed.includes(tool.name));
      if (policy.depth === 1) {
        base.push(structuredClone(SWARM_TOOL));
      }
      base.push(structuredClone(SWARM_BOARD_TOOL));
      const extTools = policy.allowMcp ? (this.extensions?.childTools() ?? []) : [];
      return applyAgyToolBudget(base, extTools, this.extensions);
    }
    if (policy?.isSubagent) {
      const allowed = policy.readOnly ? READ_ONLY_SUBAGENT_TOOLS : WRITABLE_SUBAGENT_TOOLS;
      const base = structuredClone(TOOLS).filter((tool) => allowed.includes(tool.name));
      const extTools = policy.allowMcp ? (this.extensions?.childTools() ?? []) : [];
      return applyAgyToolBudget(base, extTools, this.extensions);
    }
    const base = structuredClone(TOOLS);
    if (this.extensions?.supportsSwarm?.() === true) {
      base.push(structuredClone(SWARM_TOOL), structuredClone(SWARM_BOARD_TOOL));
    }
    if (this.extensions?.supportsWorkflows?.() === true) {
      base.push(structuredClone(RUN_WORKFLOW_TOOL), structuredClone(STOP_WORKFLOW_TOOL));
    }
    if (this.extensions?.supportsBackgroundCommands?.() === true) {
      const run = base.find((tool) => tool.name === "RunCommand");
      if (run?.inputSchema?.properties) {
        run.description = `${run.description} Set background:true to run asynchronously across turns on the workspace Machine (timeout_seconds up to 14400; Matrix delivers a [Matrix] completion notice when it exits, and RunCommand(command_id)/StopCommand(command_id) inspect or stop it).`;
        run.inputSchema.properties.background = {
          type: "boolean",
          description:
            "Run asynchronously across turns on the workspace Machine; Matrix delivers a [Matrix] completion notice when it exits (cannot be combined with command_id or wait_seconds)",
        };
        if (run.inputSchema.properties.timeout_seconds) {
          run.inputSchema.properties.timeout_seconds.maximum = 14_400;
        }
      }
    }
    if (this.extensions?.supportsDurableSubagents?.() === true) {
      const sub = base.find((tool) => tool.name === "Subagent");
      const worktrees = this.extensions?.supportsSubagentWorktrees?.() === true;
      if (sub?.inputSchema?.properties) {
        sub.description = `${sub.description}${worktrees ? " Set workspace:'share' or 'branch' for an isolated worktree subagent; combine with background:true to run asynchronously across turns with a [Matrix] completion notice." : ""}`;
        sub.inputSchema.properties.workspace = {
          type: "string",
          enum: worktrees ? ["inherit", "share", "branch"] : ["inherit"],
          description: worktrees
            ? "Workspace mode: 'inherit' (default, in-turn), 'share' (isolated git worktree sharing repo objects), or 'branch' (isolated Git worktree on the Target)"
            : "Workspace mode ('inherit')",
        };
        if (worktrees) {
          sub.inputSchema.properties.background = {
            type: "boolean",
            description:
              "Run across turns in a Target Git worktree; Matrix delivers a completion notice.",
          };
        }
      }
      const stop = base.find((tool) => tool.name === "StopSubagent");
      if (stop?.inputSchema?.properties) {
        stop.inputSchema.properties.expected_target = {
          type: "object",
          description:
            "Required for a durable child. Copy stop_target from ManageSubagents(status).",
          properties: {
            turn_seq: { type: "integer", minimum: 1 },
            delivery_worker_epoch: { type: "string", minLength: 1 },
            delivery_turn_id: { type: "string", minLength: 1 },
          },
          required: ["turn_seq", "delivery_worker_epoch", "delivery_turn_id"],
          additionalProperties: false,
        };
      }
      const send = base.find((tool) => tool.name === "SendSubagentMessage");
      if (worktrees && send?.inputSchema?.properties) {
        send.inputSchema.properties.background = {
          type: "boolean",
          description:
            "For durable subagents: return immediately and deliver a [Matrix] completion notice when it finishes",
        };
      }
    }
    return applyAgyToolBudget(base, this.extensions?.tools() ?? [], this.extensions);
  }

  session(sessionId) {
    let session = this.sessions.get(sessionId);
    if (!session) {
      session = {
        turn: undefined,
        quiescedInflight: new Set(),
        observed: new Map(),
        // Per-session LRU byte cache keyed by (binding, canonicalPath, rawDigest).
        readCache: new Map(),
        readCacheBytes: 0,
        // Persistent working directory for foreground root sessions only (never
        // shared with subagents or managed calls).
        shellCwd: undefined,
        commands: new Map(),
        parent: undefined,
        // The parent's turn that was open when the child started.
        parentTurn: undefined,
        // Relay sockets that were open across an ambiguous turn end; cleared only on verified close.
        ambiguousRelays: new Set(),
        activeCleanup: null,
        reportedUncertain: new Set(),
      };
      this.sessions.set(sessionId, session);
    }
    return session;
  }

  /** `childId` is a subagent of `parentId`: its lost effects end the parent's turn too. */
  link(childId, parentId, policy = undefined) {
    const session = this.session(childId);
    session.parent = parentId;
    session.parentTurn = this.session(parentId).turn;
    session.policy = policy ?? { isSubagent: true, readOnly: false, allowMcp: true };
  }

  /** Re-link an idle Tier A subagent to its parent's current turn on reopen(). */
  relinkParentTurn(childId, parentId, parentFacadeTurn = undefined) {
    const session = this.session(childId);
    session.parent = parentId;
    session.parentTurn = parentFacadeTurn ?? this.session(parentId).turn;
  }

  /**
   * A settled subagent's session is forgotten (its turn already ended): a
   * command whose termination is not yet confirmed keeps it tracked.
   */
  forgetSession(sessionId) {
    const session = this.sessions.get(sessionId);
    if (
      session &&
      !session.turn &&
      !session.activeCleanup &&
      session.commands.size === 0 &&
      session.quiescedInflight.size === 0
    ) {
      session.readCache?.clear();
      session.readCacheBytes = 0;
      this.sessions.delete(sessionId);
    }
  }

  registerRelay(sessionOf, { send, isRoot = false } = {}) {
    const relayId = this.nextRelayId++;
    this.relays.set(relayId, sessionOf);
    if (isRoot && typeof send === "function") {
      this.rootRelayNotifiers.set(relayId, send);
    }
    return relayId;
  }

  unregisterRelay(relayId) {
    this.backgroundInvocations.disconnect(relayId);
    this.relays.delete(relayId);
    this.rootRelayNotifiers.delete(relayId);
    for (const session of this.sessions.values()) {
      session.ambiguousRelays.delete(relayId);
    }
  }

  /** Notify open root MCP relays that `tools/list` capabilities changed. */
  notifyToolsChanged() {
    for (const send of this.rootRelayNotifiers.values()) {
      Promise.resolve(send({ method: "notifications/tools/list_changed" })).catch(() => {});
    }
  }

  /**
   * Sync startup capabilities from live `cowboy_status` once the session's call
   * gateway is active, notifying open root MCP relays if tool schemas changed.
   */
  async syncCapabilities() {
    if (this.managed || this.subagentPolicy || this.swarmPolicy || this.workflowAgentPolicy) {
      return false;
    }
    const changed = await this.extensions?.syncCapabilities?.(this.connection);
    if (changed) {
      this.notifyToolsChanged();
      return true;
    }
    return false;
  }

  markAmbiguousRelays(sessionId) {
    const session = this.session(sessionId);
    if (session.parent !== undefined) return;
    for (const [relayId, sessionOf] of this.relays) {
      let bound;
      try {
        bound = sessionOf();
      } catch {
        bound = undefined;
      }
      if (bound === sessionId || bound === undefined) {
        session.ambiguousRelays.add(relayId);
      }
    }
  }

  hasOpenCommands(sessionId) {
    return (this.sessions.get(sessionId)?.commands.size ?? 0) > 0;
  }

  beginCall(sessionId) {
    const turn = sessionId === undefined ? undefined : this.sessions.get(sessionId)?.turn;
    if (turn) turn.openCalls += 1;
    return turn;
  }

  endCall(turn) {
    if (turn && turn.openCalls > 0) turn.openCalls -= 1;
  }

  detachTurn(sessionId, { cancelled = false, errored = false } = {}) {
    const session = this.sessions.get(sessionId);
    if (!session) return;
    const hadUnsettled =
      (session.turn?.inflight.size ?? 0) > 0 || (session.turn?.openCalls ?? 0) > 0;
    if (session.parent === undefined && (cancelled || errored || hadUnsettled)) {
      this.markAmbiguousRelays(sessionId);
    }
    if (session.turn) {
      this.abortTurnPostEdits(session.turn);
      session.turn.ended = true;
      session.turn = undefined;
    }
  }

  turnUncertain(turn) {
    return turn?.uncertain ?? turn?.parentTurn?.uncertain;
  }

  isTurnClosed(turn) {
    return Boolean(
      !turn || turn.cancelled || turn.ended || turn.parentTurn?.cancelled || turn.parentTurn?.ended,
    );
  }

  beginTurn(sessionId, { wrapUp = null, turnNonce = undefined, workflowTurn = undefined } = {}) {
    const session = this.session(sessionId);
    session.reportedUncertain?.clear();
    const parentTurn = session.parentTurn;
    const turn = {
      sessionId,
      parentTurn,
      cancelled: Boolean(parentTurn?.cancelled || parentTurn?.ended),
      ended: false,
      uncertain: parentTurn?.uncertain,
      reportedUncertain: new Set(),
      wrapUp,
      turnNonce: turnNonce ?? randomUUID(),
      workflowTurn,
      inflight: new Set(),
      openCalls: 0,
      // Aborted when the turn ends or is cancelled: a call waiting on a
      // subagent returns at once instead of holding the end of the turn.
      abort: new AbortController(),
      /** Ready deferred post-edit diagnostic notes (`canonicalFile -> pulled`), drained on the next root tool reply. */
      pendingPostEditNotes: new Map(),
      /** Active background post-edit AbortControllers; never block `endTurn` or Stop. */
      postEditControllers: new Set(),
      /** Active per-file background post-edit controller for superseding edits. */
      postEditFileControllers: new Map(),
    };
    if (turn.cancelled || turn.uncertain !== undefined) turn.abort.abort();
    session.turn = turn;
  }

  /**
   * The turn ended or was cancelled. On every terminal path the turn is
   * fenced first (no new effect is admitted, also by a tool call still
   * running), then its admitted mutations are awaited and its commands
   * stopped. A command whose termination is not confirmed stays tracked.
   */
  async endTurn(sessionId, { cancelled = false, errored = false } = {}) {
    const session = this.session(sessionId);
    const turn = session.turn;
    const isRoot = session.parent === undefined;
    const hadUnsettled = (turn?.inflight.size ?? 0) > 0 || (turn?.openCalls ?? 0) > 0;
    if (isRoot && (cancelled || errored || hadUnsettled)) {
      this.markAmbiguousRelays(sessionId);
    }
    if (turn) {
      this.abortTurnPostEdits(turn);
      turn.cancelled ||= cancelled;
      if (turn.wrapUp) turn.wrapUp.pending = false;
      if (!cancelled) {
        turn.ended = true;
        session.turn = undefined;
      }
      turn.abort?.abort();
    }
    if (session.activeCleanup && (turn === undefined || session.activeCleanup.turn === turn)) {
      if (cancelled && session.activeCleanup.turn) {
        session.activeCleanup.turn.cancelled = true;
      }
      return await session.activeCleanup.promise;
    }
    const confirmMs = isRoot ? this.stopConfirmMs : 5000;
    const startWaitMs = isRoot ? this.startWaitMs : 5000;
    const reportMarginMs = 5000;
    // Combined budget aligns with Controller EXECUTION_FORCE_CANCEL_GRACE (75s =
    // 10s start registration + 60s Stop confirmation + 5s report flush margin).
    const deadlineEntry = isRoot
      ? { deadline: this.now() + startWaitMs + confirmMs + reportMarginMs }
      : undefined;
    if (deadlineEntry) this.rootCleanupDeadlines.add(deadlineEntry);
    const runCleanup = async () => {
      try {
        // Bounded start/publish registration phase (joins detached quiesce work too).
        const startDeadline = this.now() + startWaitMs;
        let inflightTimedOut = false;
        const awaited = new Set();
        while (true) {
          const pending = [...(turn?.inflight ?? []), ...session.quiescedInflight].filter(
            (work) => !awaited.has(work),
          );
          if (pending.length === 0) break;
          const remaining = startDeadline - this.now();
          if (remaining <= 0) {
            inflightTimedOut = true;
            break;
          }
          let timer;
          const timedOut = new Promise((resolve) => {
            timer = setTimeout(() => resolve("timeout"), remaining);
          });
          let outcome;
          try {
            outcome = await Promise.race([
              Promise.allSettled(pending).then(() => "done"),
              timedOut,
            ]);
          } finally {
            clearTimeout(timer);
          }
          if (outcome === "timeout") {
            inflightTimedOut = true;
            break;
          }
          for (const work of pending) awaited.add(work);
        }
        // Run start-timeout uncertainty reporting CONCURRENTLY with stopping
        // known commands under a strict 3s request timeout so reporting can
        // never starve termination or wait 185s on a wedged transport.
        // Both root and child unresolved mutations fence the turn family so
        // child recovery can never overlap an unacknowledged start/publish.
        const startReport = inflightTimedOut
          ? this.reportUncertainBounded(sessionId, turn, "process/start", 3000)
          : Promise.resolve();
        const commands = [...session.commands.values()];
        if (deadlineEntry) {
          if (commands.length > 0) {
            deadlineEntry.deadline = this.now() + confirmMs + reportMarginMs;
          } else {
            this.rootCleanupDeadlines.delete(deadlineEntry);
          }
        }
        let anyUnconfirmed = false;
        await Promise.all([
          startReport,
          ...commands.map(async (command) => {
            clearTimeout(command.timer);
            command.cleaning = (command.cleaning ?? 0) + 1;
            let closed;
            try {
              closed = await this.terminate(command, confirmMs, { retryNotSent: true }).catch(
                () => false,
              );
            } finally {
              command.cleaning -= 1;
            }
            if (closed) this.forget(session, command);
            else {
              anyUnconfirmed = true;
              if (
                !this.closing &&
                command.cleaning === 0 &&
                session.commands.get(command.processId) === command
              ) {
                clearTimeout(command.timer);
                command.timer = setTimeout(() => this.expire(session, command), 5000);
                command.timer.unref?.();
              }
            }
          }),
        ]);
        if (anyUnconfirmed) {
          await this.reportUncertainBounded(sessionId, turn, "process/terminate", 3000);
        }
        const unresolved = inflightTimedOut
          ? "process/start"
          : anyUnconfirmed
            ? "process/terminate"
            : undefined;
        return { ok: unresolved === undefined, unresolved };
      } finally {
        if (deadlineEntry) this.rootCleanupDeadlines.delete(deadlineEntry);
      }
    };
    // Publish the single cleanup promise before any callback or RPC executes so
    // re-entrant cancellation from onLost/onUncertain joins instead of overlapping.
    const cleanup = Promise.resolve().then(runCleanup);
    session.activeCleanup = { turn, promise: cleanup };
    this.activeCleanups.add(cleanup);
    try {
      return await cleanup;
    } finally {
      if (session.activeCleanup?.promise === cleanup) session.activeCleanup = null;
      this.activeCleanups.delete(cleanup);
    }
  }

  /**
   * The proxy is exiting: no new target work starts. Every command's expiry
   * timer stops, so the connection's in-flight requests can drain before it
   * closes (design L1c); a process left running is the keeper's to reap.
   */
  quiesce() {
    this.closing = true;
    this.diagnostics?.close?.();
    for (const session of this.sessions.values()) {
      if (session.turn) {
        session.turn.ended = true;
        session.turn.cancelled = true;
        if (session.turn.wrapUp) session.turn.wrapUp.pending = false;
        // Retain already-admitted inflight work (e.g. file publish / command
        // start) in BOTH session.quiescedInflight (so buffered endTurn awaits it)
        // and activeCleanups (so settled() waits for it before connection close).
        for (const work of session.turn.inflight) {
          session.quiescedInflight.add(work);
          this.activeCleanups.add(work);
          const done = () => {
            session.quiescedInflight.delete(work);
            this.activeCleanups.delete(work);
          };
          work.then(done, done);
        }
        this.abortTurnPostEdits(session.turn);
        session.turn.abort?.abort();
        session.turn = undefined;
      }
      for (const command of session.commands.values()) clearTimeout(command.timer);
    }
  }

  /** Remaining root Stop confirmation budget (ms) for shutdown drain, including report margin. */
  remainingRootStopMs() {
    let maxDeadline = 0;
    for (const entry of this.rootCleanupDeadlines) {
      if (entry.deadline > maxDeadline) maxDeadline = entry.deadline;
    }
    if (maxDeadline === 0) return 0;
    return Math.max(
      0,
      Math.min(this.startWaitMs + this.stopConfirmMs + 10_000, maxDeadline - this.now()),
    );
  }

  /** Report uncertainty with a strict bound and local turn/proxy fallback so
   *  a refused or timed-out report still parks the turn on the trusted worker. */
  async reportUncertainBounded(sessionId, turn, method, timeoutMs = 3000) {
    const session = this.sessions.get(sessionId);
    const reported = turn ? (turn.reportedUncertain ??= new Set()) : session?.reportedUncertain;
    if (reported?.has(method)) return;
    reported?.add(method);
    if (turn) {
      this.fenceLost(turn, method);
    } else if (session?.parentTurn) {
      session.parentTurn.uncertain ??= method;
      try {
        this.onLost(sessionId, method);
      } catch {
        // Turn family still fenced by onUncertain below.
      }
    }
    this.onUncertain(sessionId, method);
    try {
      await Promise.race([
        this.connection.call(UNCERTAIN_REPORT, { method }, { timeoutMs }),
        new Promise((resolve) => setTimeout(resolve, timeoutMs)),
      ]);
    } catch {
      // Proxy already received `onUncertain` and `turn.uncertain` fallback.
    }
  }

  /** Record uncertainty explicitly before closing the execution connection if
   *  shutdown drain timed out while admitted starts or cleanups were still open. */
  async reportUnsettledOnTimeout(timeoutMs = 2000) {
    const unsettledSessions = [...this.sessions.entries()].filter(
      ([, s]) =>
        (s.turn?.inflight.size ?? 0) > 0 || s.quiescedInflight.size > 0 || s.commands.size > 0,
    );
    if (this.activeCleanups.size === 0 && unsettledSessions.length === 0) return;
    for (const [sid, session] of unsettledSessions) {
      if (session.turn) this.fenceLost(session.turn, "process/start");
      this.onUncertain(sid, "process/start");
    }
    try {
      await Promise.race([
        this.connection.call(UNCERTAIN_REPORT, { method: "process/start" }, { timeoutMs }),
        new Promise((resolve) => setTimeout(resolve, timeoutMs)),
      ]);
    } catch {
      // Local turn uncertainty already latched for settleExit.
    }
  }

  /** Explicitly mark one relay ambiguous (e.g. failed response handoff) until socket close. */
  markRelayAmbiguous(sessionId, relayId) {
    if (sessionId === undefined || relayId === undefined) return;
    const session = this.sessions.get(sessionId);
    if (!session || session.parent !== undefined) return;
    if (this.relays.has(relayId)) {
      session.ambiguousRelays.add(relayId);
    }
  }

  /**
   * Wait at most `ms` until every session's admitted turn work (a publish
   * through its verification and report included) settled; `false` when the
   * bound ended the wait.
   */
  async settled(ms) {
    const floorDeadline = this.now() + Math.max(0, ms);
    const awaited = new Set();
    while (true) {
      const work = [
        ...[...this.sessions.values()].flatMap((session) => [
          ...(session.turn?.inflight ?? []),
          ...session.quiescedInflight,
        ]),
        ...this.activeCleanups,
      ].filter((item) => !awaited.has(item));
      if (work.length === 0) return true;
      const allDone = Promise.allSettled(work).then(() => "done");
      while (true) {
        const targetDeadline = Math.max(floorDeadline, this.now() + this.remainingRootStopMs());
        const remaining = targetDeadline - this.now();
        if (remaining <= 0) return false;
        let timer;
        const expired = new Promise((resolve) => {
          timer = setTimeout(() => resolve("timeout"), remaining);
        });
        let outcome;
        try {
          outcome = await Promise.race([allDone, expired]);
        } finally {
          clearTimeout(timer);
        }
        if (outcome === "done") {
          for (const item of work) awaited.add(item);
          break;
        }
        // Re-check root cleanup deadlines in case a late command start registered
        // while waiting and extended its confirmation + report window.
        if (this.remainingRootStopMs() <= 0) return false;
      }
    }
  }

  /** Stop tracking a command whose process is gone. */
  forget(session, command) {
    clearTimeout(command.timer);
    session.commands.delete(command.processId);
  }

  /** Convert canonical absolute target path into a validated workspace-relative POSIX path (R3-M15). */
  relativeWorkspacePath(file) {
    if (typeof file !== "string" || !inside(this.root, file)) return null;
    const rel = posix.relative(this.root, file);
    if (
      !rel ||
      rel === "." ||
      rel === ".." ||
      rel.startsWith("/") ||
      rel.includes("\0") ||
      rel.includes("//") ||
      rel.split("/").some((part) => part === "" || part === "." || part === "..")
    ) {
      return null;
    }
    return rel;
  }

  /** Serialize concurrent WriteFile/EditFile operations on the same canonical file. */
  async withFileLock(file, fn) {
    const prev = this.fileLocks.get(file) ?? Promise.resolve();
    let release;
    const gate = new Promise((resolve) => {
      release = resolve;
    });
    const next = prev.catch(() => {}).then(() => gate);
    this.fileLocks.set(file, next);
    await prev.catch(() => {});
    try {
      return await fn();
    } finally {
      release();
      if (this.fileLocks.get(file) === next) this.fileLocks.delete(file);
    }
  }

  /** Record a file observation generation + raw SHA-256 across reads, conflicts, and publishes (H-Proxy-3). */
  recordFileObservation(file, rawDigest, { forceAdvance = false } = {}) {
    const prev = this.fileObservation.get(file);
    if (
      !forceAdvance &&
      prev !== undefined &&
      typeof rawDigest === "string" &&
      prev.rawDigest === rawDigest
    ) {
      return prev;
    }
    const gen = (prev?.gen ?? 0) + 1;
    const entry = { gen, rawDigest };
    this.fileObservation.set(file, entry);
    return entry;
  }

  /** Synchronous pre-effect authorization guard run immediately before socket.send() (R3-H3, H-Proxy-4). */
  assertAuthorizedBeforeEffect(session, turn, decision, signal, fileCheck = undefined) {
    if (
      this.closing ||
      signal?.aborted ||
      turn.abort?.signal?.aborted ||
      session.turn !== turn ||
      this.isTurnClosed(turn) ||
      this.turnUncertain(turn) !== undefined ||
      (typeof decision?.confirm === "function" && !decision.confirm())
    ) {
      throw new PreDispatchRefusal(
        "The tool request was cancelled because the session's mode or turn changed.",
      );
    }
    if (fileCheck) {
      const { file, path, queuedObserved, queuedInvalidationGen } = fileCheck;
      if ((this.invalidations.get(file) ?? 0) !== queuedInvalidationGen) {
        throw new PreDispatchRefusal(
          `${path} became uncertain since it was read; read it again first.`,
        );
      }
      if (session.observed.get(file) !== queuedObserved) {
        throw new PreDispatchRefusal(`${path} changed since it was read; read it again first.`);
      }
    }
  }

  /** Cancel any in-flight/queued post-edit diagnostics for a turn so Stop/endTurn never waits. */
  abortTurnPostEdits(turn) {
    if (!turn) return;
    if (turn.postEditControllers) {
      for (const controller of turn.postEditControllers) controller.abort();
      turn.postEditControllers.clear();
    }
    turn.postEditFileControllers?.clear();
    turn.pendingPostEditNotes?.clear();
  }

  /** Supersede any in-flight or queued post-edit diagnostics for `file` on a new write. */
  supersedePostEdit(file) {
    for (const session of this.sessions.values()) {
      const turn = session.turn;
      if (!turn) continue;
      const active = turn.postEditFileControllers?.get(file);
      if (active) {
        turn.postEditFileControllers.delete(file);
        turn.postEditControllers?.delete(active);
        active.abort();
      }
      turn.pendingPostEditNotes?.delete(file);
    }
  }

  /**
   * Start a post-edit diagnostic pull. When `postEditInlineWaitMs` is configured,
   * waits at most that bounded budget inline so fast diagnostics ride the edit
   * reply while slow LSP responses continue asynchronously in the background and
   * attach on the next tool reply of the same root attempt (re-verifying `isFresh()`
   * synchronously before delivery). Background pulls are aborted immediately on
   * superseding edits, `endTurn`, `detachTurn`, or `quiesce`, and never delay Stop.
   */
  async startPostEditPull(session, turn, postEditMeta, { signal = undefined } = {}) {
    if (this.postEditInlineWaitMs === null) {
      return await this.pullPostEditNote(session, turn, postEditMeta, { signal });
    }
    if (
      this.managed ||
      !postEditMeta ||
      !session ||
      session.parent !== undefined ||
      !turn ||
      session.turn !== turn ||
      turn.cancelled ||
      turn.ended ||
      turn.uncertain !== undefined ||
      !turn.turnNonce ||
      signal?.aborted ||
      turn.abort?.signal?.aborted ||
      !this.diagnostics
    ) {
      return null;
    }
    const { file } = postEditMeta;
    const prev = turn.postEditFileControllers?.get(file);
    if (prev) {
      turn.postEditFileControllers.delete(file);
      turn.postEditControllers?.delete(prev);
      prev.abort();
    }
    turn.pendingPostEditNotes?.delete(file);

    const controller = new AbortController();
    const onCallerAbort = () => controller.abort();
    if (signal) {
      if (signal.aborted) {
        return null;
      }
      signal.addEventListener("abort", onCallerAbort, { once: true });
    }
    turn.postEditControllers?.add(controller);
    turn.postEditFileControllers?.set(file, controller);

    const pullPromise = this.pullPostEditNote(session, turn, postEditMeta, {
      signal: controller.signal,
    }).finally(() => {
      signal?.removeEventListener("abort", onCallerAbort);
      turn.postEditControllers?.delete(controller);
      if (turn.postEditFileControllers?.get(file) === controller) {
        turn.postEditFileControllers.delete(file);
      }
    });

    const queueDeferred = () => {
      if (controller.signal.aborted || signal?.aborted) return;
      pullPromise.then(
        (res) => {
          if (
            res?.note &&
            res.dedupeKey &&
            !controller.signal.aborted &&
            !signal?.aborted &&
            session.turn === turn &&
            !turn.cancelled &&
            !turn.ended &&
            res.isFresh()
          ) {
            turn.pendingPostEditNotes?.set(file, {
              ...res,
              signal: controller.signal,
              callerSignal: signal ?? null,
            });
          }
        },
        () => {},
      );
    };

    if (this.postEditInlineWaitMs === 0) {
      queueDeferred();
      return null;
    }

    const DEFERRED = Symbol("deferred");
    const CANCELLED = Symbol("cancelled");
    let timer;
    let onRaceAbort;
    const outcome = await Promise.race([
      pullPromise.catch(() => null),
      new Promise((resolve) => {
        timer = setTimeout(() => resolve(DEFERRED), this.postEditInlineWaitMs);
        timer.unref?.();
        onRaceAbort = () => resolve(CANCELLED);
        controller.signal.addEventListener("abort", onRaceAbort, { once: true });
      }),
    ]);
    clearTimeout(timer);
    if (onRaceAbort) controller.signal.removeEventListener("abort", onRaceAbort);
    if (outcome === CANCELLED || controller.signal.aborted || signal?.aborted) {
      return null;
    }
    if (outcome === DEFERRED) {
      queueDeferred();
      return null;
    }
    return outcome;
  }

  /**
   * Collect ready deferred post-edit notes for the same root turn, dropping
   * stale entries whose `isFresh()` no longer holds.
   */
  collectDeferredPostEditNotes(session, callTurn, { excludeFile = null, signal = undefined } = {}) {
    if (
      this.managed ||
      !session ||
      session.parent !== undefined ||
      !callTurn ||
      session.turn !== callTurn ||
      callTurn.cancelled ||
      callTurn.ended ||
      callTurn.uncertain !== undefined ||
      signal?.aborted ||
      !callTurn.pendingPostEditNotes?.size
    ) {
      return [];
    }
    const ready = [];
    for (const [file, entry] of [...callTurn.pendingPostEditNotes.entries()]) {
      if (file === excludeFile) {
        callTurn.pendingPostEditNotes.delete(file);
        continue;
      }
      if (
        !entry?.note ||
        !entry.dedupeKey ||
        entry.signal?.aborted ||
        entry.callerSignal?.aborted ||
        !entry.isFresh()
      ) {
        callTurn.pendingPostEditNotes.delete(file);
        continue;
      }
      ready.push({ file, entry });
    }
    return ready;
  }

  /** Pull post-edit diagnostics over the separate `/diagnostics` channel when admissible. */
  async pullPostEditNote(session, turn, postEditMeta, { signal = undefined } = {}) {
    if (
      this.managed ||
      !postEditMeta ||
      !session ||
      session.parent !== undefined ||
      !turn ||
      session.turn !== turn ||
      turn.cancelled ||
      turn.ended ||
      turn.uncertain !== undefined ||
      !turn.turnNonce ||
      signal?.aborted ||
      turn.abort?.signal?.aborted ||
      !this.diagnostics
    ) {
      return null;
    }
    const { file, relPath, expectedLfSha256, rawDigest, rev, obsGen, writeGen, invalidationGen } =
      postEditMeta;
    const signals = [turn.abort?.signal, signal].filter(Boolean);
    const combinedSignal = signals.length > 1 ? AbortSignal.any(signals) : signals[0];
    const isFresh = () => {
      const obs = this.fileObservation.get(file);
      return (
        !this.closing &&
        !combinedSignal?.aborted &&
        session.turn === turn &&
        !turn.cancelled &&
        !turn.ended &&
        turn.uncertain === undefined &&
        (this.activeWrites.get(file) ?? 0) === 0 &&
        this.committedRevision.get(file) === rev &&
        (this.writeDispatchGen.get(file) ?? 0) === writeGen &&
        (this.invalidations.get(file) ?? 0) === invalidationGen &&
        obs?.gen === obsGen &&
        obs?.rawDigest === rawDigest
      );
    };

    if (!isFresh()) return null;
    const canaryInspectId = this.canaryTrace
      ? `canary-${randomUUID().replaceAll("-", "")}`
      : undefined;
    const makeCanaryMeta = (expectedNoteDigest = null) =>
      canaryInspectId ? { inspectId: canaryInspectId, expectedNoteDigest } : undefined;

    const reply = await this.diagnostics.postEdit({
      path: relPath,
      expectedLfSha256,
      turnNonce: turn.turnNonce,
      timeoutMs: 4000,
      canaryInspectId,
      signal: combinedSignal,
    });
    if (!isFresh() || reply?.state !== "projected") {
      const canaryMeta = makeCanaryMeta(null);
      return canaryMeta ? { note: null, dedupeKey: null, isFresh, canaryMeta } : null;
    }
    const formatted = formatPostEditNote({
      payload: reply.payload,
      matchesExpected: reply.matchesExpected,
      expectedPath: relPath,
    });
    if (!formatted) {
      const canaryMeta = makeCanaryMeta(null);
      return canaryMeta ? { note: null, dedupeKey: null, isFresh, canaryMeta } : null;
    }
    const dedupeKey = postEditDedupeKey(turn.sessionId, file, expectedLfSha256, formatted.digest);
    return {
      note: formatted.note,
      dedupeKey,
      isFresh,
      canaryMeta: makeCanaryMeta(formatted.digest),
    };
  }

  appendTextNote(result, note) {
    if (!note || !Array.isArray(result?.content)) return result;
    const firstTextIndex = result.content.findIndex(
      (block) => block?.type === "text" && typeof block.text === "string",
    );
    const content =
      firstTextIndex >= 0
        ? result.content.map((block, index) =>
            index === firstTextIndex ? { ...block, text: `${block.text}\n\n${note}` } : block,
          )
        : [...result.content, { type: "text", text: note }];
    return { ...result, content };
  }

  /** One MCP `tools/call`, answered as an MCP tool result. */
  async call(
    sessionId,
    name,
    args,
    relayId = undefined,
    { signal = undefined, callId = undefined } = {},
  ) {
    const session = sessionId === undefined ? undefined : this.sessions.get(sessionId);
    const callTurn = session?.turn;
    if (callTurn) callTurn.openCalls += 1;
    const call = { sessionId, name, args, ...(callId !== undefined ? { callId } : {}) };
    let rawResult;
    try {
      rawResult = await this.answer(call, { signal });
    } finally {
      if (callTurn && callTurn.openCalls > 0) callTurn.openCalls -= 1;
    }
    const postEditMeta = rawResult?.[POST_EDIT_META];
    const cleanResult =
      rawResult && Object.hasOwn(rawResult, POST_EDIT_META)
        ? { content: rawResult.content, ...(rawResult.isError ? { isError: true } : {}) }
        : rawResult;
    // Presentation only: it never changes the answer `agy` receives.
    try {
      this.onResult(call, cleanResult);
    } catch {
      // A presentation failure must not fail the tool.
    }
    let result = cleanResult;
    let pulled = null;
    if (!result?.isError && postEditMeta) {
      pulled = await this.startPostEditPull(session, callTurn, postEditMeta, { signal });
    }
    if (!result?.isError) {
      const deferred = this.collectDeferredPostEditNotes(session, callTurn, {
        excludeFile: pulled?.note ? postEditMeta?.file : null,
        signal,
      });
      for (const { file, entry } of deferred) {
        callTurn.pendingPostEditNotes?.delete(file);
        const token = this.postEditDedupe.reserve(entry.dedupeKey);
        if (token !== null) {
          result = this.appendTextNote(result, entry.note);
          this.postEditDedupe.commit(token);
        }
      }
      if (pulled?.note && pulled.dedupeKey && pulled.isFresh()) {
        const token = this.postEditDedupe.reserve(pulled.dedupeKey);
        if (token !== null) {
          result = this.appendTextNote(result, pulled.note);
          this.postEditDedupe.commit(token);
        }
      }
    }
    return this.maybeAttachWrapUpNote(session, callTurn, name, result, relayId);
  }

  /**
   * `serveMcp` entry point: evaluates `isFresh()` synchronously inside `commitReply`'s
   * `!entry.committed` latch (R2-M13) and commits dedupe tokens only when the relay
   * write succeeds.
   */
  async callForMcp(
    sessionId,
    name,
    args,
    relayId,
    { signal, commitReply, channelPolicy, callId = undefined, invocationId = callId },
  ) {
    const session = sessionId === undefined ? undefined : this.sessions.get(sessionId);
    const callTurn = session?.turn;
    if (callTurn) callTurn.openCalls += 1;
    const invocation = { streamId: relayId, id: invocationId };
    const call = { sessionId, name, args, invocation, ...(callId !== undefined ? { callId } : {}) };
    let rawResult;
    try {
      rawResult = await this.answer(call, { signal, channelPolicy });
    } finally {
      if (callTurn && callTurn.openCalls > 0) callTurn.openCalls -= 1;
    }
    const postEditMeta = rawResult?.[POST_EDIT_META];
    const cleanResult =
      rawResult && Object.hasOwn(rawResult, POST_EDIT_META)
        ? { content: rawResult.content, ...(rawResult.isError ? { isError: true } : {}) }
        : rawResult;
    try {
      this.onResult(call, cleanResult);
    } catch {
      // Presentation only.
    }
    let pulled = null;
    if (!cleanResult?.isError && postEditMeta) {
      pulled = await this.startPostEditPull(session, callTurn, postEditMeta, { signal });
    }
    let noteAttached = false;
    const reservedTokens = [];
    const consumedDeferred = [];
    const delivered = await commitReply((entry) => {
      let finalResult = cleanResult;
      if (!cleanResult?.isError && !entry.cancelled) {
        const deferred = this.collectDeferredPostEditNotes(session, callTurn, {
          excludeFile: pulled?.note ? postEditMeta?.file : null,
        });
        for (const { file, entry: deferredEntry } of deferred) {
          const token = this.postEditDedupe.reserve(deferredEntry.dedupeKey);
          if (token !== null) {
            finalResult = this.appendTextNote(finalResult, deferredEntry.note);
            reservedTokens.push(token);
            consumedDeferred.push({ file, entry: deferredEntry });
          }
        }
        if (pulled?.note && pulled.dedupeKey && pulled.isFresh()) {
          // M-Proxy-5: Reserve synchronously inside the !entry.committed handoff latch.
          const token = this.postEditDedupe.reserve(pulled.dedupeKey);
          if (token !== null) {
            finalResult = this.appendTextNote(finalResult, pulled.note);
            reservedTokens.push(token);
            noteAttached = true;
          }
        }
      }
      finalResult = this.maybeAttachWrapUpNote(session, callTurn, name, finalResult, relayId);
      const envelope = { result: finalResult };
      if (this.canaryTrace && pulled?.canaryMeta) {
        envelope._cowboyCanary = { ...pulled.canaryMeta, noteAttached };
      }
      return envelope;
    });
    for (const token of reservedTokens) {
      if (delivered) this.postEditDedupe.commit(token);
      else this.postEditDedupe.release(token);
    }
    if (delivered && !cleanResult?.isError) this.backgroundInvocations.delivered(invocation);
    if (delivered) {
      for (const { file, entry: deferredEntry } of consumedDeferred) {
        if (callTurn?.pendingPostEditNotes?.get(file) === deferredEntry) {
          callTurn.pendingPostEditNotes.delete(file);
        }
      }
    }
    return delivered;
  }

  /**
   * Non-mutating attachment of `WRAP_UP_NOTE` strictly once per root turn when
   * no ambiguous relay exists, after `onResult` presentation has observed the
   * clean result. Attaches to the first text block (including `[text, image]`
   * `ReadFile` results), appending a text block only if none exists.
   */
  maybeAttachWrapUpNote(session, callTurn, name, result, relayId) {
    if (
      this.managed ||
      session === undefined ||
      session.parent !== undefined ||
      session.ambiguousRelays.size > 0 ||
      (relayId !== undefined && session.ambiguousRelays.has(relayId)) ||
      callTurn === undefined ||
      session.turn !== callTurn ||
      callTurn.cancelled ||
      callTurn.ended ||
      callTurn.uncertain !== undefined ||
      callTurn.wrapUp?.pending !== true ||
      callTurn.wrapUp.delivered !== false ||
      name === "UpdatePlan" ||
      result?.isError ||
      !Array.isArray(result?.content)
    ) {
      return result;
    }
    callTurn.wrapUp.pending = false;
    callTurn.wrapUp.delivered = true;
    const firstTextIndex = result.content.findIndex(
      (block) => block?.type === "text" && typeof block.text === "string",
    );
    const content =
      firstTextIndex >= 0
        ? result.content.map((block, index) =>
            index === firstTextIndex
              ? {
                  ...block,
                  text: `${block.text}

${WRAP_UP_NOTE}`,
                }
              : block,
          )
        : [...result.content, { type: "text", text: WRAP_UP_NOTE }];
    return { ...result, content };
  }

  async answer(call, { signal = undefined, channelPolicy = undefined } = {}) {
    if (this.closing) throw new ToolError("Antigravity proxy is shutting down");
    return this.answerOnce(call, { signal, channelPolicy });
  }

  async answerOnce(call, { signal = undefined, channelPolicy = undefined } = {}) {
    const { sessionId, name } = call;
    let { args } = call;
    const failure = (text) => ({ content: [{ type: "text", text }], isError: true });
    // Reject non-string tool names before any handler or policy lookup so JS
    // property coercion (e.g. ["WriteFile"]) cannot bypass plan checks.
    if (typeof name !== "string" || name.length === 0) {
      return failure(`Unknown tool ${String(name)}`);
    }
    const session = sessionId === undefined ? undefined : this.session(sessionId);
    const turn = session?.turn;
    if (!turn) return failure("No Matrix turn is active, so workspace tools are unavailable.");
    const priorUncertain = this.turnUncertain(turn);
    if (priorUncertain) {
      return failure(`The turn ended: an earlier ${priorUncertain} has an unknown outcome.`);
    }
    if (this.isTurnClosed(turn)) return failure("The turn was cancelled.");
    if (signal?.aborted) return failure("The tool request was cancelled.");
    if (args === null || typeof args !== "object" || Array.isArray(args)) args = {};
    // Freeze a snapshot of the exact execution arguments before authorization so
    // the owner approves the exact payload that executes.
    const execArgs = structuredClone(args);
    if (this.managed && !MANAGED_FACADE_TOOLS.includes(name)) {
      return failure(`${String(name)} is not available in a read-only Matrix managed call.`);
    }
    const handlers = {
      ReadFile: () => this.readFile(session, execArgs, turn),
      ListDirectory: () => this.listDirectory(execArgs),
      SearchFiles: () => this.searchFiles(turn, execArgs),
      WriteFile: (decision) => this.writeFile(session, turn, execArgs, { decision, signal }),
      EditFile: (decision) => this.editFile(session, turn, execArgs, { decision, signal }),
      RunCommand: (decision) =>
        this.runCommand(
          session,
          turn,
          execArgs,
          (text) => {
            try {
              this.onProgress(call, text);
            } catch {
              // Presentation only.
            }
          },
          { decision, signal, sessionId, invocation: call.invocation },
        ),
      StopCommand: (decision) => this.stopCommand(session, turn, execArgs, { decision, signal }),
      Subagent: (decision) =>
        this.subagent(sessionId, turn, execArgs, {
          decision,
          signal,
          callId: call.callId ?? call.toolCallId,
        }),
      SendSubagentMessage: (decision) =>
        this.sendSubagentMessage(sessionId, turn, execArgs, {
          decision,
          signal,
          callId: call.callId ?? call.toolCallId,
        }),
      ManageSubagents: (decision) =>
        this.manageSubagents(sessionId, turn, execArgs, { decision, signal }),
      DefineSubagent: (decision) =>
        this.defineSubagent(sessionId, turn, execArgs, { decision, signal }),
      StopSubagent: (decision) =>
        this.stopSubagent(sessionId, turn, execArgs, { decision, signal }),
      Swarm: (decision) =>
        handleSwarmTool(this, execArgs, {
          turnNonce: turn?.turnNonce,
          callId: call.callId ?? call.toolCallId,
          beforeSend: () =>
            this.assertAuthorizedBeforeEffect(this.session(sessionId), turn, decision, signal),
        }),
      SwarmBoard: (decision) =>
        handleSwarmBoardTool(this, execArgs, {
          turnNonce: turn?.turnNonce,
          callId: call.callId ?? call.toolCallId,
          beforeSend: () =>
            this.assertAuthorizedBeforeEffect(this.session(sessionId), turn, decision, signal),
        }),
      RunWorkflow: (decision) =>
        handleRunWorkflowTool(this, execArgs, {
          turnNonce: turn?.turnNonce,
          callId: call.callId ?? call.toolCallId,
          beforeSend: () =>
            this.assertAuthorizedBeforeEffect(this.session(sessionId), turn, decision, signal),
        }),
      StopWorkflow: (decision) =>
        handleStopWorkflowTool(this, execArgs, {
          turnNonce: turn?.turnNonce,
          callId: call.callId ?? call.toolCallId,
          beforeSend: () =>
            this.assertAuthorizedBeforeEffect(this.session(sessionId), turn, decision, signal),
        }),
      Finish: (decision) =>
        handleWorkflowFinishTool(this, execArgs, {
          workflowTurn: turn?.workflowTurn,
          turnNonce: turn?.turnNonce,
          callId: call.callId ?? call.toolCallId,
          signal,
          beforeSend: () =>
            this.assertAuthorizedBeforeEffect(this.session(sessionId), turn, decision, signal),
        }),
      // Presentation only (the proxy shows it as the session's plan); it
      // never reaches the target.
      UpdatePlan: async () => {
        if (!planUpdate(execArgs)) {
          throw new ToolError(
            "plan must list 1 to 50 steps, each with a step text and a status of pending, in_progress or completed",
          );
        }
        return "Plan updated.";
      },
    };
    // Cowboy MCP, the folder's bindings and memory answer for themselves.
    const extension = !Object.hasOwn(handlers, name) && this.extensions?.has(name);
    if (!Object.hasOwn(handlers, name) && !extension)
      return failure(`Unknown tool ${String(name)}`);
    const effectivePolicy = this.effectiveChannelPolicy(session, channelPolicy);
    if (effectivePolicy?.isWorkflowAgent) {
      if (
        SUBAGENT_TOOL_NAMES.includes(name) ||
        SWARM_TOOL_NAMES.includes(name) ||
        WORKFLOW_ROOT_TOOL_NAMES.includes(name)
      ) {
        return failure(
          "Workflow child agents cannot start subagents, Swarms, or nested workflows.",
        );
      }
      if (extension) {
        if (!effectivePolicy.allowMcp) {
          return failure("This workflow child agent is not permitted to use external MCP tools.");
        }
        if (!this.extensions.isChildAllowedTool(name)) {
          return failure("This workflow child agent is not permitted to call this extension tool.");
        }
      } else if (
        effectivePolicy.readOnly &&
        !READ_ONLY_SUBAGENT_TOOLS.includes(name) &&
        !WORKFLOW_CHILD_TOOL_NAMES.includes(name)
      ) {
        return failure(
          "read_only_inherit: This workflow child agent runs in read-only workspace='inherit' mode and cannot modify files or run shell commands.",
        );
      }
    } else if (effectivePolicy?.isSwarmWorker) {
      if (
        SUBAGENT_TOOL_NAMES.includes(name) ||
        WORKFLOW_ROOT_TOOL_NAMES.includes(name) ||
        WORKFLOW_CHILD_TOOL_NAMES.includes(name)
      ) {
        return failure("Swarm workers cannot use subagent or workflow tools.");
      }
      if (name === "Swarm" && effectivePolicy.depth >= 2) {
        return failure("Depth-2 Swarm helpers cannot call Swarm management tools.");
      }
      if (extension) {
        if (!effectivePolicy.allowMcp) {
          return failure("This Swarm worker is not permitted to use external MCP tools.");
        }
        if (!this.extensions.isChildAllowedTool(name)) {
          return failure("This Swarm worker is not permitted to call this extension tool.");
        }
      } else if (
        effectivePolicy.readOnly &&
        !READ_ONLY_SUBAGENT_TOOLS.includes(name) &&
        !SWARM_TOOL_NAMES.includes(name)
      ) {
        return failure(
          "This Swarm worker is read-only and cannot modify files or run shell commands.",
        );
      }
    } else if (effectivePolicy?.isSubagent) {
      if (
        SUBAGENT_TOOL_NAMES.includes(name) ||
        SWARM_TOOL_NAMES.includes(name) ||
        WORKFLOW_ROOT_TOOL_NAMES.includes(name) ||
        WORKFLOW_CHILD_TOOL_NAMES.includes(name)
      ) {
        return failure("Subagents cannot use subagent, Swarm, or workflow tools.");
      }
      if (extension) {
        if (!effectivePolicy.allowMcp) {
          return failure("This subagent is not permitted to use MCP tools.");
        }
        if (!this.extensions.isChildAllowedTool(name)) {
          return failure("This subagent is not permitted to call this extension tool.");
        }
      } else if (effectivePolicy.readOnly && !READ_ONLY_SUBAGENT_TOOLS.includes(name)) {
        return failure("This subagent is read-only and cannot modify files or run shell commands.");
      }
    } else if (WORKFLOW_CHILD_TOOL_NAMES.includes(name)) {
      return failure("Finish is only available inside a Stage 4 workflow child agent session.");
    } else if (
      WORKFLOW_ROOT_TOOL_NAMES.includes(name) &&
      this.extensions?.supportsWorkflows?.() !== true
    ) {
      return failure(
        "Workflows are not enabled on this session (requires Target and Runtime Machine >= 61).",
      );
    } else if (SWARM_TOOL_NAMES.includes(name) && this.extensions?.supportsSwarm?.() !== true) {
      return failure("Swarm is not enabled on this session (requires runtime Machine >= 59).");
    }
    // Capture call turn lifetime synchronously at admission for UI binding.
    try {
      this.onAdmit(call);
    } catch {
      // Presentation only.
    }
    // Enforce confirmed mode before any tool handler, extension RPC, or
    // inflight effect registration. In plan / unknown / switching modes,
    // RunCommand and extensions await single-use owner approval bound directly
    // to this exact invocation and `execArgs`.
    const decision = await this.authorize(call, { extension, args: execArgs, signal });
    if (decision?.allowed !== true) {
      return failure(decision?.reason ?? `${String(name)} is not available in the current mode.`);
    }
    // Re-check shutdown, request abort, turn, and owner mode generation
    // synchronously immediately before registering inflight work or executing.
    if (this.closing) throw new ToolError("Antigravity proxy is shutting down");
    if (signal?.aborted) return failure("The tool request was cancelled.");
    if (session.turn !== turn) {
      return failure("No Matrix turn is active, so workspace tools are unavailable.");
    }
    const postAuthUncertain = this.turnUncertain(turn);
    if (postAuthUncertain) {
      return failure(`The turn ended: an earlier ${postAuthUncertain} has an unknown outcome.`);
    }
    if (this.isTurnClosed(turn)) return failure("The turn was cancelled.");
    if (typeof decision.confirm === "function" && !decision.confirm()) {
      return failure(`${name} was cancelled because the session's mode or turn changed.`);
    }

    const execute = async () => {
      try {
        if (extension) {
          // Cooperative facade usage policy: managed children and subagents
          // may not invoke Controller background command actions directly.
          if (
            (name === "matrix_execute" || name === "cowboy_execute") &&
            (this.managed || session.parent !== undefined) &&
            typeof execArgs?.action === "string" &&
            execArgs.action.startsWith("commands.")
          ) {
            return failure(
              "Background commands are not available inside a subagent or managed call.",
            );
          }
          return await this.extensions.call(this.connection, name, execArgs, {
            beforeSend: () => this.assertAuthorizedBeforeEffect(session, turn, decision, signal),
            ...(effectivePolicy?.isSubagent ? { channelKind: "subagent" } : {}),
          });
        }
        // A handler answers text, or (an image ReadFile) its own content blocks.
        const answer = await handlers[name](decision);
        return typeof answer === "string" ? { content: [{ type: "text", text: answer }] } : answer;
      } catch (error) {
        if (error instanceof UncertainEffect) {
          this.fenceLost(turn, error.method);
          // The worker's trusted ledger records it before this tool answers
          // (so before the turn can end), also when every transport call was
          // answered (a timed-out publish): the session parks until the owner
          // acknowledges it. A lost report still ends the turn here.
          const uncertainParams = error.callId
            ? { method: error.method, callId: error.callId }
            : { method: error.method };
          await this.connection.call(UNCERTAIN_REPORT, uncertainParams).catch(() => {});
          this.onUncertain(sessionId, error.method);
          return failure(
            `outcome unknown: the connection to the workspace Machine was lost after ${error.method} may have been applied. Matrix ends this turn; do not retry.`,
          );
        }
        if (error instanceof ToolError) return failure(error.message);
        if (lost(error))
          return failure("The workspace Machine is unreachable; nothing was changed.");
        return failure(
          `The workspace Machine refused the request: ${remoteMessage(error).replace(/^no Cowboy turn is running;/, "no Matrix turn is running;")}`,
        );
      }
    };
    const trackedSelf =
      Boolean(turn.inflight) && (name === "WriteFile" || name === "EditFile" || Boolean(extension));
    const parentInflight = session.parentTurn?.inflight;
    if (!trackedSelf && !parentInflight) {
      return execute();
    }
    // Track admitted mutations, extensions, and child executions on the owning
    // turn(s) only after authorization succeeds, staying active through any
    // UncertainEffect report.
    const running = execute();
    const tracked = running.catch(() => {});
    if (trackedSelf) turn.inflight.add(tracked);
    if (parentInflight) parentInflight.add(tracked);
    try {
      return await running;
    } finally {
      if (trackedSelf) turn.inflight.delete(tracked);
      if (parentInflight) parentInflight.delete(tracked);
    }
  }

  async rpc(method, params) {
    try {
      return await this.connection.call(method, params);
    } catch (error) {
      if (missing(error))
        throw new ToolError(`No such file or directory: ${fileURLToPath(params.path)}`);
      throw error;
    }
  }

  /**
   * An effect of `turn` has an unknown outcome: fence the turn, the parent
   * turn that was open when a child's effect was lost, and (through
   * `onLost`) its other children, before anything is awaited. Repeating it
   * changes nothing.
   */
  fenceLost(turn, method) {
    turn.uncertain ??= method;
    const session = turn.sessionId === undefined ? undefined : this.sessions.get(turn.sessionId);
    const rootTurn = turn.parentTurn ?? session?.parentTurn ?? turn;
    rootTurn.uncertain ??= method;
    // Synchronously fence every active child linked to the affected root turn
    // so children cannot start new mutations during root cleanup (R17-M2, R18-M1).
    for (const other of this.sessions.values()) {
      if ((other.parentTurn === rootTurn || other.turn?.parentTurn === rootTurn) && other.turn) {
        other.turn.uncertain ??= method;
      }
    }
    if (turn.sessionId === undefined) return;
    try {
      this.onLost(turn.sessionId, method);
    } catch {
      // The turn's own fence still ends it.
    }
  }

  /**
   * One request that may change the target. It is admitted only while the
   * turn is open; an unknown outcome fences the turn at once, so a
   * concurrent tool call of the same turn admits nothing after it.
   */
  async mutate(turn, method, params, { beforeSend, timeoutMs } = {}) {
    const checkTurn = () => {
      if (this.isTurnClosed(turn) || this.turnUncertain(turn) !== undefined) {
        throw new ToolError("The turn was cancelled.");
      }
    };
    checkTurn();
    // Always recheck captured turn state synchronously at transport dispatch
    // (after any reconnect) so a concurrent command/mutation cannot slip past
    // a publish fence (R17-M3).
    const callOpts = {
      beforeSend: () => {
        checkTurn();
        if (typeof beforeSend === "function") beforeSend();
      },
      ...(timeoutMs !== undefined ? { timeoutMs } : {}),
    };
    const call = this.connection.call(method, params, callOpts);
    turn.inflight?.add(call);
    try {
      return await call;
    } catch (error) {
      if (unknownOutcome(error)) {
        turn.uncertain ??= method;
        throw new UncertainEffect(method);
      }
      throw error;
    } finally {
      turn.inflight?.delete(call);
    }
  }

  /**
   * A canonical path, relative paths from the workspace root; missing tails
   * allowed. Relative paths must stay inside the root; explicit absolute paths
   * pass `outside: true` (for reads and intentional writes to external
   * worktrees) while still canonicalizing on the target and refusing dangling
   * symlinks.
   */
  async resolve(path, { allowMissing = false, outside = false } = {}) {
    if (path === undefined) path = ".";
    if (typeof path !== "string" || !path || path.length > 4096 || path.includes("\0")) {
      throw new ToolError("Invalid path");
    }
    // A component that appears while this resolves is resolved again.
    for (let attempt = 0; ; attempt++) {
      const resolved = await this.resolveOnce(path, allowMissing);
      if (resolved === APPEARED) {
        if (attempt < 2) continue;
        throw new ToolError(`${path} changed while it was resolved; try again`);
      }
      if (!outside && !inside(this.root, resolved)) {
        throw new ToolError(`${path} is outside the workspace root ${this.root}`);
      }
      return resolved;
    }
  }

  /** One pass of `resolve`: the path, or `APPEARED`. */
  async resolveOnce(path, allowMissing) {
    let existing = posix.resolve(this.root, path);
    const rest = [];
    let canonical;
    for (;;) {
      try {
        canonical = fileURLToPath(
          (await this.connection.call("fs/canonicalize", { path: url(existing) })).path,
        );
        break;
      } catch (error) {
        if (!missing(error)) throw error;
        if (!allowMissing || existing === "/") {
          throw new ToolError(`No such file or directory: ${path}`);
        }
        rest.unshift(posix.basename(existing));
        existing = posix.dirname(existing);
      }
    }
    if (rest.length && (await this.refuseDangling(canonical, rest[0], path))) return APPEARED;
    return posix.join(canonical, ...rest);
  }

  /**
   * Refuse a write through a dangling symlink: the first missing component
   * of a path, under its existing canonical parent, may be a symlink whose
   * target cannot be canonicalized, so nothing shows it stays inside the
   * root and creating through it could write anywhere. It is refused only
   * once identified: no-follow metadata reporting a symlink, or (when the
   * metadata follows links and reports nothing) its name in the parent's
   * listing. A write needs positive evidence of absence: a parent that
   * cannot be listed refuses it. Returns `true` when the component
   * now exists as a file or directory (it appeared meanwhile): the caller
   * resolves again, so containment is checked on its canonical path.
   */
  async refuseDangling(parent, name, path) {
    const component = posix.join(parent, name);
    const refuse = () => {
      throw new ToolError(
        `${path} passes through ${component}, a symlink whose target does not exist; refused`,
      );
    };
    let metadata;
    try {
      metadata = await this.connection.call("fs/getMetadata", { path: url(component) });
    } catch (error) {
      if (!missing(error)) throw error;
    }
    if (metadata?.isSymlink) refuse();
    if (metadata) return true;
    // Metadata that follows links reports a dangling one as missing too, so
    // absence is proven only by the parent's listing.
    let listing;
    try {
      listing = await this.connection.call("fs/readDirectory", { path: url(parent) });
    } catch (error) {
      if (lost(error)) throw error;
      throw new ToolError(
        `${path} cannot be created: ${parent} cannot be listed to confirm ${name} is absent (it may be a dangling symlink); refused`,
      );
    }
    // Compared case-insensitively: on a case-folding filesystem a dangling
    // link listed with other casing would resolve to the requested name.
    const folded = name.toLowerCase();
    if (
      (listing?.entries ?? []).some(
        (entry) => typeof entry?.fileName === "string" && entry.fileName.toLowerCase() === folded,
      )
    ) {
      refuse();
    }
    return false;
  }

  /**
   * The whole content of a file, or undefined when it does not exist. A
   * caller that has just read its `metadata` passes it, saving a round trip.
   */
  async current(file, metadata, { beforeSend } = {}) {
    const callOpts = beforeSend ? { beforeSend } : undefined;
    try {
      metadata ??= await this.connection.call("fs/getMetadata", { path: url(file) }, callOpts);
    } catch (error) {
      if (missing(error)) {
        this.recordFileObservation(file, null);
        return undefined;
      }
      throw error;
    }
    if (!metadata.isFile) throw new ToolError(`Not a regular file: ${file}`);
    if (metadata.size > LIMITS.wholeFile) throw new ToolError("The file is larger than 8 MiB");
    let read;
    try {
      read = await this.connection.call("fs/readFile", { path: url(file) }, callOpts);
    } catch (error) {
      if (missing(error)) {
        this.recordFileObservation(file, null);
        return undefined;
      }
      throw error;
    }
    const buf = Buffer.from(read.dataBase64, "base64");
    this.recordFileObservation(file, sha256(buf));
    return buf;
  }

  /**
   * Read the active `file_buffers` policy (from descriptor.file_buffers if set,
   * defaulting to FILE_BUFFER_DEFAULTS when absent and failing closed to
   * FILE_BUFFERS_DISABLED when a configured file is missing/invalid).
   */
  async fileBufferPolicy() {
    if (this.managed) return FILE_BUFFERS_DISABLED;
    const path = this.fileBuffersPath;
    if (!path) return FILE_BUFFER_DEFAULTS;
    let stat;
    try {
      stat = await lstat(path);
    } catch {
      return FILE_BUFFERS_DISABLED;
    }
    const stamp = `${stat.ino}:${stat.size}:${stat.mtimeMs}`;
    if (this.fileBufferPolicyRead?.stamp === stamp) {
      return this.fileBufferPolicyRead.policy;
    }
    let policy = FILE_BUFFERS_DISABLED;
    try {
      if (stat.isFile() && stat.size <= 65536 && stat.uid === process.getuid()) {
        const value = JSON.parse(await readFile(path, "utf8"));
        if (validFileBufferPolicy(value)) {
          policy = Object.freeze({
            ...value,
            matches: fileBufferMatcher(value.excluded),
          });
        }
      }
    } catch {
      // Fail closed to disabled on unreadable or malformed policy file.
    }
    this.fileBufferPolicyRead = { stamp, policy };
    return policy;
  }

  cacheBindingKey() {
    return `${this.connection?.sessionId ?? ""}\x00${this.root ?? ""}`;
  }

  cacheKey(file, digest) {
    return `${this.cacheBindingKey()}\x00${file}\x00${digest}`;
  }

  evictSessionFileCache(session, file) {
    if (!session?.readCache?.size) return;
    for (const [key, entry] of session.readCache) {
      if (entry.file === file) {
        session.readCache.delete(key);
        session.readCacheBytes = Math.max(0, (session.readCacheBytes ?? 0) - entry.size);
      }
    }
  }

  evictFileCache(file) {
    for (const session of this.sessions.values()) {
      this.evictSessionFileCache(session, file);
    }
  }

  async cachePut(session, file, digest, bytes) {
    if (!session?.readCache || !Buffer.isBuffer(bytes)) return;
    const policy = await this.fileBufferPolicy();
    if (!policy.enabled) {
      if (session.readCache.size > 0) {
        session.readCache.clear();
        session.readCacheBytes = 0;
      }
      return;
    }
    const matches = policy.matches ?? fileBufferMatcher(policy.excluded);
    if (bytes.length > policy.max_file_size || matches(file)) {
      this.evictSessionFileCache(session, file);
      return;
    }
    const budget = Math.min(policy.cache_max_bytes, LIMITS.readCacheMaxBytes);
    if (bytes.length > budget) {
      this.evictSessionFileCache(session, file);
      return;
    }
    this.evictSessionFileCache(session, file);
    const key = this.cacheKey(file, digest);
    const stored = Buffer.from(bytes);
    session.readCache.set(key, {
      file,
      digest,
      bytes: stored,
      size: stored.length,
      storedAt: Date.now(),
    });
    session.readCacheBytes = (session.readCacheBytes ?? 0) + stored.length;
    while (session.readCacheBytes > budget && session.readCache.size > 0) {
      const oldestKey = session.readCache.keys().next().value;
      const oldest = session.readCache.get(oldestKey);
      session.readCache.delete(oldestKey);
      session.readCacheBytes = Math.max(0, session.readCacheBytes - (oldest?.size ?? 0));
    }
  }

  async cacheGet(session, file, digest) {
    if (!session?.readCache || typeof digest !== "string" || !digest) return undefined;
    const policy = await this.fileBufferPolicy();
    if (!policy.enabled) {
      if (session.readCache.size > 0) {
        session.readCache.clear();
        session.readCacheBytes = 0;
      }
      return undefined;
    }
    const matches = policy.matches ?? fileBufferMatcher(policy.excluded);
    if (matches(file)) {
      this.evictSessionFileCache(session, file);
      return undefined;
    }
    const key = this.cacheKey(file, digest);
    const entry = session.readCache.get(key);
    if (!entry) return undefined;
    const maxAgeMs = policy.cache_max_age_seconds * 1000;
    if (Date.now() - entry.storedAt > maxAgeMs || entry.size > policy.max_file_size) {
      session.readCache.delete(key);
      session.readCacheBytes = Math.max(0, (session.readCacheBytes ?? 0) - entry.size);
      return undefined;
    }
    session.readCache.delete(key);
    session.readCache.set(key, entry);
    return entry.bytes;
  }

  recordMissingPath(session, path, resolvedFile = undefined) {
    const candidates = new Set();
    if (typeof resolvedFile === "string" && resolvedFile.length > 0) candidates.add(resolvedFile);
    if (typeof path === "string" && path.length > 0) {
      const normalized = posix.isAbsolute(path)
        ? posix.normalize(path)
        : this.root
          ? posix.resolve(this.root, path)
          : undefined;
      if (normalized) candidates.add(normalized);
    }
    for (const candidate of candidates) {
      this.evictFileCache(candidate);
      if (this.fileObservation.has(candidate) || session?.observed?.has(candidate)) {
        this.recordFileObservation(candidate, null);
        session?.observed?.delete(candidate);
      }
    }
  }

  targetHomeDir() {
    const home = this.connection?.info?.userHomeDir;
    if (typeof home !== "string" || !home) return undefined;
    try {
      const path = fileURLToPath(home);
      return posix.isAbsolute(path) ? posix.resolve(path) : undefined;
    } catch {
      return undefined;
    }
  }

  /** Render bounded PDF page range on the target via pdftoppm with guaranteed temp cleanup. */
  async readPdf(turn, file, path, metadata, pages) {
    if (this.managed) {
      throw new ToolError(
        "PDF rendering is not available in read-only managed mode; pass offset/length for raw bytes.",
      );
    }
    if (metadata.size === 0) throw new ToolError(`PDF file is empty: ${path}`);
    if (metadata.size > LIMITS.pdfWholeBytes) {
      throw new ToolError("PDF file exceeds maximum allowed size of 100 MiB.");
    }
    let range;
    if (pages !== undefined) {
      range = parsePdfPages(pages);
    } else {
      const info = await this.runBounded(
        turn,
        [
          "/bin/sh",
          "-c",
          'command -v pdfinfo >/dev/null 2>&1 || exit 127; exec pdfinfo "$1"',
          "sh",
          file,
        ],
        { timeoutMs: 10_000, maxBytes: 32 * 1024 },
      ).catch(() => undefined);
      const total =
        info?.exitCode === 0 ? Number(/^Pages:\s+(\d+)/m.exec(info.stdout)?.[1] ?? NaN) : NaN;
      if (Number.isFinite(total) && total > LIMITS.pdfDefaultEndPage) {
        throw new ToolError(
          `This PDF has ${total} pages. Use the pages parameter to read specific pages (e.g. pages: "1-${LIMITS.pdfDefaultEndPage}", maximum ${LIMITS.pdfMaxPages} pages per request).`,
        );
      }
      range = {
        firstPage: 1,
        lastPage: Number.isFinite(total) && total >= 1 ? total : LIMITS.pdfDefaultEndPage,
      };
    }
    const home = this.targetHomeDir();
    const parent = home ? posix.join(home, ".cache", "cowboy", "pdf") : "/tmp";
    const directory = posix.join(parent, `cowboy-agy-pdf-${randomUUID()}`);
    const renderScript = [
      "set -eu",
      "command -v pdftoppm >/dev/null 2>&1 || exit 127",
      'parent="$1"; dir="$2"; shift 2',
      "umask 077",
      'mkdir -p -- "$parent"',
      'test -d "$parent" && test ! -L "$parent"',
      'mkdir -- "$dir" || exit 126',
      'chmod 700 -- "$dir"',
      'exec pdftoppm "$@"',
    ].join("; ");
    let createdDir = false;
    const filesToClean = [];
    try {
      createdDir = true;
      const rendered = await this.runBounded(
        turn,
        [
          "/bin/sh",
          "-c",
          renderScript,
          "sh",
          parent,
          directory,
          "-jpeg",
          "-r",
          "100",
          "-f",
          String(range.firstPage),
          "-l",
          String(range.lastPage),
          "--",
          file,
          posix.join(directory, "page"),
        ],
        { timeoutMs: LIMITS.pdfRenderTimeoutMs, maxBytes: 32 * 1024 },
      );
      if (rendered.exitCode === 127) {
        throw new ToolError(
          "pdftoppm is not installed on the target machine (install poppler-utils to enable PDF page rendering).",
        );
      }
      if (rendered.timedOut) {
        throw new ToolError("PDF rendering timed out; try requesting fewer pages.");
      }
      if (rendered.exitCode !== 0) {
        const msg = (rendered.stderr || rendered.stdout || "").trim().slice(0, 400);
        if (/password/i.test(msg)) {
          throw new ToolError("PDF is password-protected.");
        }
        throw new ToolError(`PDF rendering failed: ${msg || `exit ${rendered.exitCode}`}`);
      }
      const listing = await this.rpc("fs/readDirectory", { path: url(directory) });
      const names = (listing.entries ?? [])
        .map((entry) => entry?.fileName)
        .filter((name) => typeof name === "string" && name.endsWith(".jpg"))
        .sort((left, right) => left.localeCompare(right, undefined, { numeric: true }));
      if (!names.length) {
        throw new ToolError(
          "pdftoppm produced no output pages; the PDF or page range may be invalid.",
        );
      }
      const images = [];
      let totalBytes = 0;
      for (const name of names) {
        const pagePath = posix.join(directory, name);
        filesToClean.push(pagePath);
        const pageMeta = await this.rpc("fs/getMetadata", { path: url(pagePath) });
        totalBytes += pageMeta.size ?? 0;
        if (totalBytes > LIMITS.pdfRenderBytes) {
          throw new ToolError(
            `Rendered PDF pages exceed ${Math.round(LIMITS.pdfRenderBytes / (1024 * 1024))} MiB; request fewer pages.`,
          );
        }
        const read = await this.rpc("fs/readFile", { path: url(pagePath) });
        images.push({ type: "image", data: read.dataBase64, mimeType: "image/jpeg" });
      }
      const label =
        range.firstPage === range.lastPage
          ? `page ${range.firstPage}`
          : `pages ${range.firstPage}-${range.lastPage}`;
      return {
        content: [
          { type: "text", text: `PDF ${file} (${label}, ${images.length} page(s))` },
          ...images,
        ],
      };
    } finally {
      if (createdDir) {
        const cleanupScript = [
          'dir="$1"; parent="$2"',
          'if [ -d "$dir" ] && [ ! -L "$dir" ] && [ -O "$dir" ]; then rm -rf -- "$dir"; fi',
          'if [ -d "$parent" ] && [ ! -L "$parent" ]; then find "$parent" -maxdepth 1 -mindepth 1 -type d -name "cowboy-agy-pdf-*" -mmin +60 -exec rm -rf -- {} + 2>/dev/null || true; fi',
        ].join("; ");
        let cleaned = false;
        if (!this.isTurnClosed(turn) && !this.closing) {
          const res = await this.runBounded(
            turn,
            ["/bin/sh", "-c", cleanupScript, "sh", directory, parent],
            { timeoutMs: 10_000, maxBytes: 4096 },
          ).catch(() => undefined);
          cleaned = res?.exitCode === 0;
        }
        if (!cleaned) {
          for (const item of filesToClean) {
            await this.connection.call("fs/remove", { path: url(item) }).catch(() => {});
          }
          await this.connection.call("fs/remove", { path: url(directory) }).catch(() => {});
        }
      }
    }
  }

  async readFile(
    session,
    {
      path,
      offset: rawOffset,
      length: asked,
      start_line: startLineArg,
      end_line: endLineArg,
      pages,
    },
    turn = session?.turn,
  ) {
    const hasByteArgs = rawOffset !== undefined || asked !== undefined;
    const hasLineArgs = startLineArg !== undefined || endLineArg !== undefined;
    const hasPages = pages !== undefined;
    const modeCount = (hasByteArgs ? 1 : 0) + (hasLineArgs ? 1 : 0) + (hasPages ? 1 : 0);
    if (modeCount > 1) {
      throw new ToolError(
        "Specify either byte range (offset/length), line range (start_line/end_line), or PDF pages — not a combination.",
      );
    }
    const offset = rawOffset === undefined ? 0 : rawOffset;
    const length = asked === undefined ? LIMITS.readBytes : asked;
    if (!hasLineArgs && !hasPages) {
      if (!Number.isInteger(offset) || offset < 0) throw new ToolError("Invalid offset");
      if (!Number.isInteger(length) || length < 1 || length > LIMITS.readBytes) {
        throw new ToolError(`length must be between 1 and ${LIMITS.readBytes}`);
      }
    }
    let startLine;
    let endLine;
    if (hasLineArgs) {
      startLine = startLineArg === undefined ? 1 : startLineArg;
      if (!Number.isInteger(startLine) || startLine < 1) {
        throw new ToolError("start_line must be an integer >= 1");
      }
      if (endLineArg !== undefined) {
        if (!Number.isInteger(endLineArg) || endLineArg < startLine) {
          throw new ToolError("end_line must be an integer >= start_line");
        }
        endLine = endLineArg;
      }
    }
    if (hasPages) {
      parsePdfPages(pages);
    }
    let file;
    try {
      file = await this.resolve(path, { outside: true });
    } catch (error) {
      if (missing(error) || /No such file/i.test(String(error?.message ?? ""))) {
        this.recordMissingPath(session, path);
      }
      throw error;
    }
    let metadata;
    try {
      metadata = await this.rpc("fs/getMetadata", { path: url(file) });
    } catch (error) {
      if (missing(error) || /No such file/i.test(String(error?.message ?? ""))) {
        this.recordMissingPath(session, path, file);
      }
      throw error;
    }
    if (!metadata.isFile) throw new ToolError(`Not a regular file: ${path}`);
    const isPdfExt = typeof path === "string" && path.toLowerCase().endsWith(".pdf");
    if (hasPages) {
      if (!isPdfExt) {
        const head = await this.readBlock(file, 0, 5);
        if (!head.subarray(0, 5).toString("latin1").startsWith("%PDF-")) {
          throw new ToolError(`${path} is not a PDF file.`);
        }
      }
      return await this.readPdf(turn, file, path, metadata, pages);
    }
    if (!hasByteArgs && !hasLineArgs && isPdfExt && !this.managed) {
      const head =
        metadata.size <= LIMITS.wholeFile
          ? undefined
          : await this.readBlock(file, 0, 5).catch(() => Buffer.alloc(0));
      if (head && head.subarray(0, 5).toString("latin1").startsWith("%PDF-")) {
        return await this.readPdf(turn, file, path, metadata, undefined);
      }
    }
    let size = metadata.size;
    if (hasLineArgs) {
      if (size > LIMITS.wholeFile) {
        throw new ToolError(
          "Line-range reads require a file of at most 8 MiB; use byte offset/length for larger files.",
        );
      }
      const data = await this.current(file, metadata);
      if (data === undefined) {
        this.recordMissingPath(session, path, file);
        throw new ToolError(`No such file: ${path}`);
      }
      const digest = sha256(data);
      session.observed.set(file, digest);
      this.recordFileObservation(file, digest);
      await this.cachePut(session, file, digest, data);
      return formatLineRange(data, startLine, endLine, LIMITS.readBytes);
    }
    let bytes;
    if (size <= LIMITS.wholeFile) {
      const data = await this.current(file, metadata);
      if (data === undefined) {
        this.recordMissingPath(session, path, file);
        throw new ToolError(`No such file: ${path}`);
      }
      if (
        !hasByteArgs &&
        isPdfExt &&
        !this.managed &&
        data.subarray(0, 5).toString("latin1").startsWith("%PDF-")
      ) {
        return await this.readPdf(turn, file, path, metadata, undefined);
      }
      const digest = sha256(data);
      session.observed.set(file, digest);
      this.recordFileObservation(file, digest);
      await this.cachePut(session, file, digest, data);
      size = data.length;
      const mimeType =
        offset === 0 && asked === undefined && size <= LIMITS.imageBytes
          ? imageType(path, data)
          : undefined;
      if (mimeType) {
        return {
          content: [
            { type: "text", text: `Image ${file} (${mimeType}, ${size} bytes)` },
            { type: "image", data: data.toString("base64"), mimeType },
          ],
        };
      }
      bytes = data.subarray(offset, offset + length);
    } else {
      bytes = await this.readBlock(file, offset, length);
      this.recordFileObservation(file, undefined);
    }
    const end = offset + bytes.length;
    const body = bytes.includes(0) ? `[binary content, ${bytes.length} bytes]` : bytes.toString();
    const more =
      offset > 0 || end < size
        ? `\n[cowboy: bytes ${offset}-${end} of ${size}${end < size ? `; continue with offset=${end}` : ""}]`
        : "";
    return body + more;
  }

  async readBlock(file, offset, length) {
    const handleId = `cowboy-${randomUUID()}`;
    await this.rpc("fs/open", { handleId, path: url(file) });
    try {
      const block = await this.connection.call("fs/readBlock", { handleId, offset, len: length });
      return Buffer.from(block.chunk, "base64");
    } finally {
      await this.connection.call("fs/close", { handleId }).catch(() => {});
    }
  }

  async listDirectory({ path }) {
    const directory = await this.resolve(path, { outside: true });
    const listing = await this.rpc("fs/readDirectory", { path: url(directory) });
    const entries = (listing.entries ?? [])
      .filter((entry) => typeof entry?.fileName === "string")
      .map((entry) => (entry.isDirectory ? `${entry.fileName}/` : entry.fileName))
      .sort();
    const shown = entries.slice(0, LIMITS.listEntries);
    const omitted = entries.length - shown.length;
    return (
      `${directory}:\n${shown.join("\n")}` +
      (omitted ? `\n[cowboy: truncated; ${omitted} more entries]` : "")
    );
  }

  async searchFiles(turn, { pattern, path, glob, ignore_case: ignoreCase }) {
    // Only a glob: list the matching file paths (find by name), as Claude's
    // Glob does. A pattern searches contents.
    const names = pattern === undefined;
    if (!names && (typeof pattern !== "string" || !pattern || pattern.length > 4096)) {
      throw new ToolError("Invalid pattern");
    }
    if (glob !== undefined && (typeof glob !== "string" || !glob || glob.length > 1024)) {
      throw new ToolError("Invalid glob");
    }
    if (names && glob === undefined) throw new ToolError("Give pattern, glob or both");
    const target = await this.resolve(path, { outside: true });
    if (names) {
      // ripgrep lists an explicitly named file whatever the glob says, so a
      // name search needs a directory.
      const metadata = await this.rpc("fs/getMetadata", { path: url(target) });
      if (!metadata?.isDirectory) {
        throw new ToolError("To find files by name, give a directory as path");
      }
    }
    // Inside the root, matches are named relative to it (the command's cwd).
    const searched = inside(this.root, target) ? posix.relative(this.root, target) || "." : target;
    const argv = names
      ? ["rg", "--files", "--color=never"]
      : ["rg", "--line-number", "--no-heading", "--with-filename", "--color=never"];
    if (!names) argv.push("--max-columns=1000", "--max-columns-preview");
    if (ignoreCase === true) argv.push(names ? "--glob-case-insensitive" : "--ignore-case");
    if (glob !== undefined) argv.push("--glob", glob);
    // The root is the command's cwd: listed without a path, names carry no "./".
    if (names) argv.push(...(searched === "." ? [] : ["--", searched]));
    else argv.push("-e", pattern, "--", searched);
    const result = await this.runBounded(turn, argv, {
      timeoutMs: LIMITS.searchTimeoutMs,
      maxBytes: LIMITS.searchBytes,
      maxLines: LIMITS.searchMatches,
    });
    if (result.forgotten) {
      throw new ToolError(
        "The search ended while the connection to the workspace Machine was interrupted and its output is unavailable; run it again.",
      );
    }
    if (result.exitCode === 1 && !result.stdout) return "No matches.";
    if (result.exitCode === 127) throw new ToolError("ripgrep (rg) is not installed on the target");
    const lines = result.stdout.split("\n").filter(Boolean);
    const shown = lines.slice(0, LIMITS.searchMatches).join("\n");
    const notes = [];
    if (result.truncated || lines.length > LIMITS.searchMatches) notes.push("results truncated");
    if (result.timedOut) notes.push("search stopped after 30 s");
    if (result.exitCode > 1 && result.stderr) notes.push(result.stderr.trim().slice(0, 2000));
    return shown + (notes.length ? `\n[cowboy: ${notes.join("; ")}]` : "");
  }

  async writeFile(session, turn, { path, content }, { decision, signal } = {}) {
    if (typeof content !== "string") throw new ToolError("content must be a string");
    const bytes = Buffer.from(content);
    if (bytes.length > LIMITS.writeBytes) throw new ToolError("content is larger than 3 MiB");
    const file = await this.resolve(path, {
      allowMissing: true,
      outside: typeof path === "string" && posix.isAbsolute(path),
    });
    // H-Proxy-1: Capture observed digest and invalidation generation BEFORE queuing
    // on `fileLocks` so a second queued write can never silently overwrite the first.
    const queuedObserved = session.observed.get(file);
    const queuedInvalidationGen = this.invalidations.get(file) ?? 0;
    const fileCheck = { file, path, queuedObserved, queuedInvalidationGen };
    const beforeSend = () =>
      this.assertAuthorizedBeforeEffect(session, turn, decision, signal, fileCheck);
    return await this.withFileLock(file, async () => {
      beforeSend();
      let current;
      // Strict first-write absence validation: when the file was never read in
      // this session (queuedObserved === undefined), ALWAYS verify absence via
      // current() so file_helper's held_digest == expect fast-path can never
      // silently accept an unread existing file.
      if (
        queuedObserved !== undefined &&
        this.fileObservation.get(file)?.rawDigest === queuedObserved
      ) {
        current = await this.cacheGet(session, file, queuedObserved);
      }
      if (current === undefined) {
        current = await this.current(file, undefined, { beforeSend });
        if (current && queuedObserved === undefined) {
          this.recordFileObservation(file, sha256(current));
          throw new ToolError(`${path} exists; read it with ReadFile before replacing it.`);
        }
        const base = current ? sha256(current) : "absent";
        if (queuedObserved !== undefined && queuedObserved !== base) {
          this.evictFileCache(file);
          this.recordFileObservation(file, current ? base : undefined);
          throw new ToolError(`${path} changed since it was read; read it again first.`);
        }
      }
      const published = await this.publish(session, turn, file, current, bytes, { beforeSend });
      const text = published.verified
        ? `${current ? "Replaced" : "Created"} ${file}: ${VERIFIED}`
        : `${current ? "Replaced" : "Created"} ${file} (${bytes.length} bytes)`;
      return { content: [{ type: "text", text }], [POST_EDIT_META]: published.postEdit };
    });
  }

  async editFile(session, turn, args, { decision, signal } = {}) {
    const { path, old_string: before, new_string: after, replace_all: all = false } = args;
    if (typeof before !== "string" || !before || typeof after !== "string" || before === after) {
      throw new ToolError("old_string must be non-empty and differ from new_string");
    }
    const file = await this.resolve(path, {
      outside: typeof path === "string" && posix.isAbsolute(path),
    });
    const queuedObserved = session.observed.get(file);
    const queuedInvalidationGen = this.invalidations.get(file) ?? 0;
    const fileCheck = { file, path, queuedObserved, queuedInvalidationGen };
    const beforeSend = () =>
      this.assertAuthorizedBeforeEffect(session, turn, decision, signal, fileCheck);
    return await this.withFileLock(file, async () => {
      beforeSend();
      let current;
      if (
        queuedObserved !== undefined &&
        this.fileObservation.get(file)?.rawDigest === queuedObserved
      ) {
        current = await this.cacheGet(session, file, queuedObserved);
      }
      if (current === undefined) {
        current = await this.current(file, undefined, { beforeSend });
        if (!current) {
          this.evictFileCache(file);
          this.recordFileObservation(file, undefined);
          throw new ToolError(`No such file: ${path}`);
        }
        const base = sha256(current);
        if (queuedObserved === undefined) {
          this.recordFileObservation(file, base);
          throw new ToolError(`Read ${path} with ReadFile before editing it.`);
        }
        if (queuedObserved !== base) {
          this.evictFileCache(file);
          this.recordFileObservation(file, base);
          throw new ToolError(`${path} changed since it was read; read it again.`);
        }
      }
      // Editing as text must never rewrite bytes that are not valid UTF-8.
      const text = decodeText(current);
      if (text === undefined) throw new ToolError(`${path} is not valid UTF-8 text; edit refused`);
      let count = 0;
      for (let at = text.indexOf(before); at >= 0; at = text.indexOf(before, at + before.length)) {
        count++;
      }
      if (count === 0) throw new ToolError("old_string was not found");
      if (count > 1 && all !== true) {
        throw new ToolError(`old_string occurs ${count} times; make it unique or set replace_all`);
      }
      // The result's size is known before anything is allocated for it.
      const replaced = all === true ? count : 1;
      const size =
        current.length + replaced * (Buffer.byteLength(after) - Buffer.byteLength(before));
      if (size > LIMITS.writeBytes) throw new ToolError("the result is larger than 3 MiB");
      const next = Buffer.from(
        all === true ? text.replaceAll(before, () => after) : text.replace(before, () => after),
      );
      const published = await this.publish(session, turn, file, current, next, { beforeSend });
      const summary = published.verified
        ? `Edited ${file}: ${VERIFIED}`
        : `Edited ${file} (${replaced} replacement${replaced === 1 ? "" : "s"})`;
      return { content: [{ type: "text", text: summary }], [POST_EDIT_META]: published.postEdit };
    });
  }

  /**
   * Publish `bytes` to `file` only while it still holds `base` (its bytes,
   * or `undefined` for a new file), through the execution helper's
   * conditional `apply`: the original stays in place until the replacement
   * is, and a failure leaves the file unchanged or exactly at the result.
   */
  async publish(session, turn, file, base, bytes, { beforeSend } = {}) {
    this.supersedePostEdit(file);
    const generation = this.invalidations.get(file) ?? 0;
    const writeGen = (this.writeDispatchGen.get(file) ?? 0) + 1;
    this.writeDispatchGen.set(file, writeGen);
    this.activeWrites.set(file, (this.activeWrites.get(file) ?? 0) + 1);
    try {
      const verified = await this.publishOnce(turn, file, base, bytes, { beforeSend });
      // Checked and written in one step: a publish of the file that became
      // uncertain meanwhile is never undone by this one.
      let postEdit = null;
      if ((this.invalidations.get(file) ?? 0) === generation) {
        const rawDigest = sha256(bytes);
        session.observed.set(file, rawDigest);
        this.evictFileCache(file);
        await this.cachePut(session, file, rawDigest, bytes);
        const obs = this.recordFileObservation(file, rawDigest, { forceAdvance: true });
        const rev = (this.committedRevision.get(file) ?? 0) + 1;
        this.committedRevision.set(file, rev);
        const relPath = this.relativeWorkspacePath(file);
        const expectedLfSha256 = lfSha256(bytes);
        if (relPath !== null && expectedLfSha256 !== null) {
          postEdit = {
            file,
            relPath,
            expectedLfSha256,
            rawDigest,
            rev,
            obsGen: obs.gen,
            writeGen,
            invalidationGen: generation,
          };
        }
      }
      return { verified, postEdit };
    } catch (error) {
      // Its outcome is unknown: no session of this facade (the parent or a
      // subagent) may edit the file before reading it again.
      if (error instanceof UncertainEffect) {
        this.invalidations.set(file, (this.invalidations.get(file) ?? 0) + 1);
        this.committedRevision.set(file, (this.committedRevision.get(file) ?? 0) + 1);
        this.evictFileCache(file);
        this.recordFileObservation(file, undefined);
        for (const each of this.sessions.values()) each.observed.delete(file);
      }
      throw error;
    } finally {
      const left = (this.activeWrites.get(file) ?? 1) - 1;
      if (left <= 0) this.activeWrites.delete(file);
      else this.activeWrites.set(file, left);
    }
  }

  /** `publish`; `true` when only the file's bytes, not the helper's own
   * report, show the result. */
  async publishOnce(turn, file, base, bytes, { beforeSend } = {}) {
    const expect = sha256(bytes);
    const request = JSON.stringify({
      schema: 1,
      path: file,
      base: base === undefined ? "absent" : sha256(base),
      expect,
      splices: splice(base ?? Buffer.alloc(0), bytes),
      staleTempSeconds: 3600,
    });
    const requestBytes = Buffer.from(request, "utf8");
    let argv;
    let stdinPayload;
    if (requestBytes.length <= INLINE_APPLY) {
      argv = ["/bin/sh", "-c", APPLY, "sh", "--request", requestBytes.toString("base64")];
    } else {
      if (requestBytes.length > MAX_STDIN_APPLY_BYTES) {
        throw new ToolError("Edit request exceeds helper limit");
      }
      argv = ["/bin/sh", "-c", APPLY_STDIN, "sh"];
      stdinPayload = requestBytes;
    }
    const result = await this.runBounded(turn, argv, {
      timeoutMs: this.publishTimeoutMs,
      maxBytes: 64 * 1024,
      lostIsUncertain: true,
      fenceOnTimeout: true,
      pipeStdin: stdinPayload !== undefined,
      stdinPayload,
      beforeSend,
    });
    let outcome;
    try {
      outcome = JSON.parse(result.stdout);
    } catch {
      outcome = undefined;
    }
    if (result.truncated || result.fenced || result.timedOut) {
      // Once the publish exceeded its output bound, timed out, or fenced the
      // turn before cleanup, never accept a buffered receipt as success: report
      // uncertainty through the normal path (R17-M4).
      throw new UncertainEffect("file publish");
    }
    if (outcome?.status === "applied") return false;
    if (outcome?.status === "conflict") {
      this.evictFileCache(file);
      this.recordFileObservation(file, undefined);
      throw new ToolError("The file changed since it was read on the target; read it again.");
    }
    if (result.stdinTimedOutBeforeDispatch) {
      // Stdin was never dispatched and the helper was confirmed stopped:
      // nothing was written, so fail cleanly without parking the session.
      throw new ToolError(
        "Timed out before delivering the edit request to the workspace helper; nothing was written.",
      );
    }
    if (result.forgotten) {
      // The helper ended unseen (E1) and its report is lost; it can never
      // publish now. Only the requested bytes on the target settle it.
      const now = await this.current(file).catch(() => null);
      if (now && sha256(now) === expect) return true;
      throw new UncertainEffect("file publish");
    }
    if (result.exitCode === 127) {
      // No helper ran (the executor exports none): nothing was written and
      // APPLY_STDIN never staged a persistent payload file.
      throw new ToolError(
        "The workspace Machine's execution helper is unavailable; nothing was written.",
      );
    }
    // A helper error leaves the file unchanged or exactly at the result;
    // read it again to tell which.
    const now = await this.current(file).catch(() => null);
    if (now === null) throw new UncertainEffect("file publish");
    if (now !== undefined && sha256(now) === expect) return false;
    throw new ToolError(
      `Writing ${file} failed: ${String(outcome?.error ?? result.stderr.trim()).slice(0, 500)}`,
    );
  }

  /**
   * Start `argv` on the target. A `readiness` probe (the projection's Git
   * state) runs outside any turn: the worker's ledger admits and tracks it
   * by its id prefix, one at a time.
   */
  async start(turn, argv, { readiness = false, pipeStdin = false, beforeSend } = {}) {
    const processId = `${readiness ? READINESS_PREFIX : "cowboy-agy-"}${randomUUID()}`;
    const result = await this.mutate(
      turn,
      "process/start",
      {
        processId,
        argv,
        cwd: url(this.root),
        env: {},
        tty: false,
        pipeStdin: Boolean(pipeStdin),
        arg0: null,
        envPolicy: ENV_POLICY,
      },
      { beforeSend },
    );
    if (result?.processId !== processId) throw new ToolError("Target process identity changed");
    return { processId, afterSeq: null, exitCode: null, closed: false };
  }

  /**
   * One `process/read`; returns the chunks and updates the cursor. Reads of
   * one process run one at a time, so a stop's drain and a waiting reader
   * never share a cursor, and a command's chunks land in its retained
   * output whichever reader took them.
   */
  read(process, waitMs, options) {
    const read = (process.reading ?? Promise.resolve()).then(() =>
      this.readOnce(process, waitMs, options),
    );
    process.reading = read.catch(() => {});
    return read;
  }

  async readOnce(
    process,
    waitMs,
    {
      lostIsUncertain = true,
      deadline,
      cleanup = false,
      retryPreDispatch = false,
      enforceDeadline = false,
      maxBytes = 65536,
    } = {},
  ) {
    // Checked when this read's turn in the chain comes: a reader ahead of
    // it may have confirmed the close or used the caller's remaining time.
    if (process.closed) return [];
    let remaining;
    if (deadline !== undefined) {
      remaining = deadline - this.now();
      if (remaining <= 0) return [];
      // Leave headroom before the absolute deadline on publish/cleanup reads
      // so normal quiet waits finish before the transport timeout fires (R16-M3).
      waitMs =
        enforceDeadline || cleanup
          ? Math.min(waitMs, remaining <= 50 ? 0 : Math.max(0, remaining - 50))
          : Math.min(waitMs, remaining);
    }
    const readWaitMs = Math.max(0, Math.floor(Number.isFinite(waitMs) ? waitMs : 0));
    const hardDeadline = deadline !== undefined && (enforceDeadline || cleanup);
    let dispatched = false;
    let closedBeforeDispatch = false;
    let timer;
    const deadlineSentinel = Symbol("read-deadline");
    let result;
    try {
      const callOpts =
        deadline !== undefined
          ? {
              ...(cleanup ? { cleanup: true } : {}),
              ...(hardDeadline ? { timeoutMs: Math.max(1, Math.ceil(remaining)) } : {}),
              beforeSend: () => {
                if (closedBeforeDispatch || process.closed || this.now() >= deadline) {
                  closedBeforeDispatch = true;
                  throw new Error("Execution unavailable; read deadline expired before dispatch");
                }
                dispatched = true;
              },
            }
          : undefined;
      const call = this.connection.call(
        "process/read",
        {
          processId: process.processId,
          afterSeq: process.afterSeq,
          maxBytes,
          waitMs: readWaitMs,
        },
        callOpts,
      );
      if (hardDeadline) {
        call.catch(() => {});
        const expired = new Promise((resolve) => {
          timer = setTimeout(
            () => {
              closedBeforeDispatch = true;
              resolve(deadlineSentinel);
            },
            Math.max(1, Math.ceil(remaining)),
          );
        });
        const raced = await Promise.race([call, expired]);
        if (raced === deadlineSentinel || this.now() >= deadline) {
          closedBeforeDispatch = true;
          if (dispatched && lostIsUncertain) throw new UncertainEffect("process/read");
          return [];
        }
        result = raced;
      } else {
        result = await call;
      }
    } catch (error) {
      // Apply the hard deadline to rejected replies BEFORE interpreting E1 (R18-L1).
      if (hardDeadline && this.now() >= deadline) {
        closedBeforeDispatch = true;
        if (dispatched && lostIsUncertain) throw new UncertainEffect("process/read");
        return [];
      }
      if (forgotten(error, process.processId)) {
        // E1: the executor forgot it, so it ended; its exit status and any
        // unread output are lost. Nothing more is sent for it.
        process.closed = true;
        process.forgotten = true;
        process.wake?.();
        return [];
      }
      if (!dispatched && closedBeforeDispatch) {
        return [];
      }
      if (retryPreDispatch && !dispatched && retryablePreAdmission(error)) {
        throw error;
      }
      // A started process whose state cannot be read, because the reply was
      // lost, stalled past the publish deadline, or the connection could not
      // be opened again, has an unknown outcome.
      if (
        lostIsUncertain &&
        (unknownOutcome(error) ||
          unreachable(error) ||
          (dispatched && error?.message === "Target request timed out"))
      ) {
        throw new UncertainEffect("process/read");
      }
      throw error;
    } finally {
      clearTimeout(timer);
    }
    const chunks = [];
    for (const chunk of result.chunks ?? []) {
      if (process.afterSeq !== null && chunk.seq <= process.afterSeq) {
        throw new ToolError("Repeated process output");
      }
      process.afterSeq = chunk.seq;
      let bytes = Buffer.from(chunk.chunk, "base64");
      if (chunk.stream === "stderr" && process.cwdFilter) {
        bytes = process.cwdFilter.push(bytes);
      }
      if (bytes.length > 0) {
        process.output?.push(bytes);
        chunks.push({ stream: chunk.stream, bytes });
      }
    }
    if (result.exited) process.exitCode = result.exitCode;
    if (result.closed) {
      if (process.cwdFilter) {
        const tail = process.cwdFilter.flush();
        if (tail.length > 0) {
          process.output?.push(tail);
          chunks.push({ stream: "stderr", bytes: tail });
        }
      }
      process.closed = true;
      // Another reader (StopCommand, expiry, cleanup) confirmed the close:
      // a quiet reader waiting on this process ends its wait.
      process.wake?.();
    }
    return chunks;
  }

  /**
   * Read `process` once before the absolute `deadline`: a one-second read while it
   * produces output, and after `LIMITS.quietReads` empty reads in a row a
   * read that waits for a notification naming the process instead. A quiet
   * wait ends one second before the deadline, so a one-second read still
   * sees an exit whose notification was lost.
   */
  async poll(process, deadline, options) {
    const listeners = this.connection.listeners;
    const remaining = deadline - this.now();
    if (remaining <= 0) return [];
    options = { ...options, deadline };
    const chunks =
      (process.quiet ?? 0) >= LIMITS.quietReads && listeners && remaining > 2000
        ? await this.notifiedRead(
            process,
            Math.min(LIMITS.quietWaitMs, remaining - 1000),
            deadline,
            options,
          )
        : await this.read(process, Math.max(1, Math.min(1000, remaining)), options);
    process.quiet = chunks.length || process.closed ? 0 : (process.quiet ?? 0) + 1;
    return chunks;
  }

  /**
   * Read without waiting; with nothing new, wait up to `waitMs` for an
   * executor notification naming the process (or the connection's close,
   * or another reader confirming its close) and read once more. It listens
   * before reading, so output arriving in between still ends the wait, and
   * no read is in flight while it waits. A wait that ends with no
   * notification returns nothing: the caller reads first on its next poll
   * if its deadline leaves time, so a lost notification costs one read per
   * `waitMs` and a reader never starts a read past its deadline.
   */
  async notifiedRead(process, waitMs, deadline, options) {
    const listeners = this.connection.listeners;
    let listener;
    let timer;
    const notified = new Promise((resolve) => {
      listener = (frame) => {
        if (frame.method === "closed" || frame.params?.processId === process.processId) {
          resolve(true);
        }
      };
      process.wake = () => resolve(true);
      timer = setTimeout(() => resolve(false), waitMs);
      listeners.add(listener);
    });
    try {
      const chunks = await this.read(process, 0, options);
      if (chunks.length || process.closed) return chunks;
      if (!(await notified) || process.closed || this.now() >= deadline) return [];
      return await this.read(process, 0, options);
    } finally {
      clearTimeout(timer);
      listeners.delete(listener);
      process.wake = undefined;
    }
  }

  /**
   * Pace trickling RunCommand reads to `ms`, waking immediately on process exit,
   * socket close, another reader confirming close, or turn/request abort.
   */
  async settle(process, ms, deadline, ...signals) {
    const wait = Math.min(ms, Math.max(0, deadline - this.now()));
    if (wait <= 0 || process.closed) return;
    const listeners = this.connection.listeners;
    let listener;
    let timer;
    const activeSignals = signals.filter(Boolean);
    if (activeSignals.some((sig) => sig.aborted)) return;
    let onAbort;
    try {
      await new Promise((resolve) => {
        const done = () => resolve();
        timer = setTimeout(done, wait);
        process.wake = done;
        onAbort = done;
        for (const sig of activeSignals) sig.addEventListener("abort", onAbort, { once: true });
        if (listeners) {
          listener = (frame) => {
            if (
              frame.method === "closed" ||
              (frame.method === "process/exited" && frame.params?.processId === process.processId)
            ) {
              done();
            }
          };
          listeners.add(listener);
        }
      });
    } finally {
      clearTimeout(timer);
      if (listener) listeners.delete(listener);
      if (onAbort) {
        for (const sig of activeSignals) sig.removeEventListener("abort", onAbort);
      }
      process.wake = undefined;
    }
  }

  /** Terminate `process`; `true` only once the target confirmed it closed
   * within `confirmMs`. */
  async terminate(process, confirmMs = 5000, { retryNotSent = false } = {}) {
    if (process.closed) return true;
    // One monotonic budget covers pre-dispatch wait, bounded stop reply grace,
    // reconnects and confirming reads (R18-M3, R18-L2). Each active caller
    // keeps its open confirmation window in `process.stopWaiters` so a queued
    // stop never dispatches after every caller has timed out.
    const deadline = this.now() + confirmMs;
    const waiter = { deadline };
    process.stopWaiters ??= new Set();
    process.stopWaiters.add(waiter);
    let waitedStopGrace = false;
    let joinedAttempt = undefined;
    let joinedBeforeSettled = false;
    try {
      while (!process.closed) {
        if (
          joinedAttempt &&
          joinedAttempt.settled &&
          joinedAttempt.error !== undefined &&
          joinedBeforeSettled
        ) {
          const failed = joinedAttempt;
          joinedAttempt = undefined;
          if (retryNotSent && failed.retryable) {
            const left = deadline - this.now();
            if (left <= 25 || process.closed) break;
            await new Promise((resolve) => setTimeout(resolve, 25));
            if (process.closed || this.now() >= deadline) break;
            continue;
          }
          throw failed.error;
        }
        const remaining = deadline - this.now();
        if (remaining <= 0) break;
        if (!process.stopAttempt) {
          let resolveDispatched;
          const onDispatched = new Promise((resolve) => {
            resolveDispatched = resolve;
          });
          const attempt = {
            dispatched: false,
            settled: false,
            error: undefined,
            retryable: false,
            onDispatched,
            promise: undefined,
          };
          // Share one transport call without imposing a short caller's timeoutMs
          // on longer-budget callers that join it (R17-M5) and keep its reply
          // tracked in connection.pending for shutdown drain (R18-M3).
          const stopCall = this.connection
            .call(
              "process/terminate",
              { processId: process.processId },
              {
                beforeSend: () => {
                  const now = this.now();
                  let hasOpenWaiter = false;
                  for (const active of process.stopWaiters) {
                    if (now < active.deadline) {
                      hasOpenWaiter = true;
                      break;
                    }
                  }
                  if (process.closed || !hasOpenWaiter) {
                    throw new Error(
                      "Execution unavailable; terminate deadline expired before dispatch",
                    );
                  }
                  attempt.dispatched = true;
                  resolveDispatched();
                },
              },
            )
            .then(
              () => {
                attempt.settled = true;
                resolveDispatched();
              },
              (error) => {
                attempt.settled = true;
                attempt.error = error;
                attempt.retryable =
                  (!attempt.dispatched && retryablePreAdmission(error)) || workerNotAdmitted(error);
                // Only a stop proved not admitted may be sent again; a stop that
                // may have been delivered stays latched so later callers only
                // observe via confirming reads.
                if (attempt.retryable && process.stopAttempt === attempt) {
                  process.stopAttempt = undefined;
                }
                resolveDispatched();
              },
            );
          attempt.promise = stopCall;
          process.stopAttempt = attempt;
        }
        const current = process.stopAttempt;
        if (current !== joinedAttempt) {
          joinedAttempt = current;
          joinedBeforeSettled = !current.settled;
          waitedStopGrace = false;
        }
        // Phase 1: wait for pre-dispatch admission (or pre-dispatch refusal).
        if (!current.settled && !current.dispatched) {
          const waitMs = deadline - this.now();
          if (waitMs <= 0) break;
          let timer;
          const expired = new Promise((resolve) => {
            timer = setTimeout(resolve, Math.max(1, Math.ceil(waitMs)));
          });
          try {
            await Promise.race([current.onDispatched, expired]);
          } finally {
            clearTimeout(timer);
          }
          if (process.closed || this.now() >= deadline) break;
        }
        // Phase 2: once dispatched, give the stop reply a bounded grace window
        // so a stalled terminate reply on an open connection never starves
        // confirming process/read checks (R18-M3).
        if (!current.settled && current.dispatched && !waitedStopGrace) {
          waitedStopGrace = true;
          const left = deadline - this.now();
          if (left <= 0) break;
          const graceMs = Math.min(500, Math.max(25, Math.floor(confirmMs / 4)), left);
          let timer;
          const graceExpired = new Promise((resolve) => {
            timer = setTimeout(resolve, Math.max(1, Math.ceil(graceMs)));
          });
          try {
            await Promise.race([current.promise, graceExpired]);
          } finally {
            clearTimeout(timer);
          }
          if (process.closed || this.now() >= deadline) break;
        }
        if (current.settled && current.error !== undefined && joinedBeforeSettled) {
          if (retryNotSent && current.retryable) {
            const left = deadline - this.now();
            // Do not sleep and retry when the 25ms backoff itself exceeds the deadline.
            if (left <= 25 || process.closed) break;
            await new Promise((resolve) => setTimeout(resolve, 25));
            if (process.closed || this.now() >= deadline) break;
            continue;
          }
          throw current.error;
        }
        if (!current.settled && !current.dispatched) continue;
        // Phase 3: confirm closure via process/read without sending another signal.
        const readLeft = deadline - this.now();
        if (readLeft <= 0 || process.closed) break;
        let readTimer;
        const readExpired = new Promise((resolve) => {
          readTimer = setTimeout(resolve, Math.max(1, Math.ceil(readLeft)));
        });
        try {
          await Promise.race([
            // Not sent at all once the deadline passed while it waited in
            // the reader chain.
            this.read(process, Math.min(500, readLeft), {
              lostIsUncertain: false,
              deadline,
              cleanup: true,
            }),
            readExpired,
          ]);
        } catch (error) {
          if (retryNotSent && retryablePreAdmission(error)) {
            const left = deadline - this.now();
            if (left <= 25 || process.closed) break;
            await new Promise((resolve) => setTimeout(resolve, 25));
            if (process.closed || this.now() >= deadline) break;
            continue;
          }
          throw error;
        } finally {
          clearTimeout(readTimer);
        }
      }
      return process.closed;
    } finally {
      process.stopWaiters.delete(waiter);
    }
  }

  /** Run a process to its end within bounds; stdout and stderr apart. */
  async runBounded(turn, argv, options) {
    // The turn's end waits for the process to finish (a publish helper is an
    // admitted effect like any request), within the call's own timeout.
    const run = this.runUntracked(turn, argv, options);
    const tracked = turn?.inflight ? run.catch(() => {}) : undefined;
    if (tracked) turn.inflight.add(tracked);
    try {
      return await run;
    } finally {
      if (tracked) turn.inflight.delete(tracked);
    }
  }

  async runUntracked(
    turn,
    argv,
    {
      timeoutMs,
      maxBytes,
      maxLines,
      lostIsUncertain = true,
      fenceOnTimeout = false,
      readiness = false,
      pipeStdin = false,
      stdinPayload = undefined,
      beforeSend,
    },
  ) {
    const process = await this.start(turn, argv, {
      readiness,
      pipeStdin: Boolean(pipeStdin || stdinPayload !== undefined),
      beforeSend,
    });
    const out = { stdout: [], stderr: [], size: 0, lines: 0 };
    const deadline = this.now() + timeoutMs;
    let truncated = false;
    let timedOut = false;
    let stdinTimedOutBeforeDispatch = false;
    let stdinDelivered = stdinPayload === undefined;
    let failure;
    try {
      if (stdinPayload !== undefined) {
        const chunk = Buffer.concat([stdinPayload, Buffer.from("\n")]).toString("base64");
        const writeId = randomUUID();
        const deadlineSentinel = Symbol("stdin-write-deadline");
        for (;;) {
          const remaining = deadline - this.now();
          if (remaining <= 0) {
            stdinTimedOutBeforeDispatch = true;
            break;
          }
          let dispatched = false;
          let preSendExpired = false;
          let writeClosed = false;
          const writeBeforeSend = () => {
            if (typeof beforeSend === "function") beforeSend();
            if (writeClosed || this.now() >= deadline) {
              preSendExpired = true;
              throw new ToolError("Timed out before delivering apply request to workspace helper.");
            }
            dispatched = true;
          };
          let reply;
          let timer;
          try {
            const writeCall = this.mutate(
              turn,
              "process/write",
              { processId: process.processId, chunk, writeId },
              { beforeSend: writeBeforeSend, timeoutMs: Math.max(1, Math.ceil(remaining)) },
            );
            writeCall.catch(() => {});
            const expired = new Promise((resolve) => {
              timer = setTimeout(
                () => resolve(deadlineSentinel),
                Math.max(1, Math.ceil(remaining)),
              );
            });
            const raced = await Promise.race([writeCall, expired]);
            if (raced === deadlineSentinel || this.now() >= deadline) {
              writeClosed = true;
              if (dispatched) {
                turn.uncertain ??= "process/write";
                throw new UncertainEffect("process/write");
              }
              stdinTimedOutBeforeDispatch = true;
              break;
            }
            reply = raced;
          } catch (error) {
            if (preSendExpired && !dispatched) {
              writeClosed = true;
              stdinTimedOutBeforeDispatch = true;
              break;
            }
            if (workerDefinitivelyRefused(error) || (!dispatched && notSent(error))) {
              writeClosed = true;
              throw new ToolError(
                "Execution unavailable before delivering the edit request to the workspace helper; nothing was written.",
              );
            }
            // Enforce the monotonic deadline before interpreting any other rejected
            // executor reply; a dispatched write preserves uncertainty unless the
            // reply proved non-admission above (R19-L1, R20-M2).
            if (this.now() >= deadline) {
              writeClosed = true;
              if (dispatched) {
                turn.uncertain ??= "process/write";
                throw new UncertainEffect("process/write");
              }
              stdinTimedOutBeforeDispatch = true;
              break;
            }
            if (dispatched && !notSent(error) && error?.message === "Target request timed out") {
              turn.uncertain ??= "process/write";
              throw new UncertainEffect("process/write");
            }
            // If the target executor itself reports the process already closed
            // (e.g. exit 127 when the helper is absent), poll to observe its
            // exit status rather than masking it. Local fence refusals and
            // unknown outcomes always fail closed.
            if (
              error?.remote !== undefined &&
              error.remote.code !== -32000 &&
              !unknownOutcome(error)
            ) {
              break;
            }
            throw error;
          } finally {
            clearTimeout(timer);
          }
          if (reply?.status === "accepted") {
            stdinDelivered = true;
            break;
          }
          if (reply?.status === "starting") {
            const pause = Math.min(100, deadline - this.now());
            if (pause <= 0) {
              stdinTimedOutBeforeDispatch = true;
              break;
            }
            await new Promise((resolve) => setTimeout(resolve, pause));
            continue;
          }
          break;
        }
      }
      const pollDeadline = stdinDelivered ? deadline : Math.min(deadline, this.now() + 5000);
      let readRefusedByCapacity = false;
      while (!process.closed && !timedOut && !stdinTimedOutBeforeDispatch) {
        const remaining = pollDeadline - this.now();
        if (remaining <= 0) {
          if (readRefusedByCapacity && lostIsUncertain && (stdinDelivered || !stdinPayload)) {
            throw new UncertainEffect("process/read");
          }
          if (stdinDelivered) {
            timedOut = true;
            break;
          }
          throw new ToolError("Failed to deliver apply request to workspace helper.");
        }
        let chunks;
        try {
          chunks = await this.poll(process, pollDeadline, {
            lostIsUncertain,
            retryPreDispatch: true,
            enforceDeadline: fenceOnTimeout,
          });
          readRefusedByCapacity = false;
        } catch (error) {
          if (retryablePreAdmission(error)) {
            readRefusedByCapacity = true;
            const left = pollDeadline - this.now();
            if (left > 0) {
              await new Promise((resolve) => setTimeout(resolve, Math.min(25, left)));
              continue;
            }
            if (lostIsUncertain && (stdinDelivered || !stdinPayload)) {
              throw new UncertainEffect("process/read");
            }
          }
          if (
            lostIsUncertain &&
            !(error instanceof UncertainEffect) &&
            (stdinDelivered || !stdinPayload)
          ) {
            throw new UncertainEffect("process/read");
          }
          throw error;
        }
        for (const { stream, bytes } of chunks) {
          const room = Math.max(0, maxBytes - out.size);
          const kept = bytes.subarray(0, room);
          out.size += kept.length;
          (stream === "stderr" ? out.stderr : out.stdout).push(kept);
          if (stream !== "stderr") out.lines += kept.toString().split("\n").length - 1;
          if (kept.length < bytes.length || (maxLines && out.lines > maxLines)) truncated = true;
        }
        if (truncated) break;
      }
    } catch (error) {
      failure = error;
      // Fenced before cleanup is awaited: a concurrent call of the turn
      // admits no mutation while this helper's outcome is unknown.
      if (error instanceof UncertainEffect && turn) this.fenceLost(turn, error.method);
    }
    // Only the ordinary poll's E1 settles an outcome; during cleanup below it
    // merely confirms the close and never replaces a timeout or failure.
    const ended =
      failure === undefined &&
      !timedOut &&
      !stdinTimedOutBeforeDispatch &&
      !truncated &&
      process.forgotten === true;
    // Fence an unproven publish before awaiting stop confirmation (which can
    // wait up to stopConfirmMs), so concurrent turn calls cannot mutate files
    // during cleanup — even after a capacity refusal followed by an empty final
    // poll (R16-M2).
    let fenced = false;
    if (
      fenceOnTimeout &&
      turn &&
      !process.closed &&
      !stdinTimedOutBeforeDispatch &&
      (stdinDelivered || !stdinPayload) &&
      (timedOut || truncated)
    ) {
      fenced = true;
      this.fenceLost(turn, "file publish");
    }
    // Whatever ended the loop, the process is not left running unconfirmed: a
    // helper that may still publish is an effect of unknown outcome.
    if (!process.closed) {
      // A slow-exiting process tree is observed for a bounded while before
      // its outcome counts as unknown.
      const closed = await this.terminate(process, LIMITS.stopConfirmMs, {
        retryNotSent: true,
      }).catch(() => false);
      if (!closed && !readiness) throw new UncertainEffect("process/terminate");
    }
    if (failure !== undefined) throw failure;
    return {
      exitCode: process.exitCode,
      stdout: Buffer.concat(out.stdout).toString(),
      stderr: Buffer.concat(out.stderr).toString(),
      truncated,
      timedOut,
      fenced,
      stdinTimedOutBeforeDispatch,
      // The process ended unseen (E1): its output may be incomplete.
      forgotten: ended,
    };
  }

  async runCommand(
    session,
    turn,
    args,
    progress = () => {},
    { decision, signal, sessionId, invocation } = {},
  ) {
    const callStart = this.now();
    const {
      command,
      command_id: id,
      timeout_seconds: timeout,
      wait_seconds: wait,
      background,
    } = args;
    // Validated before anything starts: a bad argument starts no process.
    if (background !== undefined && typeof background !== "boolean") {
      throw new ToolError("background must be a boolean");
    }
    if (background === true && id !== undefined) {
      throw new ToolError("Cannot combine background: true with command_id");
    }
    if (background === true && wait !== undefined) {
      throw new ToolError("Cannot combine background: true with wait_seconds");
    }
    if (
      wait !== undefined &&
      (!Number.isInteger(wait) || wait < 0 || wait > LIMITS.commandMaxSeconds)
    ) {
      throw new ToolError(`wait_seconds must be between 0 and ${LIMITS.commandMaxSeconds}`);
    }
    if (background === true || (typeof id === "string" && id.startsWith("bg-"))) {
      return await this.runBackgroundCommand(session, turn, args, {
        decision,
        signal,
        sessionId,
        invocation,
      });
    }
    let running;
    if (id !== undefined) {
      if (command !== undefined) throw new ToolError("Give either command or command_id");
      running = session.commands.get(id);
      if (!running) throw new ToolError(`No running command ${String(id)}`);
    } else {
      if (typeof command !== "string" || !command.trim() || command.length > 65536) {
        throw new ToolError("Invalid command");
      }
      const seconds = timeout ?? LIMITS.commandDefaultSeconds;
      if (!Number.isInteger(seconds) || seconds < 1 || seconds > LIMITS.commandMaxSeconds) {
        throw new ToolError(`timeout_seconds must be between 1 and ${LIMITS.commandMaxSeconds}`);
      }
      // From its start to its registration the command is part of the turn:
      // the turn's end waits for it, so its cleanup always sees the handle.
      const beforeSend = () => this.assertAuthorizedBeforeEffect(session, turn, decision, signal);
      // Persistent cwd is strictly scoped to a single foreground root session
      // (never shared with subagents; managed calls keep snapshot cwd).
      const persistCwd = !this.managed && session.parent === undefined;
      const startDir = persistCwd ? (session.shellCwd ?? this.root) : this.root;
      const tracksExitCwd =
        persistCwd && /(?:^|[\s;&|()`])(?:cd|pushd|popd)(?=$|[\s;&|()`])/.test(command);
      const cwdMarker =
        tracksExitCwd || (persistCwd && startDir !== this.root)
          ? randomUUID().replaceAll("-", "")
          : undefined;
      const registering = (async () => {
        beforeSend();
        const started = await this.start(
          turn,
          this.commandArgv(command, { cwd: startDir, cwdMarker, trackExitCwd: tracksExitCwd }),
          { beforeSend },
        );
        started.startedAt = this.now();
        started.deadline = this.now() + seconds * 1000;
        if (cwdMarker) started.cwdFilter = new CwdMarkerFilter(cwdMarker);
        // Every reader's chunks land here (see `read`).
        started.output = new Retained(LIMITS.commandOutput);
        session.commands.set(started.processId, started);
        // The deadline holds even when nobody reads the command again.
        started.timer = setTimeout(() => this.expire(session, started), seconds * 1000);
        started.timer.unref?.();
        return started;
      })();
      const tracked = registering.catch(() => {});
      turn.inflight?.add(tracked);
      try {
        running = await registering;
      } finally {
        turn.inflight?.delete(tracked);
      }
    }
    if (running.busy) throw new ToolError("Another call is reading this command");
    running.busy = true;
    try {
      const until = Math.min(running.deadline, callStart + (wait ?? Infinity) * 1000);
      // Output so far is shown while the command runs: a bounded tail, at
      // most every `progressMs` and only when it changed. No extra request
      // reaches the target; the reads are the ones the command needs anyway.
      let shown = this.now();
      let changed = false;
      while (!running.closed && this.now() < until) {
        let bytesRead = 0;
        for (const { bytes } of await this.poll(running, until, {
          maxBytes: LIMITS.bulkReadBytes,
        })) {
          bytesRead += bytes.length;
          changed ||= bytes.length > 0;
        }
        if (changed && !running.closed && this.now() - shown >= LIMITS.progressMs) {
          shown = this.now();
          changed = false;
          progress(running.output.peek(LIMITS.progressBytes));
        }
        // Continuous-stream throttling: a long-running command that trickles
        // less than half a bulk page settles briefly between reads (waking
        // immediately on process/exited or cancel) instead of polling every RTT.
        if (
          bytesRead > 0 &&
          !running.closed &&
          bytesRead < LIMITS.bulkReadBytes / 2 &&
          this.now() - (running.startedAt ?? this.now()) >= this.settleAfterMs &&
          until - this.now() > this.settleMs
        ) {
          await this.settle(running, this.settleMs, until, turn.abort?.signal, signal);
        }
      }
      let status;
      let cwdNote = "";
      if (running.closed) {
        status = `Exit code: ${running.exitCode ?? "unknown"}`;
        if (running.forgotten) {
          status +=
            " (the command's process ended while the connection to the workspace Machine was interrupted; its remaining output is unavailable)";
        }
        // Update foreground root session cwd only on clean exit 0.
        if (
          !this.managed &&
          session.parent === undefined &&
          running.exitCode === 0 &&
          running.cwdFilter?.cwd
        ) {
          const nextCwd = posix.resolve(running.cwdFilter.cwd);
          if (inside(this.root, nextCwd)) {
            session.shellCwd = nextCwd === this.root ? undefined : nextCwd;
          } else if (session.shellCwd !== undefined) {
            session.shellCwd = undefined;
            cwdNote = `\n[cowboy: shell cwd reset to workspace root ${this.root}]`;
          }
        }
      } else if (this.now() >= running.deadline) {
        let stopped;
        try {
          stopped = await this.terminate(running);
        } catch (error) {
          if (unknownOutcome(error)) throw new UncertainEffect("process/terminate");
          throw error;
        }
        status = stopped
          ? "Timed out; the command was stopped."
          : `Timed out; stopping it is not yet confirmed (command_id: ${running.processId}).`;
      } else {
        // Each continuation costs the agent a whole turn; say how long one
        // may wait so a long gate is read in few, long waits.
        const left = Math.max(1, Math.ceil((running.deadline - this.now()) / 1000));
        status =
          `Still running (command_id: ${running.processId}). ` +
          `Continue it with wait_seconds ${Math.min(left, LIMITS.commandMaxSeconds)} to wait for the rest of its ${left} s.`;
      }
      if (running.closed) this.forget(session, running);
      return `${status}\n${running.output.take()}${cwdNote}`;
    } finally {
      running.busy = false;
    }
  }

  /**
   * The argv of one RunCommand. A login shell, so /etc/profile and the
   * user's profile set PATH (Nix profiles, user tools) as in the user's own
   * terminal and as Claude's login-shell snapshot does; a profile that
   * changes directory is undone before the command runs. A managed
   * (read-only) call, and a shell whose syntax is unknown, keeps a plain
   * `-c`. Internal helpers stay `/bin/sh`.
   */
  commandArgv(command, { cwd = this.root, cwdMarker = undefined, trackExitCwd = false } = {}) {
    const name = posix.basename(this.shell);
    if (this.managed) return [this.shell, "-c", command];
    const startDir = cwd ?? this.root;
    if (name === "fish") {
      const fallbackNotify = cwdMarker
        ? `; builtin printf '\\x1e__COWBOY_CWD_${cwdMarker}__%s\\x1e' ${fishLiteral(this.root)} >&2`
        : "";
      const guard =
        startDir === this.root
          ? `builtin cd ${fishLiteral(this.root)}; or exit 1; builtin test (begin; builtin pwd -P; builtin printf x; end | builtin string collect) = ${fishLiteral(`${this.root}\nx`)}; or exit 1`
          : `if not builtin cd ${fishLiteral(startDir)} 2>/dev/null; builtin cd ${fishLiteral(this.root)}; or exit 1${fallbackNotify}; end; set -l __cp (begin; builtin pwd -P; builtin printf x; end | builtin string collect); builtin test "$__cp" = ${fishLiteral(`${startDir}\nx`)}; or builtin test "$__cp" = ${fishLiteral(`${this.root}\nx`)}; or exit 1`;
      const trap =
        trackExitCwd && cwdMarker
          ? `; function __cowboy_cwd_exit --on-process-exit %self; set -l __cs $status; if builtin test $__cs -eq 0; set -l __cp (builtin pwd -P 2>/dev/null); if builtin test -n "$__cp"; and builtin test "$__cp" != ${fishLiteral(startDir)}; builtin printf '\\x1e__COWBOY_CWD_${cwdMarker}__%s\\x1e' "$__cp" >&2; end; end; end`
          : "";
      return [this.shell, "-l", "-c", `${guard}${trap}\n${command}`];
    }
    if (POSIX_SHELLS.has(name)) {
      const b = name === "bash" || name === "zsh" ? "\\builtin" : "\\command";
      const fallbackNotify = cwdMarker
        ? `; ${b} printf '\\036__COWBOY_CWD_${cwdMarker}__%s\\036' ${posixLiteral(this.root)} >&2`
        : "";
      const guard =
        startDir === this.root
          ? `${b} cd -- ${posixLiteral(this.root)} || exit 1; ${b} test "$(${b} pwd -P; ${b} printf x)" = ${posixLiteral(`${this.root}\nx`)} || exit 1`
          : `${b} cd -- ${posixLiteral(startDir)} 2>/dev/null || { ${b} cd -- ${posixLiteral(this.root)} || exit 1${fallbackNotify}; }; __cowboy_d="$(${b} pwd -P; ${b} printf x)"; ${b} test "$__cowboy_d" = ${posixLiteral(`${startDir}\nx`)} || ${b} test "$__cowboy_d" = ${posixLiteral(`${this.root}\nx`)} || exit 1`;
      const trapBody = `__cowboy_s=$?; __cowboy_p=$(${b} pwd -P 2>/dev/null || true); if [ "$__cowboy_s" -eq 0 ] && [ -n "$__cowboy_p" ] && [ "$__cowboy_p" != ${posixLiteral(startDir)} ]; then ${b} printf '\\036__COWBOY_CWD_${cwdMarker}__%s\\036' "$__cowboy_p" >&2; fi`;
      const trap = trackExitCwd && cwdMarker ? `; ${b} trap ${posixLiteral(trapBody)} EXIT` : "";
      // The project's own tools, for a command the agent asked for; sourced
      // after the login files, which set PATH.
      const file = this.connection.projectEnvironment?.activation;
      const activation = file
        ? `if [ -r ${posixLiteral(file)} ]; then . ${posixLiteral(file)}; fi\n`
        : "";
      return [this.shell, "-l", "-c", `${guard}${trap}\n${activation}${command}`];
    }
    return [this.shell, "-c", command];
  }

  /**
   * A command's deadline passed: stop it. The timer is independent of
   * readers: while one is busy it is armed again, so the deadline holds even
   * when that reader returns before it.
   */
  async expire(session, running) {
    // The turn's cleanup owns the stop while it runs and re-arms the timer
    // itself when the close stays unconfirmed.
    if (
      this.closing ||
      running.closed ||
      running.cleaning > 0 ||
      session.commands.get(running.processId) !== running
    ) {
      return;
    }
    if (running.busy) {
      running.timer = setTimeout(() => this.expire(session, running), 1000);
      running.timer.unref?.();
      return;
    }
    running.busy = true;
    try {
      if (await this.terminate(running).catch(() => false)) this.forget(session, running);
      else if (!this.closing && !(running.cleaning > 0)) {
        // Not confirmed yet: try again; the handle stays until it is.
        running.timer = setTimeout(() => this.expire(session, running), 5000);
        running.timer.unref?.();
      }
    } finally {
      running.busy = false;
    }
  }

  async callBackgroundCommand(
    session,
    turn,
    action,
    argumentsObj,
    operation,
    { decision, signal },
  ) {
    const reply = await this.extensions.call(
      this.connection,
      "cowboy_execute",
      { action, arguments: argumentsObj, operation },
      { beforeSend: () => this.assertAuthorizedBeforeEffect(session, turn, decision, signal) },
    );
    return parseCommandReply(reply, action);
  }

  async observeBackgroundStart(operation, commandId, beforeSend) {
    const receipt = parseCommandReply(
      await this.extensions.call(
        this.connection,
        "cowboy_receipt",
        { domain: "commands", operation },
        { beforeSend },
      ),
    );
    const command = receipt?.status === "committed" ? receipt.command : undefined;
    if (isCommandResponse(command) && command.status !== "starting") return command;
    const id = command?.command_id ?? commandId;
    if (!id || !this.extensions.has("cowboy_read")) return undefined;
    return parseCommandReply(
      await this.extensions.call(
        this.connection,
        "cowboy_read",
        { code: `return await cowboy.commands.read(${JSON.stringify(id)}, {max_bytes:1});` },
        { beforeSend },
      ),
    );
  }

  async runBackgroundCommand(session, turn, args, { decision, signal, sessionId, invocation }) {
    if (this.managed || session.parent !== undefined) {
      throw new ToolError(
        "Background commands are not available inside a subagent or managed call.",
      );
    }
    if (!this.extensions?.has("cowboy_execute")) {
      throw new ToolError("Background commands are not available in this session.");
    }
    const { command, command_id: id, timeout_seconds: timeout, wait_seconds: wait } = args;
    if (id !== undefined) {
      if (command !== undefined) throw new ToolError("Give either command or command_id");
      const readArgs = { command_id: id };
      if (wait !== undefined) readArgs.wait_seconds = Math.min(wait, 30);
      const operation = `bg-read-${randomUUID().replaceAll("-", "").slice(0, 24)}`;
      const data = await this.callBackgroundCommand(
        session,
        turn,
        "commands.read",
        readArgs,
        operation,
        { decision, signal },
      );
      const meta = [`status=${data.status ?? "unknown"}`];
      if (data.exit_code !== undefined && data.exit_code !== null) {
        meta.push(`exit_code=${data.exit_code}`);
      }
      if (data.reason) meta.push(`reason=${data.reason}`);
      if (data.truncated) meta.push("truncated=true");
      if (data.output_evicted) meta.push("output_evicted=true");
      const header = `[${data.command_id ?? id} ${meta.join(" ")}]`;
      const output = typeof data.output === "string" ? data.output : "";
      return output ? `${header}\n${output}` : header;
    }
    if (this.extensions?.supportsBackgroundCommands?.() !== true) {
      await this.syncCapabilities();
    }
    if (this.extensions?.supportsBackgroundCommands?.() !== true) {
      throw new ToolError("Background commands are not enabled on this Machine or Controller.");
    }
    if (typeof command !== "string" || !command.trim() || command.length > 65536) {
      throw new ToolError("Invalid command");
    }
    const seconds = timeout ?? 600;
    if (!Number.isInteger(seconds) || seconds < 1 || seconds > 14_400) {
      throw new ToolError("timeout_seconds must be between 1 and 14400");
    }
    // Pass current shellCwd without ever mutating it for background commands.
    const startArgs = { command, timeout_seconds: seconds };
    if (session.shellCwd !== undefined && session.shellCwd !== this.root) {
      startArgs.cwd = session.shellCwd;
    }
    const data = await this.backgroundInvocations.start(
      sessionId,
      invocation,
      startArgs,
      (operation) =>
        this.callBackgroundCommand(session, turn, "commands.start", startArgs, operation, {
          decision,
          signal,
        }),
      (operation, commandId) =>
        this.observeBackgroundStart(operation, commandId, () =>
          this.assertAuthorizedBeforeEffect(session, turn, decision, signal),
        ),
    );
    const { command_id: cmdId, status } = data;
    const deadline = data.deadline_ms !== undefined ? ` deadline_ms=${data.deadline_ms}` : "";
    return `Started background command ${cmdId} (status=${status}${deadline}). Matrix will deliver a [Matrix] completion notice when it exits; you may end your turn or inspect/stop it with RunCommand/StopCommand.`;
  }

  async stopCommand(session, turn, { command_id: id }, { decision, signal } = {}) {
    if (typeof id === "string" && id.startsWith("bg-")) {
      if (this.managed || session.parent !== undefined) {
        throw new ToolError(
          "Background commands are not available inside a subagent or managed call.",
        );
      }
      if (!this.extensions?.has("cowboy_execute")) {
        throw new ToolError("Background commands are not available in this session.");
      }
      const operation = `bg-stop-${randomUUID().replaceAll("-", "").slice(0, 24)}`;
      const data = await this.callBackgroundCommand(
        session,
        turn,
        "commands.stop",
        { command_id: id },
        operation,
        { decision, signal },
      );
      if (!isCommandResponse(data) || data.command_id !== id) {
        throw new ToolError("Malformed background command Stop reply.");
      }
      const { status, cleanup_state: cleanup } = data;
      const action =
        status === "stopped" ? "Stopped" : status === "stopping" ? "Stopping" : "Observed";
      return `${action} background command ${id} (status=${status}, cleanup=${cleanup ?? "unknown"}).`;
    }
    const running = typeof id === "string" ? session.commands.get(id) : undefined;
    if (!running) throw new ToolError(`No running command ${String(id)}`);
    let closed;
    try {
      closed = await this.terminate(running);
    } catch (error) {
      if (unknownOutcome(error)) throw new UncertainEffect("process/terminate");
      throw error;
    }
    // The handle is kept until the target confirmed the process closed.
    if (!closed) return `Stopping ${id} is not yet confirmed; call StopCommand again.`;
    this.forget(session, running);
    return `Stopped ${id}.\n${running.output.take()}`;
  }

  /**
   * Start a subagent, or keep waiting for one, and return its report once it
   * ends. The turn stays open while this waits (the subagent's own tool calls
   * need it), so a wait never exceeds `LIMITS.subagentWaitSeconds`; a longer
   * task returns its id to wait for again.
   */
  async subagent(sessionId, turn, args, { decision, signal, callId } = {}) {
    const {
      prompt,
      description,
      role,
      type_name: typeName,
      workspace,
      background,
      subagent_id: id,
      wait_seconds: wait,
      model,
    } = args;
    const host = this.subagents;
    if (host === undefined) throw new ToolError("Subagents are not available in this session.");
    if (
      wait !== undefined &&
      (!Number.isInteger(wait) || wait < 0 || wait > LIMITS.subagentWaitSeconds)
    ) {
      throw new ToolError(`wait_seconds must be between 0 and ${LIMITS.subagentWaitSeconds}`);
    }
    const beforeSend = () =>
      this.assertAuthorizedBeforeEffect(this.session(sessionId), turn, decision, signal);
    let childId = id;
    if (id !== undefined) {
      if (
        prompt !== undefined ||
        description !== undefined ||
        model !== undefined ||
        role !== undefined ||
        typeName !== undefined ||
        workspace !== undefined ||
        background !== undefined
      ) {
        throw new ToolError("Give either prompt or subagent_id");
      }
      if (typeof id !== "string" || !id) throw new ToolError("Invalid subagent_id");
      if (isDurableSubagentId(id)) {
        const waitSignal =
          turn.abort?.signal && signal
            ? AbortSignal.any([turn.abort.signal, signal])
            : (turn.abort?.signal ?? signal);
        const outcome = await waitDurableSubagent(this, id, wait, {
          signal: waitSignal,
          beforeSend,
        });
        return renderSubagent(id, outcome);
      }
    } else {
      if (typeof prompt !== "string" || !prompt.trim()) {
        throw new ToolError("prompt (or the subagent_id of a running subagent) is required");
      }
      if (Buffer.byteLength(prompt) > LIMITS.subagentPromptBytes) {
        throw new ToolError(`prompt is larger than ${LIMITS.subagentPromptBytes} bytes`);
      }
      if (description !== undefined && typeof description !== "string") {
        throw new ToolError("description must be text");
      }
      if (role !== undefined && (typeof role !== "string" || !role.trim() || role.length > 80)) {
        throw new ToolError("role must be a non-empty string up to 80 characters");
      }
      if (
        typeName !== undefined &&
        (typeof typeName !== "string" || !typeName.trim() || typeName.length > 64)
      ) {
        throw new ToolError("type_name must be a valid subagent type name");
      }
      if (
        model !== undefined &&
        (typeof model !== "string" || !model.trim() || model.length > 256)
      ) {
        throw new ToolError("model must be a non-empty model ID string");
      }
      const wsMode = workspace === undefined ? "inherit" : workspace;
      if (wsMode !== "inherit" && wsMode !== "share" && wsMode !== "branch") {
        throw new ToolError('workspace must be "inherit", "share", or "branch"');
      }
      if (background !== undefined && typeof background !== "boolean") {
        throw new ToolError("background must be a boolean");
      }
      const isBackground = background === true;
      if (isBackground && wsMode === "inherit") {
        throw new ToolError(
          'background: true requires an isolated worktree (workspace: "share" or "branch").',
        );
      }
      if (typeName && host.definitions && !host.definitions.get(typeName.trim())) {
        await this.readDurableSubagentList(host, beforeSend);
      }
      const def = host.definitions?.resolve(typeName) ?? {
        name: typeName ?? "self",
        builtIn: true,
      };
      if (wsMode === "share" || wsMode === "branch" || isBackground) {
        if (this.extensions?.needsCapabilitySync?.()) {
          await this.syncCapabilities();
        }
        if (!def.builtIn) {
          await syncDurableDefinition(this, def, { beforeSend });
        }
        const waitSignal =
          turn.abort?.signal && signal
            ? AbortSignal.any([turn.abort.signal, signal])
            : (turn.abort?.signal ?? signal);
        const { subagentId, outcome } = await startDurableSubagent(
          this,
          {
            sessionId,
            turnNonce: turn.turnNonce,
            callId,
            typeName: def.name,
            role: (role ?? description ?? def.name).trim().slice(0, 80),
            prompt,
            workspace: wsMode,
            background: isBackground,
            ...(model !== undefined ? { model: model.trim() } : {}),
            waitSeconds: wait,
          },
          { beforeSend, signal: waitSignal },
        );
        return renderSubagent(subagentId, outcome);
      }
      childId = await host.start(
        sessionId,
        {
          prompt,
          description,
          ...(role !== undefined ? { role: role.trim() } : {}),
          ...(typeName !== undefined ? { typeName: def.name } : {}),
          ...(model !== undefined ? { model: model.trim() } : {}),
        },
        { parentFacadeTurn: turn, decision, signal },
      );
    }
    const outcome = await host.wait(
      sessionId,
      childId,
      (wait ?? LIMITS.subagentWaitSeconds) * 1000,
      turn.abort?.signal,
    );
    return renderSubagent(childId, outcome);
  }

  async sendSubagentMessage(sessionId, turn, args, { decision, signal, callId } = {}) {
    const { subagent_id: id, message, wait_seconds: wait, background } = args;
    const host = this.subagents;
    if (host === undefined) throw new ToolError("Subagents are not available in this session.");
    if (typeof id !== "string" || !id) throw new ToolError("Invalid subagent_id");
    if (typeof message !== "string" || !message.trim()) {
      throw new ToolError("message must be non-empty text");
    }
    if (Buffer.byteLength(message) > LIMITS.subagentPromptBytes) {
      throw new ToolError(`message is larger than ${LIMITS.subagentPromptBytes} bytes`);
    }
    if (
      wait !== undefined &&
      (!Number.isInteger(wait) || wait < 0 || wait > LIMITS.subagentWaitSeconds)
    ) {
      throw new ToolError(`wait_seconds must be between 0 and ${LIMITS.subagentWaitSeconds}`);
    }
    if (background !== undefined && typeof background !== "boolean") {
      throw new ToolError("background must be a boolean");
    }
    const beforeSend = () =>
      this.assertAuthorizedBeforeEffect(this.session(sessionId), turn, decision, signal);
    if (isDurableSubagentId(id)) {
      if (this.extensions?.needsCapabilitySync?.()) {
        await this.syncCapabilities();
      }
      const waitSignal =
        turn.abort?.signal && signal
          ? AbortSignal.any([turn.abort.signal, signal])
          : (turn.abort?.signal ?? signal);
      const outcome = await sendDurableSubagentMessage(
        this,
        {
          sessionId,
          turnNonce: turn.turnNonce,
          callId,
          subagentId: id,
          message,
          waitSeconds: wait,
          background: background === true,
        },
        { beforeSend, signal: waitSignal },
      );
      return renderSubagent(id, outcome);
    }
    if (background === true) {
      throw new ToolError("background: true is only supported for durable subagents.");
    }
    await host.reopen(sessionId, id, message, { parentFacadeTurn: turn, decision, signal });
    const outcome = await host.wait(
      sessionId,
      id,
      (wait ?? LIMITS.subagentWaitSeconds) * 1000,
      turn.abort?.signal,
    );
    return renderSubagent(id, outcome);
  }

  async readDurableSubagentList(host, beforeSend) {
    if (this.extensions?.needsCapabilitySync?.()) await this.syncCapabilities();
    const list = await listDurableSubagents(this, { beforeSend });
    for (const definition of list.definitions) {
      if (host.definitions && !host.definitions.get(definition.name)) {
        host.definitions.define(definition);
      }
    }
    return list;
  }

  async manageSubagents(sessionId, turn, args, { decision, signal } = {}) {
    const { action, subagent_id: singleId, subagent_ids: ids } = args;
    const host = this.subagents;
    if (host === undefined) throw new ToolError("Subagents are not available in this session.");
    const beforeSend = () =>
      this.assertAuthorizedBeforeEffect(this.session(sessionId), turn, decision, signal);
    if (action === "list") {
      const local = host.listLocal?.(sessionId) ?? [];
      const list = await this.readDurableSubagentList(host, beforeSend);
      const durable = list.subagents.map((item) => ({
        subagent_id: item.subagent_id,
        type_name: item.type_name,
        role: item.role,
        state: item.state,
        workspace: item.workspace,
        workspace_path: item.workspace_path,
        branch: item.branch ?? null,
        tier: "durable",
        turns: item.turns ?? 0,
        active_turn_seq: item.active_turn_seq ?? 0,
      }));
      return JSON.stringify(
        {
          subagents: [...local, ...durable],
          definitions: host.definitions?.list() ?? list.definitions,
        },
        null,
        2,
      );
    }
    if (action === "status") {
      const targetId =
        typeof singleId === "string" && singleId
          ? singleId
          : Array.isArray(ids) && typeof ids[0] === "string" && ids[0]
            ? ids[0]
            : undefined;
      if (!targetId) {
        throw new ToolError("ManageSubagents action 'status' requires subagent_id.");
      }
      if (isDurableSubagentId(targetId)) {
        const view = await readDurableSubagent(this, targetId, { beforeSend });
        return JSON.stringify({ subagent: view }, null, 2);
      }
      const localStatus = host.statusLocal?.(sessionId, targetId);
      if (!localStatus) throw new ToolError(`No subagent ${targetId}`);
      return JSON.stringify({ subagent: localStatus }, null, 2);
    }
    if (action === "kill") {
      if (!Array.isArray(ids) || ids.length === 0 || ids.some((x) => typeof x !== "string" || !x)) {
        throw new ToolError(
          "ManageSubagents action 'kill' requires a non-empty subagent_ids array.",
        );
      }
      const killed = [];
      const durableIds = ids.filter((id) => isDurableSubagentId(id));
      const localIds = ids.filter((id) => !isDurableSubagentId(id));
      if (durableIds.length > 0) {
        const views = await killDurableSubagents(this, durableIds, { beforeSend });
        for (const v of views) {
          if (v?.subagent_id) killed.push(v.subagent_id);
        }
        if (views.length === 0) killed.push(...durableIds);
      }
      for (const id of localIds) {
        await host.kill(sessionId, id);
        killed.push(id);
      }
      return JSON.stringify({ killed }, null, 2);
    }
    if (action === "kill_all") {
      if (this.extensions?.needsCapabilitySync?.()) {
        await this.syncCapabilities();
      }
      const killed = [...(await host.killAll(sessionId))];
      if (this.extensions?.supportsDurableSubagents?.() === true) {
        const views = await killAllDurableSubagents(this, { beforeSend });
        for (const v of views) {
          if (v?.subagent_id) killed.push(v.subagent_id);
        }
      }
      return JSON.stringify({ killed }, null, 2);
    }
    throw new ToolError("ManageSubagents action must be 'list', 'status', 'kill', or 'kill_all'.");
  }

  async defineSubagent(sessionId, turn, args, { decision, signal } = {}) {
    const host = this.subagents;
    if (host === undefined) throw new ToolError("Subagents are not available in this session.");
    const def = host.defineType(args);
    if (this.extensions?.needsCapabilitySync?.()) {
      await this.syncCapabilities();
    }
    if (this.extensions?.supportsDurableSubagents?.() === true) {
      const beforeSend = () =>
        this.assertAuthorizedBeforeEffect(this.session(sessionId), turn, decision, signal);
      await syncDurableDefinition(this, def, { beforeSend });
    }
    return `Defined subagent type "${def.name}" (enable_write_tools=${def.enableWriteTools}, enable_mcp_tools=${def.enableMcpTools}).`;
  }

  async stopSubagent(
    sessionId,
    turn,
    { subagent_id: id, expected_target: target },
    { decision, signal } = {},
  ) {
    const host = this.subagents;
    if (host === undefined) throw new ToolError("Subagents are not available in this session.");
    if (typeof id !== "string" || !id) throw new ToolError("Invalid subagent_id");
    if (isDurableSubagentId(id)) {
      const beforeSend = () =>
        this.assertAuthorizedBeforeEffect(this.session(sessionId), turn, decision, signal);
      return renderSubagent(id, await stopDurableSubagent(this, id, target, { beforeSend }));
    }
    return renderSubagent(id, await host.stop(sessionId, id));
  }
}

/**
 * What a subagent call tells the model: its report, or how to keep waiting.
 * A failed one is a tool error, so the model does not take its text for a
 * report.
 */
export function renderSubagent(id, outcome) {
  switch (outcome?.state) {
    case "stopping":
      return `Stopping durable subagent ${id}. Inspect its turn with ManageSubagents(action="status").`;
    case "running":
      if (outcome.durable) {
        return outcome.background
          ? `Durable subagent ${id} is running in the background${outcome.workspaceCwd ? ` (${outcome.workspaceCwd})` : ""}. Matrix will deliver a [Matrix] completion notice when it finishes; use Subagent(subagent_id="${id}") to check status, StopSubagent to stop it, or ManageSubagents(kill) to terminate it.`
          : `Durable subagent ${id} is still running${outcome.workspaceCwd ? ` (${outcome.workspaceCwd})` : ""}. Call Subagent with subagent_id "${id}" (and no prompt) to keep waiting, or end your turn to receive a [Matrix] completion notice.`;
      }
      return `Subagent ${id} is still running. Call Subagent with subagent_id "${id}" (and no prompt) to keep waiting, or StopSubagent to stop it. It is stopped when your turn ends.`;
    case "completed":
      return `Subagent ${id} finished.\n\n${outcome.report || "(it reported nothing)"}`;
    case "cancelled":
      return `Subagent ${id} was stopped${outcome.report ? `. What it had said:\n\n${outcome.report}` : "."}`;
    default:
      throw new ToolError(`Subagent ${id} failed: ${outcome?.error ?? "unknown error"}`);
  }
}

/**
 * Serve MCP (newline-delimited JSON-RPC) on one relay stream. `sessionOf`
 * maps the stream's channel to its ACP session when a tool is called.
 */
const RELAY_WRITE_TIMEOUT_MS = 10_000;

export function serveMcp(stream, facade, sessionOf, policyOf = () => undefined) {
  const activeCalls = new Map();
  let streamEnded = false;
  const abortAllCalls = () => {
    for (const entry of activeCalls.values()) {
      entry.cancelled = true;
      entry.controller.abort();
    }
  };
  let buffered = "";
  stream.setEncoding("utf8");
  const send = (message) =>
    new Promise((resolve) => {
      if (stream.destroyed || stream.writableEnded || stream.writable === false) {
        return resolve(false);
      }
      let settled = false;
      const done = (ok) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        stream.off("close", onClose);
        stream.off("error", onError);
        resolve(ok);
      };
      const onClose = () => done(false);
      const onError = () => done(false);
      // R2-M15: Bound stalled relay writes so an unread pipe cannot hold ownership forever.
      const timer = setTimeout(() => {
        try {
          stream.destroy();
        } catch {
          // Ignore destroy errors.
        }
        done(false);
      }, RELAY_WRITE_TIMEOUT_MS);
      stream.once("close", onClose);
      stream.once("error", onError);
      try {
        stream.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`, (err) => done(!err));
      } catch {
        done(false);
      }
    });
  const relayId = facade.registerRelay(sessionOf, {
    send,
    isRoot: !policyOf()?.isSubagent,
  });
  stream.once("end", () => {
    streamEnded = true;
    facade.backgroundInvocations.disconnect(relayId);
    abortAllCalls();
  });
  stream.once("close", () => {
    streamEnded = true;
    abortAllCalls();
    facade.unregisterRelay(relayId);
  });
  stream.on("error", () => {
    streamEnded = true;
    abortAllCalls();
  });

  // R3-H7 & R2-H14: Every ID-bearing reply (including initialize, ping, tools/list,
  // tools/call, duplicate -32600, -32601, and -32603) flows through one per-callKey
  // ownership map with a synchronous `committed` latch and shared `sendPromise`.
  const commitFor = (entry, id, buildMessage) => {
    if (entry.committed || entry.suppressed) return Promise.resolve(false);
    entry.committed = true;
    let body;
    try {
      body = buildMessage(entry);
    } catch {
      body = { error: { code: -32603, message: "Internal error" } };
    }
    entry.sendPromise = send({ id, ...body });
    return entry.sendPromise;
  };

  const handle = async (message) => {
    const { id, method, params } = message;
    if (id === undefined || id === null) {
      if (
        (method === "notifications/cancelled" ||
          method === "$/cancel_request" ||
          method === "$/cancelRequest") &&
        params?.requestId !== undefined
      ) {
        const key = JSON.stringify(params.requestId);
        const active = activeCalls.get(key);
        if (active) {
          // R3-H7: Never delete activeCalls[key] on cancellation; mark cancelled & abort only.
          active.cancelled = true;
          active.controller.abort();
        }
      }
      return;
    }

    const callKey = JSON.stringify(id);
    if (activeCalls.has(callKey)) {
      const existing = activeCalls.get(callKey);
      existing.cancelled = true;
      existing.controller.abort();
      if (!existing.committed) {
        existing.committed = true;
        existing.suppressed = true;
        existing.sendPromise = send({
          id,
          error: { code: -32600, message: "Duplicate active MCP request ID" },
        });
      }
      return;
    }

    const entry = {
      controller: new AbortController(),
      cancelled: false,
      suppressed: false,
      committed: false,
      sendPromise: null,
    };
    activeCalls.set(callKey, entry);

    try {
      if (method === "initialize") {
        await commitFor(entry, id, () => ({
          result: {
            protocolVersion:
              typeof params?.protocolVersion === "string" ? params.protocolVersion : "2024-11-05",
            capabilities: { tools: { listChanged: true } },
            serverInfo: { name: "matrix", version: "1.0.0" },
          },
        }));
        return;
      }
      if (method === "ping") {
        await commitFor(entry, id, () => ({ result: {} }));
        return;
      }
      if (method === "tools/list") {
        // agy 1.5.26+ otherwise hides these tools behind `call_mcp_tool`.
        await commitFor(entry, id, () => ({
          result: { tools: facade.tools(policyOf()).map(alwaysLoad) },
        }));
        return;
      }
      if (method === "tools/call") {
        if (streamEnded || stream.destroyed || stream.writableEnded) {
          return;
        }
        if (facade.closing) {
          await commitFor(entry, id, () => ({
            result: {
              isError: true,
              content: [{ type: "text", text: "Antigravity proxy is shutting down" }],
            },
          }));
          return;
        }
        const sid = sessionOf();
        const trackedTurn = facade.beginCall(sid);
        let delivered = false;
        try {
          try {
            delivered = await facade.callForMcp(sid, params?.name, params?.arguments, relayId, {
              signal: entry.controller.signal,
              commitReply: (buildMessage) => commitFor(entry, id, buildMessage),
              channelPolicy: policyOf(),
              callId: String(id),
              invocationId: JSON.stringify(id),
            });
          } catch {
            delivered = await commitFor(entry, id, () => ({
              error: { code: -32603, message: "Internal error" },
            }));
          }
        } finally {
          if (!delivered) {
            facade.markRelayAmbiguous(sid, relayId);
          }
          facade.endCall(trackedTurn);
        }
        return;
      }
      await commitFor(entry, id, () => ({
        error: { code: -32601, message: "Method not found" },
      }));
    } catch {
      await commitFor(entry, id, () => ({
        error: { code: -32603, message: "Internal error" },
      }));
    } finally {
      if (entry.sendPromise) await entry.sendPromise.catch(() => {});
      if (activeCalls.get(callKey) === entry) activeCalls.delete(callKey);
    }
  };
  stream.on("data", (chunk) => {
    buffered += chunk;
    if (buffered.length > 16 * 1024 * 1024) return stream.destroy();
    let newline;
    while ((newline = buffered.indexOf("\n")) >= 0) {
      const line = buffered.slice(0, newline);
      buffered = buffered.slice(newline + 1);
      if (!line.trim()) continue;
      let message;
      try {
        message = JSON.parse(line);
      } catch {
        stream.destroy();
        return;
      }
      handle(message).catch(() => {});
    }
  });
}
