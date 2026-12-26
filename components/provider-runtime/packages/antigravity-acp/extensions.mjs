// The session's extensions for `agy`: Cowboy MCP, the folder's MCP bindings
// (Suger, ...), Zion memory's tools, and owner-authored target `~/.claude.json`
// stdio MCP servers (R2). The worker runs the servers on the target and answers
// for them (`src/worker_execution/extension_broker.rs`); this side only lists
// their tools as tools of the one `cowboy` facade server, so `agy`'s
// PreToolUse gate keeps a single closed namespace (`mcp_matrix_*`), and
// forwards each call, which the worker admits only inside the active turn.
import { remoteMessage, UncertainEffect, unknownOutcome } from "./facade-tools.mjs";

const TOOL_NAME = /^[A-Za-z0-9_-]{1,64}$/;
const ACK_PROTOCOL_VERSION = 1;
// Safely above Phase 1 (40 s) + Phase 2 (15 s) + margin.
const EXTENSIONS_DISCOVERY_TIMEOUT_MS = 70_000;
// Safely below the worker's 15 s PendingAck deadline.
const EXTENSION_ACK_TIMEOUT_MS = 12_000;
const CONTROL_SUFFIXES = ["status", "read", "execute", "receipt"];
const CONTROL_TOOLS = new Set(
  CONTROL_SUFFIXES.flatMap((suffix) => [`matrix_${suffix}`, `cowboy_${suffix}`]),
);

async function acknowledgeCall(connection, cowboyAck) {
  const callId = cowboyAck?.callId;
  if (typeof callId !== "string" || !callId) return;
  let ack;
  try {
    ack = await connection.call(
      "cowboy/extensionCallAck",
      { callId },
      { timeoutMs: EXTENSION_ACK_TIMEOUT_MS },
    );
  } catch {
    throw new UncertainEffect("tools/call", callId);
  }
  if (ack?.acknowledged !== true) {
    throw new UncertainEffect("tools/call", callId);
  }
}

export class Extensions {
  constructor(
    { tools = [], instructions = "", guidance = [], capabilities = {} } = {},
    { memoryServer } = {},
  ) {
    this.listed = [];
    this.routes = new Map();
    this.aliases = new Map();
    for (const tool of Array.isArray(tools) ? tools : []) {
      if (!TOOL_NAME.test(tool?.name ?? "") || this.routes.has(tool.name)) continue;
      const server = typeof tool.server === "string" ? tool.server : "";
      const original = String(tool.tool ?? tool.name);
      const origin =
        tool.origin ??
        (server === "cowboy" || (server === "matrix" && CONTROL_TOOLS.has(original))
          ? "cowboy_core"
          : memoryServer && server === memoryServer
            ? "cowboy_memory"
            : "user_mcp");
      this.routes.set(tool.name, { server, tool: original, origin });
      this.listed.push({
        name: tool.name,
        description: typeof tool.description === "string" ? tool.description : "",
        inputSchema: tool.inputSchema ?? { type: "object" },
      });
    }
    // A mixed-version worker may expose only one spelling. Route the other
    // spelling to that exact discovered core tool, never to a user MCP tool,
    // and without retrying a submitted effect or changing its operation ID.
    for (const suffix of CONTROL_SUFFIXES) {
      const pair = [`matrix_${suffix}`, `cowboy_${suffix}`];
      for (const [requested, alternate] of [pair, [...pair].reverse()]) {
        const route = this.routes.get(alternate);
        if (
          !this.routes.has(requested) &&
          route?.origin === "cowboy_core" &&
          route.tool === alternate
        ) {
          this.routes.set(requested, route);
          this.aliases.set(requested, alternate);
        }
      }
    }
    this.notes = typeof instructions === "string" ? instructions : "";
    /** The installed managed-call guidance, unrendered. */
    this.guidance = Array.isArray(guidance)
      ? guidance.filter((text) => typeof text === "string")
      : [];
    this.backgroundCommands =
      capabilities?.backgroundCommands === true && this.routes.has("cowboy_execute");
    this.orchestratorAccepted = capabilities?.orchestratorAccepted === true;
    this.cowboySwarm =
      capabilities?.cowboySwarm === true &&
      this.routes.has("cowboy_execute") &&
      this.routes.has("cowboy_read");
    this.experimental =
      capabilities?.experimental &&
      typeof capabilities.experimental === "object" &&
      !Array.isArray(capabilities.experimental)
        ? structuredClone(capabilities.experimental)
        : undefined;
    // Startup `cowboy mcp initialize` runs before Controller reconciles the new
    // or reloaded session's call gateway (`context_unavailable` / `gateway_unavailable`),
    // so all-false startup capabilities are provisional until confirmed by a live
    // `cowboy_status` read once the turn opens.
    this.capabilitiesSynced =
      this.backgroundCommands ||
      this.orchestratorAccepted ||
      this.cowboySwarm ||
      capabilities?.confirmed === true;
    this._capabilitySyncPromise = null;
  }

  /** Whether this extension tool belongs to Cowboy MCP or Zion memory (Priority 1). */
  isCoreTool(name) {
    const route = this.routes.get(name);
    if (!route) return false;
    return route.origin === "cowboy_core" || route.origin === "cowboy_memory";
  }

  /** Whether startup capabilities should be refreshed from a live `cowboy_status` call. */
  needsCapabilitySync() {
    return !this.capabilitiesSynced && this.routes.has("cowboy_status");
  }

  /**
   * Refresh capabilities from live `cowboy_status` once the session's call gateway
   * is active. Never throws; returns `true` when any advertised capability changed.
   */
  async syncCapabilities(connection, { force = false } = {}) {
    if (!connection || (!force && !this.needsCapabilitySync())) {
      return false;
    }
    if (this._capabilitySyncPromise) return await this._capabilitySyncPromise;
    this._capabilitySyncPromise = (async () => {
      try {
        const reply = await this.call(connection, "cowboy_status", {}, { timeoutMs: 5_000 });
        if (!reply || reply.isError) return false;
        const text = Array.isArray(reply.content)
          ? reply.content
              .filter((part) => part?.type === "text" && typeof part.text === "string")
              .map((part) => part.text)
              .join("\n")
          : "";
        if (!text.trim()) return false;
        const status = JSON.parse(text);
        if (!status || typeof status !== "object") return false;
        const prevBg = this.backgroundCommands;
        const prevOrch = this.orchestratorAccepted;
        const prevSwarm = this.cowboySwarm;
        this.backgroundCommands =
          status.commands?.enabled === true && this.routes.has("cowboy_execute");
        this.orchestratorAccepted = status.orchestrator_accepted === true;
        this.cowboySwarm =
          status.swarm?.enabled === true &&
          this.routes.has("cowboy_execute") &&
          this.routes.has("cowboy_read");
        this.capabilitiesSynced = true;
        return (
          this.backgroundCommands !== prevBg ||
          this.orchestratorAccepted !== prevOrch ||
          this.cowboySwarm !== prevSwarm
        );
      } catch {
        return false;
      } finally {
        this._capabilitySyncPromise = null;
      }
    })();
    return await this._capabilitySyncPromise;
  }

  /** Whether Controller and Target Machine 57 advertised background commands. */
  supportsBackgroundCommands() {
    return this.backgroundCommands;
  }

  /** Whether Controller advertised an explicit `(account_id, agy_build)` Orchestrator grant. */
  supportsOrchestrator() {
    return this.orchestratorAccepted;
  }

  /** Whether Controller and Machine 59 advertised Stage 3 Cowboy-hosted Swarm. */
  supportsSwarm() {
    return this.cowboySwarm;
  }

  /** Bounded experimental capabilities forwarded from Cowboy MCP initialize. */
  experimentalCapabilities() {
    return this.experimental ? structuredClone(this.experimental) : undefined;
  }

  /**
   * Strict depth-1 child allowlist matching Rust `read_only_gate::is_child_allowed_extension_tool`:
   * children may call read-only Cowboy/Matrix tools and non-Cowboy/non-Matrix folder/user MCP tools,
   * never `cowboy_execute` or `memory_put`/`memory_forget`.
   */
  isChildAllowedTool(name) {
    const route = this.routes.get(name);
    if (!route) return false;
    if (route.origin === "cowboy_core") {
      return CONTROL_TOOLS.has(route.tool) && !route.tool.endsWith("_execute");
    }
    if (
      route.server === "zion" ||
      route.tool.startsWith("memory_") ||
      route.origin === "cowboy_memory"
    ) {
      return route.tool === "memory_search" || route.tool === "memory_get";
    }
    return true;
  }

  /** Extension tools safe to advertise to a depth-1 subagent with MCP enabled. */
  childTools() {
    return structuredClone(this.listed.filter((tool) => this.isChildAllowedTool(tool.name)));
  }

  /**
   * The session's extension tools from the worker. A refusal (a folder
   * binding the session requires failed to start) is thrown: the session
   * must not start without it, as Claude and Codex refuse to.
   */
  static async open(connection, options) {
    return new Extensions(
      (await connection.call(
        "cowboy/extensions",
        { ackProtocol: ACK_PROTOCOL_VERSION },
        { timeoutMs: EXTENSIONS_DISCOVERY_TIMEOUT_MS },
      )) ?? {},
      options,
    );
  }

  tools() {
    return structuredClone(this.listed);
  }

  has(name) {
    return this.routes.has(name);
  }

  /** The server and its own tool name behind `name`. */
  route(name) {
    const route = this.routes.get(name);
    return route && { ...route };
  }

  /**
   * One extension tool call. A reply the worker or the target lost is an
   * unknown outcome (`UncertainEffect`), never a retryable failure. User-MCP
   * replies carry top-level `cowboyAck: { callId }` and must be acknowledged
   * before returning the tool result or refused error.
   */
  async call(connection, name, args, options) {
    const params = {
      name: this.aliases.get(name) ?? name,
      arguments: args,
      ackProtocol: ACK_PROTOCOL_VERSION,
    };
    if (options?.channelKind === "subagent") {
      params.channelKind = "subagent";
    }
    const callOptions =
      options && Object.hasOwn(options, "channelKind")
        ? (({ channelKind: _ck, ...rest }) => rest)(options)
        : options;
    try {
      if (typeof connection.callWithMeta === "function") {
        const { result, cowboyAck } = await connection.callWithMeta(
          "cowboy/extensionCall",
          params,
          callOptions,
        );
        await acknowledgeCall(connection, cowboyAck);
        return result;
      }
      return await connection.call("cowboy/extensionCall", params, callOptions);
    } catch (error) {
      if (error instanceof UncertainEffect) {
        throw error;
      }
      if (unknownOutcome(error)) {
        throw new UncertainEffect("tools/call");
      }
      if (error?.cowboyAck?.callId) {
        await acknowledgeCall(connection, error.cowboyAck);
      }
      return {
        content: [{ type: "text", text: `${name}: ${remoteMessage(error)}` }],
        isError: true,
      };
    }
  }

  /** Server instructions and availability notes for the system prompt. */
  instructions() {
    return this.notes;
  }
}
