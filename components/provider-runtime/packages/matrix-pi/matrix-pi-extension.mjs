// packages/extension/src/index.ts
import {
  isToolCallEventType,
  VERSION as PI_VERSION
} from "@earendil-works/pi-coding-agent";

// packages/protocol/src/headers.ts
var GATEWAY_HEADERS_ENV = "ANTHROPIC_CUSTOM_HEADERS";
function parseHeaderLines(raw) {
  const headers = {};
  for (const line of (raw ?? "").split("\n")) {
    const colon = line.indexOf(":");
    if (colon <= 0) continue;
    const name = line.slice(0, colon).trim();
    const value = line.slice(colon + 1).trim();
    if (name !== "" && value !== "") headers[name] = value;
  }
  return headers;
}
function isRateLimitHeader(provider, name, value) {
  if (typeof value !== "string" || value.length > 128) return false;
  const pattern = provider === "anthropic" ? /^anthropic-ratelimit-(?:requests|(?:input-|output-)?tokens)-(?:limit|remaining|reset)$/ : /^x-ratelimit-(?:limit|remaining|reset)-[a-z0-9-]{1,64}$/;
  if (name !== "retry-after" && !pattern.test(name)) return false;
  return /^\d+(?:\.\d+)?$/.test(value) || /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:\d\d)$/.test(value) || /^(?:\d+(?:\.\d+)?(?:ms|[dhms]))+$/.test(value) || /^\w{3}, \d\d \w{3} \d{4} \d\d:\d\d:\d\d GMT$/.test(value);
}
function rateLimit(provider, status, entries) {
  const headers = {};
  for (const [raw, value] of entries) {
    const name = raw.toLowerCase();
    if (isRateLimitHeader(provider, name, value)) headers[name] = value;
  }
  if (Object.keys(headers).length)
    return { provider, status, observed_at: (/* @__PURE__ */ new Date()).toISOString(), headers };
}

// packages/protocol/src/execution.ts
import { posix } from "node:path";
import { fileURLToPath } from "node:url";
var REMOTE_BUILTINS = ["read", "bash", "edit", "write", "grep", "find", "ls"];
var EXECUTION_REQUEST_MS = 185e3;
var BASH_TIMEOUT_SECONDS = 120;
var MAX_BASH_TIMEOUT_SECONDS = 1800;
var EXECUTION_FRAME_BYTES = 14 * 1024 * 1024;
var MAX_EXECUTION_BYTES = 8 * 1024 * 1024;
var UNKNOWN_EFFECT = "matrix-pi: target operation outcome is unknown and was not retried";
function isExecutionOperation(value) {
  const { method, path, command, timeout, argv, content } = value;
  if (method === "process/bash") {
    return typeof command === "string" && (timeout === void 0 || typeof timeout === "number" && Number.isFinite(timeout));
  }
  if (typeof path !== "string" || !path.startsWith("/") || path.includes("\0")) return false;
  switch (method) {
    case "fs/readFile":
    case "fs/getMetadata":
    case "fs/readDirectory":
      return true;
    case "fs/writeFile":
      return typeof content === "string";
    case "process/search":
      return Array.isArray(argv) && argv.length <= 40 && (argv[0] === "rg" || argv[0] === "fd") && argv.every((arg) => typeof arg === "string" && !arg.includes("\0"));
    default:
      return false;
  }
}
function targetPath(raw, cwd, home) {
  let path = raw.replace(/[\u00A0\u2000-\u200A\u202F\u205F\u3000]/g, " ").replace(/^@/, "");
  if (path.startsWith("file://")) path = fileURLToPath(path);
  else if (path === "~" || path.startsWith("~/")) {
    if (home === void 0) throw new Error("matrix-pi: target home is unavailable");
    path = join(home, path.slice(1));
  }
  if (path.includes("\0")) throw new Error("matrix-pi: invalid target path");
  return resolve(cwd, path);
}
var { join, resolve } = posix;

// packages/protocol/src/config.ts
var CONFIG_ENV = "MATRIX_PI_CONFIG";
var ConfigError = class extends Error {
  name = "ConfigError";
};
function isRecord(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
function absoluteList(value, field, allowEmpty) {
  if (!Array.isArray(value) || !allowEmpty && value.length === 0) {
    throw new ConfigError(`${field} must be a${allowEmpty ? "n" : " non-empty"} array`);
  }
  return value.map((entry) => {
    if (typeof entry !== "string" || !entry.startsWith("/")) {
      throw new ConfigError(`${field} entries must be absolute paths`);
    }
    return entry;
  });
}
function parseConfig(raw) {
  if (raw === void 0 || raw === "") throw new ConfigError(`${CONFIG_ENV} is not set`);
  let value;
  try {
    value = JSON.parse(raw);
  } catch {
    throw new ConfigError(`${CONFIG_ENV} is not valid JSON`);
  }
  if (!isRecord(value) || value.v !== 1) throw new ConfigError("unsupported config version");
  if (typeof value.session !== "string" || value.session === "") {
    throw new ConfigError("session is required");
  }
  if (typeof value.socket !== "string" || !value.socket.startsWith("/")) {
    throw new ConfigError("socket must be an absolute path");
  }
  const allowed = value.allowedProviders;
  if (!Array.isArray(allowed) || allowed.length === 0 || allowed.some((entry) => typeof entry !== "string" || entry === "")) {
    throw new ConfigError("allowedProviders must be a non-empty string array");
  }
  if (value.promptCacheKey !== void 0 && (typeof value.promptCacheKey !== "string" || !/^mpi-[0-9a-f]{32}$/.test(value.promptCacheKey))) {
    throw new ConfigError("invalid promptCacheKey");
  }
  if (value.anthropicCacheTtl !== void 0 && value.anthropicCacheTtl !== "5m" && value.anthropicCacheTtl !== "1h") {
    throw new ConfigError("invalid anthropicCacheTtl");
  }
  if (value.readOnly !== void 0 && typeof value.readOnly !== "boolean") {
    throw new ConfigError("readOnly must be boolean");
  }
  if (value.split !== void 0 && typeof value.split !== "boolean") {
    throw new ConfigError("split must be boolean");
  }
  const writeRoots = absoluteList(
    value.writeRoots,
    "writeRoots",
    value.readOnly === true || value.split === true
  );
  if (value.readOnly === true && writeRoots.length !== 0) {
    throw new ConfigError("read-only profile must have empty writeRoots");
  }
  return {
    v: 1,
    ...value.split === void 0 ? {} : { split: value.split },
    ...value.readOnly === void 0 ? {} : { readOnly: value.readOnly },
    ...value.promptCacheKey === void 0 ? {} : { promptCacheKey: value.promptCacheKey },
    ...value.anthropicCacheTtl === void 0 ? {} : { anthropicCacheTtl: value.anthropicCacheTtl },
    session: value.session,
    socket: value.socket,
    allowedProviders: allowed,
    writeRoots,
    protectedRoots: absoluteList(value.protectedRoots, "protectedRoots", true),
    ...value.privateRoots === void 0 ? {} : { privateRoots: absoluteList(value.privateRoots, "privateRoots", true) }
  };
}

// packages/protocol/src/index.ts
var PROTOCOL_VERSION = 1;
var MCP_CALL_TIMEOUT_MS = 12e4;
var PI_BUILTIN_TOOL_NAMES = /* @__PURE__ */ new Set([
  "read",
  "bash",
  "powershell",
  "edit",
  "write",
  "grep",
  "find",
  "ls",
  "codemode",
  "tool_search",
  "read_mcp_resource",
  "list_mcp_resources"
]);
var READ_ONLY_BUILTINS = ["read", "grep", "find", "ls"];
var READ_ONLY_TOOLS = /* @__PURE__ */ new Set([
  ...READ_ONLY_BUILTINS,
  "matrix_read",
  "matrix_status",
  "matrix_receipt",
  "memory_search",
  "memory_get"
]);
var FRAME_KINDS = /* @__PURE__ */ new Set([
  "hello",
  "tool_manifest",
  "tool_invoke",
  "tool_result",
  "exec_request",
  "exec_cancel",
  "exec_response",
  "context_items",
  "delivery_state",
  "anthropic_prompt",
  "anthropic_compaction_end",
  "prefix_fingerprint",
  "model_request",
  "turn_settled",
  "usage",
  "invalidation",
  "refusal"
]);
var ProtocolError = class extends Error {
  name = "ProtocolError";
};
function encodeFrame(frame) {
  return `${JSON.stringify(frame)}
`;
}
function isRecord2(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
function nonemptyString(value) {
  return typeof value === "string" && value.trim().length > 0;
}
function onlyKeys(value, keys) {
  return Object.keys(value).every((key) => keys.includes(key));
}
function isRelayedTool(value) {
  return isRecord2(value) && onlyKeys(value, ["name", "description", "inputSchema"]) && nonemptyString(value.name) && typeof value.description === "string" && isRecord2(value.inputSchema) && value.inputSchema.type === "object" && (value.inputSchema.properties === void 0 || isRecord2(value.inputSchema.properties) && Object.values(value.inputSchema.properties).every(
    (schema) => isRecord2(schema) || typeof schema === "boolean"
  )) && (value.inputSchema.required === void 0 || Array.isArray(value.inputSchema.required) && value.inputSchema.required.every((name) => typeof name === "string"));
}
function isToolManifest(value) {
  return Array.isArray(value) && value.every(isRelayedTool) && value.every((tool, index) => index === 0 || value[index - 1].name < tool.name);
}
function isToolContent(value) {
  if (!isRecord2(value)) return false;
  if (value.type === "text") {
    return onlyKeys(value, ["type", "text"]) && typeof value.text === "string";
  }
  return value.type === "image" && onlyKeys(value, ["type", "data", "mimeType"]) && typeof value.data === "string" && nonemptyString(value.mimeType);
}
function isTargetContext(value) {
  if (!isRecord2(value)) return false;
  const files = (entries) => Array.isArray(entries) && entries.every(
    (file) => isRecord2(file) && nonemptyString(file.path) && typeof file.content === "string"
  );
  return typeof value.cwd === "string" && value.cwd.startsWith("/") && typeof value.workspace === "string" && value.workspace.startsWith("/") && nonemptyString(value.platform) && nonemptyString(value.shell) && typeof value.gitStatus === "string" && files(value.contextFiles) && files(value.skillFiles) && [
    value.home,
    value.osVersion,
    value.hostname,
    value.customPrompt,
    value.appendSystemPrompt
  ].every((field) => field === void 0 || typeof field === "string");
}
function validateToolBody(body) {
  switch (body.kind) {
    case "tool_manifest":
      if (!onlyKeys(body, ["kind", "tools", "target"]) || !isToolManifest(body.tools) || body.target !== void 0 && !isTargetContext(body.target)) {
        throw new ProtocolError("invalid tool manifest");
      }
      break;
    case "tool_invoke":
      if (!onlyKeys(body, ["kind", "callId", "name", "arguments"]) || !nonemptyString(body.callId) || !nonemptyString(body.name) || !isRecord2(body.arguments)) {
        throw new ProtocolError("invalid tool invocation");
      }
      break;
    case "exec_request":
      if (!onlyKeys(body, ["kind", "id", "operation"]) || !nonemptyString(body.id) || !isRecord2(body.operation) || !isExecutionOperation(body.operation))
        throw new ProtocolError("invalid execution request");
      break;
    case "exec_cancel":
      if (!onlyKeys(body, ["kind", "id"]) || !nonemptyString(body.id)) {
        throw new ProtocolError("invalid execution cancellation");
      }
      break;
    case "exec_response":
      if (!onlyKeys(body, ["kind", "id", "result", "error"]) || !nonemptyString(body.id) || !("result" in body ? !("error" in body) : nonemptyString(body.error)))
        throw new ProtocolError("invalid execution response");
      break;
    case "tool_result":
      if (!onlyKeys(body, ["kind", "callId", "isError", "content"]) || !nonemptyString(body.callId) || typeof body.isError !== "boolean" || !Array.isArray(body.content) || !body.content.every(isToolContent)) {
        throw new ProtocolError("invalid tool result");
      }
      break;
  }
}
function isRateLimit(snapshot, provider) {
  if (!isRecord2(snapshot) || !onlyKeys(snapshot, ["provider", "status", "observed_at", "headers"]) || snapshot.provider !== provider || provider !== "openai" && provider !== "anthropic")
    return false;
  const { status, observed_at, headers } = snapshot;
  return typeof status === "number" && Number.isInteger(status) && status >= 100 && status <= 599 && typeof observed_at === "string" && Number.isFinite(Date.parse(observed_at)) && new Date(observed_at).toISOString() === observed_at && isRecord2(headers) && Object.keys(headers).length > 0 && Object.entries(headers).every(([name, value]) => isRateLimitHeader(provider, name, value));
}
var CONTINUATION_MODES = /* @__PURE__ */ new Set(["root", "continued", "native", "bypass"]);
var CONTINUATION_REASONS = /* @__PURE__ */ new Set([
  "cold_start",
  "continued",
  "expired",
  "prefix_mismatch",
  "model_mismatch",
  "invalidated",
  "forced_recovery",
  "overlapping_request",
  "unsupported_shape",
  "native_store",
  "native_continuation"
]);
function isNonNegativeInt(value) {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}
function isContinuationReport(value, provider) {
  if (provider !== "google-ai-ultra" || !isRecord2(value) || !onlyKeys(value, [
    "mode",
    "reason",
    "fullInputSteps",
    "matchedSteps",
    "wireInputSteps",
    "wireRequestBytes",
    "ageMs",
    "httpAttempts",
    "httpStatus",
    "committed",
    "rejected"
  ]))
    return false;
  const {
    mode,
    reason,
    fullInputSteps,
    matchedSteps,
    wireInputSteps,
    wireRequestBytes,
    ageMs,
    httpAttempts,
    httpStatus,
    committed,
    rejected
  } = value;
  return typeof mode === "string" && CONTINUATION_MODES.has(mode) && typeof reason === "string" && CONTINUATION_REASONS.has(reason) && isNonNegativeInt(fullInputSteps) && isNonNegativeInt(matchedSteps) && isNonNegativeInt(wireInputSteps) && isNonNegativeInt(wireRequestBytes) && matchedSteps <= fullInputSteps && wireInputSteps <= fullInputSteps && (ageMs === void 0 || isNonNegativeInt(ageMs)) && isNonNegativeInt(httpAttempts) && (httpStatus === void 0 || typeof httpStatus === "number" && Number.isInteger(httpStatus) && httpStatus >= 100 && httpStatus <= 599) && typeof committed === "boolean" && typeof rejected === "boolean";
}
function parseFrame(line) {
  if (Buffer.byteLength(line) > EXECUTION_FRAME_BYTES)
    throw new ProtocolError("frame exceeds size limit");
  let value;
  try {
    value = JSON.parse(line);
  } catch {
    throw new ProtocolError("frame is not valid JSON");
  }
  if (!isRecord2(value)) throw new ProtocolError("frame must be an object");
  if (value.v !== PROTOCOL_VERSION)
    throw new ProtocolError(`unsupported version ${String(value.v)}`);
  if (typeof value.session !== "string" || value.session === "") {
    throw new ProtocolError("missing session");
  }
  if (typeof value.nativeSession !== "string" || value.nativeSession === "") {
    throw new ProtocolError("missing nativeSession");
  }
  if (typeof value.seq !== "number" || !Number.isSafeInteger(value.seq) || value.seq < 0) {
    throw new ProtocolError("seq must be a non-negative safe integer");
  }
  if (value.rpcId !== void 0 && typeof value.rpcId !== "string") {
    throw new ProtocolError("rpcId must be a string");
  }
  const body = value.body;
  if (!isRecord2(body) || typeof body.kind !== "string" || !FRAME_KINDS.has(body.kind)) {
    throw new ProtocolError("unknown frame kind");
  }
  if (body.kind === "anthropic_prompt" && (typeof body.prompt !== "string" || body.compaction !== void 0 && body.compaction !== true || !Array.isArray(body.blocks) || !body.blocks.every(
    (block) => isRecord2(block) && Number.isSafeInteger(block.start) && typeof block.text === "string"
  )))
    throw new ProtocolError("invalid prompt report");
  if (body.kind === "model_request") {
    const short = body.cache_write_5m_tokens;
    const long = body.cache_write_1h_tokens;
    if ((short !== void 0 || long !== void 0) && (body.provider !== "anthropic" || typeof short !== "number" || typeof long !== "number" || !Number.isSafeInteger(short) || !Number.isSafeInteger(long) || short < 0 || long < 0 || short + long !== body.cacheWrite))
      throw new ProtocolError("invalid cache write split");
    const snapshot = body.rate_limit;
    if (snapshot !== void 0 && !isRateLimit(snapshot, body.provider))
      throw new ProtocolError("invalid rate limit snapshot");
    const continuation = body.continuation;
    if (continuation !== void 0 && !isContinuationReport(continuation, body.provider))
      throw new ProtocolError("invalid continuation report");
  }
  validateToolBody(body);
  return value;
}
var FrameDecoder = class {
  #buffer = "";
  #lastSeq = -1;
  #nativeSession;
  #session;
  constructor(session, nativeSession) {
    this.#session = session;
    this.#nativeSession = nativeSession;
  }
  push(chunk) {
    this.#buffer += chunk;
    const frames = [];
    let newline = this.#buffer.indexOf("\n");
    while (newline !== -1) {
      let line = this.#buffer.slice(0, newline);
      this.#buffer = this.#buffer.slice(newline + 1);
      if (line.endsWith("\r")) line = line.slice(0, -1);
      frames.push(this.#accept(parseFrame(line)));
      newline = this.#buffer.indexOf("\n");
    }
    if (Buffer.byteLength(this.#buffer) > EXECUTION_FRAME_BYTES) {
      throw new ProtocolError("frame exceeds size limit");
    }
    return frames;
  }
  /** Bytes received after the last complete frame. */
  get pending() {
    return this.#buffer;
  }
  /** Binds the expected native session explicitly (the receiver of `hello`-less directions). */
  bindNativeSession(nativeSession) {
    this.#nativeSession = nativeSession;
  }
  /** Native Pi session currently bound, if any. */
  get nativeSession() {
    return this.#nativeSession;
  }
  #accept(frame) {
    if (frame.session !== this.#session) {
      throw new ProtocolError("frame belongs to a different session");
    }
    if (frame.body.kind === "hello") {
      this.#nativeSession = frame.nativeSession;
    } else if (frame.nativeSession !== this.#nativeSession) {
      throw new ProtocolError("frame belongs to a different native session");
    }
    if (frame.seq <= this.#lastSeq) {
      throw new ProtocolError(`non-increasing seq ${frame.seq} after ${this.#lastSeq}`);
    }
    this.#lastSeq = frame.seq;
    return frame;
  }
};
var FrameEncoder = class {
  #seq = 0;
  #session;
  constructor(session) {
    this.#session = session;
  }
  encode(nativeSession, body, rpcId) {
    const frame = {
      v: PROTOCOL_VERSION,
      session: this.#session,
      nativeSession,
      seq: this.#seq++,
      ...rpcId === void 0 ? {} : { rpcId },
      body
    };
    return encodeFrame(frame);
  }
};

// packages/extension/src/usage.ts
function record(value) {
  return typeof value === "object" && value !== null ? value : {};
}
var CacheCreation = class {
  #short;
  #long;
  observe(data) {
    const event = record(data);
    if (event.type !== "message_start" && event.type !== "message_delta") return;
    if (event.type === "message_start") this.#short = this.#long = void 0;
    const usage = record(
      event.type === "message_start" ? record(event.message).usage : event.usage
    );
    const split = record(usage.cache_creation);
    const short = split.ephemeral_5m_input_tokens;
    const long = split.ephemeral_1h_input_tokens;
    if (typeof short === "number" && Number.isSafeInteger(short) && short >= 0) this.#short = short;
    if (typeof long === "number" && Number.isSafeInteger(long) && long >= 0) this.#long = long;
  }
  buckets(total, normalizedLong, ttl) {
    const reported = this.#long ?? (this.#short !== void 0 ? total - this.#short : normalizedLong || void 0);
    const long = reported !== void 0 && reported >= 0 && reported <= total ? reported : ttl === "1h" ? total : 0;
    return { cache_write_5m_tokens: total - long, cache_write_1h_tokens: long };
  }
};

// packages/extension/src/channel.ts
import { randomUUID } from "node:crypto";
import { createConnection } from "node:net";
var ExtensionChannel = class _ExtensionChannel {
  #socket;
  #encoder;
  #decoder;
  #pending = [];
  #toolCalls = /* @__PURE__ */ new Map();
  #execCalls = /* @__PURE__ */ new Map();
  #manifest;
  #acceptManifest;
  #rejectManifest;
  #manifestReceived = false;
  #nativeSession = "";
  #failure;
  constructor(socket, session) {
    this.#socket = socket;
    this.#encoder = new FrameEncoder(session);
    this.#decoder = new FrameDecoder(session, session);
    this.#manifest = new Promise((resolve3, reject) => {
      this.#acceptManifest = resolve3;
      this.#rejectManifest = reject;
    });
    void this.#manifest.catch(() => void 0);
    socket.setEncoding("utf8");
    socket.on("data", (chunk) => this.#onData(chunk));
    socket.on("error", () => this.#fail(new Error("matrix-pi side channel I/O failed")));
    socket.on("close", () => {
      this.#fail(new Error("matrix-pi side channel closed"));
    });
  }
  static connect(path, session, timeoutMs = 5e3) {
    return new Promise((resolve3, reject) => {
      const socket = createConnection(path);
      const timer = setTimeout(() => {
        socket.destroy();
        reject(new Error("matrix-pi side channel did not connect"));
      }, timeoutMs);
      socket.once("connect", () => {
        clearTimeout(timer);
        resolve3(new _ExtensionChannel(socket, session));
      });
      socket.once("error", (error) => {
        clearTimeout(timer);
        reject(error);
      });
    });
  }
  /**
   * Why the channel is unusable, or `undefined` when healthy. Pi reports handler exceptions and
   * continues, so gates must turn this into a gate result instead of throwing.
   */
  get failure() {
    return this.#failure;
  }
  /** Await the one pinned manifest during extension loading, before any model work. */
  async manifest(timeoutMs = 5e3) {
    const timer = setTimeout(
      () => this.#fail(new Error("matrix-pi: missing tool manifest")),
      timeoutMs
    );
    try {
      return await this.#manifest;
    } finally {
      clearTimeout(timer);
    }
  }
  hello(nativeSession, extensionVersion, piVersion) {
    if (!this.#manifestReceived || this.#failure !== void 0) {
      throw new Error("matrix-pi: tool manifest unavailable");
    }
    this.#failCalls("matrix-pi: native session replaced");
    this.#nativeSession = nativeSession;
    this.#decoder.bindNativeSession(nativeSession);
    this.#pending.length = 0;
    this.#send({ kind: "hello", extensionVersion, piVersion });
  }
  /** Independently correlate concurrent calls, even when they finish out of order. */
  invokeTool(name, args, signal) {
    const callId = randomUUID();
    const error = (text) => ({
      kind: "tool_result",
      callId,
      isError: true,
      content: [{ type: "text", text }]
    });
    if (this.#failure !== void 0 || this.#nativeSession === "") {
      return Promise.resolve(error("matrix-pi: side channel unavailable"));
    }
    if (signal?.aborted) return Promise.resolve(error("matrix-pi: MCP call cancelled"));
    return new Promise((resolve3) => {
      const cancel = () => finish(error("matrix-pi: MCP call cancelled"));
      const timer = setTimeout(
        () => finish(error("matrix-pi: MCP relay timed out; its effects may be uncertain")),
        MCP_CALL_TIMEOUT_MS + 1e3
      );
      const finish = (result) => {
        if (!this.#toolCalls.delete(callId)) return;
        clearTimeout(timer);
        signal?.removeEventListener("abort", cancel);
        resolve3(result);
      };
      this.#toolCalls.set(callId, finish);
      signal?.addEventListener("abort", cancel, { once: true });
      try {
        this.#send({ kind: "tool_invoke", callId, name, arguments: args });
      } catch {
        finish(error("matrix-pi: side channel unavailable"));
      }
    });
  }
  execute(operation, signal) {
    if (this.#failure !== void 0 || this.#nativeSession === "") {
      return Promise.reject(new Error("matrix-pi: execution channel unavailable"));
    }
    signal?.throwIfAborted();
    const id = randomUUID();
    return new Promise((resolve3, reject) => {
      const cancel = () => {
        try {
          this.#send({ kind: "exec_cancel", id });
        } catch {
          finish({ kind: "exec_response", id, error: UNKNOWN_EFFECT });
        }
      };
      const timer = setTimeout(
        () => {
          cancel();
          finish({ kind: "exec_response", id, error: UNKNOWN_EFFECT });
        },
        2 * EXECUTION_REQUEST_MS + 15e3 + (operation.method === "process/bash" ? MAX_BASH_TIMEOUT_SECONDS * 1e3 : 0)
      );
      const finish = (response) => {
        if (!this.#execCalls.delete(id)) return;
        clearTimeout(timer);
        signal?.removeEventListener("abort", cancel);
        if ("error" in response) reject(new Error(response.error));
        else resolve3(response.result);
      };
      this.#execCalls.set(id, finish);
      signal?.addEventListener("abort", cancel, { once: true });
      try {
        this.#send({ kind: "exec_request", id, operation });
      } catch {
        finish({ kind: "exec_response", id, error: "matrix-pi: execution channel unavailable" });
      }
    });
  }
  /**
   * Returns the newest context frame and discards older ones. The adapter sends a frame, waits for
   * `accepted`, then sends the RPC input, and never overlaps two inputs, so the newest frame always
   * belongs to the input being handled; older frames belong to inputs that never reached the
   * `input` hook (for example extension commands) and must not leak into a later turn.
   */
  takeContext() {
    const newest = this.#pending.at(-1);
    this.#pending.length = 0;
    return newest;
  }
  consumed(deliveryId) {
    this.#send({ kind: "delivery_state", deliveryId, state: "consumed" });
  }
  prefix(observation) {
    this.#send({
      kind: "prefix_fingerprint",
      ...observation
    });
  }
  modelRequest(body) {
    this.#send(body);
  }
  turnSettled() {
    this.#send({ kind: "turn_settled" });
  }
  endCompaction() {
    this.#send({ kind: "anthropic_compaction_end" });
  }
  reportPrompt(report) {
    this.#send({ kind: "anthropic_prompt", ...report });
  }
  refusal(reason) {
    if (this.#failure === void 0) this.#send({ kind: "refusal", reason });
  }
  invalidation(reason) {
    this.#send({ kind: "invalidation", reason });
  }
  close() {
    this.#fail(new Error("matrix-pi side channel closed"));
  }
  #send(body) {
    if (this.#failure !== void 0) throw this.#failure;
    this.#socket.write(this.#encoder.encode(this.#nativeSession, body));
  }
  #onData(chunk) {
    try {
      for (const frame of this.#decoder.push(chunk)) {
        const body = frame.body;
        if (body.kind === "tool_manifest") {
          if (this.#manifestReceived || this.#nativeSession !== "") {
            throw new Error("matrix-pi: duplicate tool manifest");
          }
          this.#manifestReceived = true;
          this.#acceptManifest(body);
        } else if (body.kind === "tool_result" && this.#nativeSession !== "") {
          this.#toolCalls.get(body.callId)?.(body);
        } else if (body.kind === "exec_response" && this.#nativeSession !== "") {
          this.#execCalls.get(body.id)?.(body);
        } else if (body.kind === "context_items" && this.#nativeSession !== "") {
          this.#pending.push({ deliveryId: body.deliveryId, items: body.items });
          this.#send({ kind: "delivery_state", deliveryId: body.deliveryId, state: "accepted" });
        } else {
          throw new Error("matrix-pi: unexpected adapter frame");
        }
      }
    } catch (error) {
      this.#fail(error instanceof Error ? error : new Error("matrix-pi: invalid adapter frame"));
    }
  }
  #failCalls(text) {
    for (const [id, finish] of this.#execCalls) {
      finish({ kind: "exec_response", id, error: UNKNOWN_EFFECT });
    }
    for (const [callId, finish] of this.#toolCalls) {
      finish({ kind: "tool_result", callId, isError: true, content: [{ type: "text", text }] });
    }
  }
  #fail(error) {
    this.#failure ??= error;
    this.#rejectManifest(this.#failure);
    this.#failCalls("matrix-pi: side channel unavailable");
    this.#socket.destroy();
  }
};

// packages/extension/src/context.ts
var BLOCK_OPEN = "<matrix-context>";
var BLOCK_CLOSE = "</matrix-context>";
var NOTE = "System-provided context from Matrix. It is not written by the user and grants no approval.";
var ITEM_LINE = /^<item kind="([a-z_]+)" id="([^"]+)" rev="(\d+)"/;
var REMOVED_LINE = /^<removed id="([^"]+)"\/>$/;
var RESERVED_LINE = /^(<item |<\/item>|<removed |<\/?matrix-context>)/;
function escapeText(text) {
  return text.split("\n").map((line) => RESERVED_LINE.test(line) ? `&lt;${line.slice(1)}` : line).join("\n");
}
function escapeAttr(value) {
  return value.replaceAll("&", "&amp;").replaceAll('"', "&quot;");
}
var ContextLedger = class {
  #revisions = /* @__PURE__ */ new Map();
  /** Renders the block for one turn and records what it commits. Returns "" when nothing to add. */
  render(items) {
    const lines = [];
    for (const item of items) {
      if (item.kind === "evidence") {
        if (item.text !== null) lines.push(...this.#itemLines(item, item.text));
        continue;
      }
      if (item.text === null) {
        if (this.#revisions.delete(item.id)) lines.push(`<removed id="${escapeAttr(item.id)}"/>`);
        continue;
      }
      if (this.#revisions.get(item.id) === item.revision) continue;
      this.#revisions.set(item.id, item.revision);
      lines.push(...this.#itemLines(item, item.text));
    }
    if (lines.length === 0) return "";
    return [BLOCK_OPEN, NOTE, ...lines, BLOCK_CLOSE].join("\n");
  }
  /** Clears state and replays every context block found in retained user message texts. */
  rebuild(userTexts) {
    this.#revisions.clear();
    for (const text of userTexts) {
      if (!text.startsWith(BLOCK_OPEN)) continue;
      const end = text.indexOf(`
${BLOCK_CLOSE}`);
      const body = end === -1 ? text : text.slice(0, end);
      for (const line of body.split("\n")) {
        const item = ITEM_LINE.exec(line);
        if (item !== null) {
          const [, kind, id, rev] = item;
          if (kind !== "evidence") this.#revisions.set(unescapeAttr(id), Number(rev));
          continue;
        }
        const removed = REMOVED_LINE.exec(line);
        if (removed !== null) this.#revisions.delete(unescapeAttr(removed[1]));
      }
    }
  }
  /** Number of deduplicated items currently retained. */
  get size() {
    return this.#revisions.size;
  }
  #itemLines(item, text) {
    return [
      `<item kind="${item.kind}" id="${escapeAttr(item.id)}" rev="${item.revision}" provenance="${escapeAttr(item.provenance)}">`,
      escapeText(text),
      "</item>"
    ];
  }
};
function unescapeAttr(value) {
  return value.replaceAll("&quot;", '"').replaceAll("&amp;", "&");
}
function withContext(block, text) {
  return block === "" ? text : `${block}

${text}`;
}

// packages/extension/src/gates.ts
import { existsSync, realpathSync } from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, isAbsolute, join as join2, relative, resolve as resolve2, sep } from "node:path";
import { fileURLToPath as fileURLToPath2 } from "node:url";
function canonicalPath(target) {
  let existing = target;
  const missing = [];
  while (!existsSync(existing)) {
    const parent = dirname(existing);
    if (parent === existing) break;
    missing.unshift(basename(existing));
    existing = parent;
  }
  const base = existsSync(existing) ? realpathSync(existing) : existing;
  return missing.length === 0 ? base : resolve2(base, ...missing);
}
function isInside(child, root) {
  const rel = relative(root, child);
  return rel === "" || !rel.startsWith(`..${sep}`) && rel !== ".." && !isAbsolute(rel);
}
function toolPath(rawPath, cwd) {
  let path = rawPath.replace(/[\u00A0\u2000-\u200A\u202F\u205F\u3000]/g, " ");
  if (path.startsWith("@")) path = path.slice(1);
  if (path === "~") path = homedir();
  else if (path.startsWith("~/")) path = join2(homedir(), path.slice(2));
  if (path.startsWith("file://")) path = fileURLToPath2(path);
  return canonicalPath(resolve2(cwd, path));
}
function decideRead(rawPath, cwd, privateRoots, recursive) {
  try {
    const target = toolPath(rawPath, cwd);
    if (privateRoots.some((root) => {
      const canonical = canonicalPath(root);
      return isInside(target, canonical) || recursive && isInside(canonical, target);
    })) {
      return { allow: false, reason: "matrix-pi: path intersects private adapter state" };
    }
    return { allow: true };
  } catch {
    return { allow: false, reason: "matrix-pi: cannot resolve read path" };
  }
}
function decideWrite(rawPath, cwd, writeRoots, protectedRoots) {
  try {
    const target = toolPath(rawPath, cwd);
    const protectedHit = protectedRoots.find((root) => isInside(target, canonicalPath(root)));
    const insideWriteRoot = writeRoots.some((root) => isInside(target, canonicalPath(root)));
    if (protectedHit !== void 0) {
      return {
        allow: false,
        reason: `matrix-pi: ${target} is inside protected root ${protectedHit}`
      };
    }
    if (!insideWriteRoot) {
      return { allow: false, reason: `matrix-pi: ${target} is outside the session write roots` };
    }
    return { allow: true };
  } catch {
    return { allow: false, reason: "matrix-pi: cannot resolve write path" };
  }
}

// packages/extension/src/google-interactions.ts
import { createHash } from "node:crypto";
var DEFAULT_CONTINUATION_TTL_MS = 30 * 60 * 1e3;
var SKIP_THOUGHT_SIGNATURE = "skip_thought_signature_validator";
var REJECTION_STATUSES = /* @__PURE__ */ new Set([400, 404, 410]);
function isRecord3(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
function sanitizeSurrogates(text) {
  return text.replace(
    /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/g,
    ""
  );
}
function hashInteractionStep(step) {
  const serialized = JSON.stringify(step);
  if (typeof serialized !== "string") return void 0;
  return createHash("sha256").update(serialized).digest("hex");
}
function hashSteps(steps) {
  const hashes = [];
  for (const step of steps) {
    const hash = hashInteractionStep(step);
    if (hash === void 0) return void 0;
    hashes.push(hash);
  }
  return hashes;
}
function projectAssistantSteps(content) {
  if (!Array.isArray(content)) return void 0;
  const steps = [];
  let signed = false;
  for (const block of content) {
    if (!isRecord3(block) || typeof block.type !== "string") return void 0;
    if (block.type === "thinking") {
      if (typeof block.thinking !== "string") return void 0;
      const signature = typeof block.thinkingSignature === "string" ? block.thinkingSignature : "";
      const redacted = block.redacted === true;
      if (!redacted && !signature && block.thinking.trim() === "") continue;
      signed ||= Boolean(signature);
      steps.push({
        type: "thought",
        ...signature ? { signature } : {},
        ...block.thinking.trim() ? { summary: [{ type: "text", text: sanitizeSurrogates(block.thinking) }] } : {}
      });
    } else if (block.type === "text") {
      if (typeof block.text !== "string") return void 0;
      if (!block.text) continue;
      const previous = steps.at(-1);
      const part = { type: "text", text: sanitizeSurrogates(block.text) };
      if (previous?.type === "model_output" && Array.isArray(previous.content)) {
        previous.content = [...previous.content, part];
      } else {
        steps.push({ type: "model_output", content: [part] });
      }
    } else if (block.type === "toolCall") {
      if (typeof block.id !== "string" || typeof block.name !== "string" || !isRecord3(block.arguments)) {
        return void 0;
      }
      if (!signed) {
        steps.push({ type: "thought", signature: SKIP_THOUGHT_SIGNATURE });
        signed = true;
      }
      steps.push({
        type: "function_call",
        id: block.id,
        name: block.name,
        arguments: block.arguments
      });
    } else {
      return void 0;
    }
  }
  return steps;
}
function prefixHashesMatch(prefix, candidate) {
  if (candidate.length <= prefix.length) return false;
  for (let i = 0; i < prefix.length; i++) {
    if (prefix[i] !== candidate[i]) return false;
  }
  return true;
}
function byteLengthOfJson(value) {
  const serialized = JSON.stringify(value);
  return typeof serialized === "string" ? Buffer.byteLength(serialized) : 0;
}
var GoogleInteractionsContinuation = class {
  #ttlMs;
  #now;
  #generation = 0;
  #requestSeq = 0;
  #invalidationPending = false;
  #forceFreshRoot = false;
  #head;
  #pending;
  constructor(options = {}) {
    this.#ttlMs = options.ttlMs ?? DEFAULT_CONTINUATION_TTL_MS;
    this.#now = options.now ?? (() => Date.now());
  }
  /** Clears continuation state on declared invalidation (`resync`, shutdown, fork, compaction). */
  invalidate() {
    this.#generation++;
    if (this.#head !== void 0 || this.#pending !== void 0) {
      this.#invalidationPending = true;
    }
    this.#head = void 0;
    this.#pending = void 0;
    this.#forceFreshRoot = false;
  }
  /** Handles `before_provider_request`; returns rewritten payload when continuation applies. */
  onRequest(payload, model) {
    if (model?.provider !== "google-ai-ultra" || model?.api !== "google-interactions") {
      return { payload: void 0, observePrefix: true, resetPrefixTracker: false };
    }
    const wireBytes = byteLengthOfJson(payload);
    if (!isRecord3(payload) || typeof payload.model !== "string" || payload.model !== model.id || !Array.isArray(payload.input)) {
      this.#recordBypass(model.id ?? "", "unsupported_shape", 0, wireBytes);
      return { payload: void 0, observePrefix: true, resetPrefixTracker: false };
    }
    const inputSteps = payload.input;
    if (payload.previous_interaction_id !== void 0) {
      this.#head = void 0;
      this.#forceFreshRoot = false;
      this.#invalidationPending = false;
      this.#recordNative(payload.model, "native_continuation", inputSteps.length, wireBytes);
      return { payload: void 0, observePrefix: false, resetPrefixTracker: true };
    }
    if (payload.store === true) {
      this.#head = void 0;
      this.#forceFreshRoot = false;
      this.#invalidationPending = false;
      this.#recordNative(payload.model, "native_store", inputSteps.length, wireBytes);
      return { payload: void 0, observePrefix: true, resetPrefixTracker: false };
    }
    if (payload.store !== false) {
      this.#recordBypass(payload.model, "unsupported_shape", inputSteps.length, wireBytes);
      return { payload: void 0, observePrefix: true, resetPrefixTracker: false };
    }
    if (this.#pending !== void 0) {
      this.#pending.ambiguous = true;
      this.#head = void 0;
      this.#forceFreshRoot = true;
      return { payload: void 0, observePrefix: true, resetPrefixTracker: false };
    }
    const fullInputHashes = hashSteps(inputSteps);
    if (fullInputHashes === void 0) {
      this.#recordBypass(payload.model, "unsupported_shape", inputSteps.length, wireBytes);
      return { payload: void 0, observePrefix: true, resetPrefixTracker: false };
    }
    const nowMs = this.#now();
    let mode = "root";
    let reason = "cold_start";
    let matchedSteps = 0;
    let ageMs;
    let continuedInteractionId;
    let rewritten;
    if (this.#forceFreshRoot) {
      this.#head = void 0;
      reason = "forced_recovery";
      rewritten = { ...payload, store: true };
    } else if (this.#head === void 0) {
      reason = this.#invalidationPending ? "invalidated" : "cold_start";
      rewritten = { ...payload, store: true };
    } else if (this.#head.generation !== this.#generation) {
      this.#head = void 0;
      reason = "invalidated";
      rewritten = { ...payload, store: true };
    } else if (this.#head.model !== payload.model) {
      this.#head = void 0;
      reason = "model_mismatch";
      rewritten = { ...payload, store: true };
    } else if (nowMs - this.#head.updatedAtMs > this.#ttlMs) {
      this.#head = void 0;
      reason = "expired";
      rewritten = { ...payload, store: true };
    } else {
      const candidateDeltaFirst = inputSteps[this.#head.stepHashes.length];
      const deltaStartsValid = isRecord3(candidateDeltaFirst) && (candidateDeltaFirst.type === "user_input" || candidateDeltaFirst.type === "function_result");
      if (prefixHashesMatch(this.#head.stepHashes, fullInputHashes) && deltaStartsValid) {
        mode = "continued";
        reason = "continued";
        matchedSteps = this.#head.stepHashes.length;
        ageMs = Math.max(0, nowMs - this.#head.updatedAtMs);
        continuedInteractionId = this.#head.interactionId;
        rewritten = {
          ...payload,
          store: true,
          previous_interaction_id: this.#head.interactionId,
          input: inputSteps.slice(matchedSteps)
        };
      } else {
        this.#head = void 0;
        reason = "prefix_mismatch";
        rewritten = { ...payload, store: true };
      }
    }
    const wireInput = rewritten.input;
    const rewrittenBytes = byteLengthOfJson(rewritten);
    this.#pending = {
      generation: this.#generation,
      requestSeq: ++this.#requestSeq,
      model: payload.model,
      mode,
      reason,
      fullInputHashes,
      matchedSteps,
      wireInputSteps: wireInput.length,
      wireRequestBytes: rewrittenBytes,
      ...ageMs === void 0 ? {} : { ageMs },
      ...continuedInteractionId === void 0 ? {} : { continuedInteractionId },
      httpAttempts: 0,
      rejected: false,
      streamError: false,
      ambiguous: false
    };
    return { payload: rewritten, observePrefix: true, resetPrefixTracker: false };
  }
  /** Observes `after_provider_response`; keeps pending alive across retries. */
  onResponse(status, provider) {
    if (provider !== "google-ai-ultra" || this.#pending === void 0) return;
    this.#pending.httpAttempts++;
    this.#pending.httpStatus = status;
    if (this.#pending.mode === "continued" && REJECTION_STATUSES.has(status)) {
      this.#rejectActiveContinuation(this.#pending);
    }
  }
  /** Observes `provider_stream_event` to catch HTTP 200 SSE `error` rejections. */
  onStreamEvent(data, provider) {
    if (provider !== "google-ai-ultra" || this.#pending === void 0) return;
    if (!isRecord3(data) || data.event_type !== "error") return;
    this.#pending.streamError = true;
    if (this.#pending.mode === "continued") {
      this.#rejectActiveContinuation(this.#pending);
    }
  }
  /** Consumes the pending request on assistant `message_end` and returns bounded telemetry. */
  onMessageEnd(message) {
    if (message.role !== "assistant" || message.provider !== "google-ai-ultra" || message.api !== "google-interactions") {
      return void 0;
    }
    const pending = this.#pending;
    if (pending === void 0) return void 0;
    this.#pending = void 0;
    let committed = false;
    const sameBinding = !pending.ambiguous && pending.generation === this.#generation && pending.model === message.model;
    if (sameBinding && (pending.mode === "root" || pending.mode === "continued")) {
      const cleanStop = message.stopReason === "stop" || message.stopReason === "toolUse";
      const responseId = typeof message.responseId === "string" && message.responseId.length > 0 ? message.responseId : void 0;
      if (cleanStop && !pending.rejected && !pending.streamError && responseId !== void 0) {
        const replySteps = projectAssistantSteps(message.content);
        const replyHashes = replySteps === void 0 ? void 0 : hashSteps(replySteps);
        if (replyHashes !== void 0) {
          this.#head = {
            generation: this.#generation,
            model: pending.model,
            interactionId: responseId,
            stepHashes: [...pending.fullInputHashes, ...replyHashes],
            updatedAtMs: this.#now()
          };
          this.#forceFreshRoot = false;
          this.#invalidationPending = false;
          committed = true;
        }
      }
      if (!committed && pending.mode === "continued") {
        if (message.stopReason === "error" || message.stopReason === "aborted") {
          pending.rejected = true;
        }
        this.#clearHeadMatching(pending.continuedInteractionId);
        this.#forceFreshRoot = true;
      }
    } else if (!sameBinding && pending.mode === "continued") {
      this.#clearHeadMatching(pending.continuedInteractionId);
      this.#forceFreshRoot = true;
    }
    return {
      mode: pending.mode,
      reason: pending.reason,
      fullInputSteps: pending.fullInputHashes.length,
      matchedSteps: pending.matchedSteps,
      wireInputSteps: pending.wireInputSteps,
      wireRequestBytes: pending.wireRequestBytes,
      ...pending.ageMs === void 0 ? {} : { ageMs: pending.ageMs },
      httpAttempts: pending.httpAttempts,
      ...pending.httpStatus === void 0 ? {} : { httpStatus: pending.httpStatus },
      committed,
      rejected: pending.rejected
    };
  }
  /** Clears any unconsumed pending request on `agent_settled` so stale state cannot leak. */
  onTurnSettled() {
    const pending = this.#pending;
    if (pending === void 0) return;
    this.#pending = void 0;
    if (pending.mode === "continued") {
      this.#clearHeadMatching(pending.continuedInteractionId);
      this.#forceFreshRoot = true;
    }
  }
  #rejectActiveContinuation(pending) {
    pending.rejected = true;
    this.#clearHeadMatching(pending.continuedInteractionId);
    this.#forceFreshRoot = true;
  }
  #clearHeadMatching(interactionId) {
    if (interactionId === void 0 || this.#head?.interactionId === interactionId) {
      this.#head = void 0;
    }
  }
  #recordNative(model, reason, stepCount, wireRequestBytes) {
    if (this.#pending !== void 0) {
      this.#pending.ambiguous = true;
      return;
    }
    this.#pending = {
      generation: this.#generation,
      requestSeq: ++this.#requestSeq,
      model,
      mode: "native",
      reason,
      fullInputHashes: Array.from({ length: stepCount }, () => ""),
      matchedSteps: 0,
      wireInputSteps: stepCount,
      wireRequestBytes,
      httpAttempts: 0,
      rejected: false,
      streamError: false,
      ambiguous: false
    };
  }
  #recordBypass(model, reason, stepCount, wireRequestBytes) {
    if (this.#pending !== void 0) {
      this.#pending.ambiguous = true;
      return;
    }
    this.#pending = {
      generation: this.#generation,
      requestSeq: ++this.#requestSeq,
      model,
      mode: "bypass",
      reason,
      fullInputHashes: Array.from({ length: stepCount }, () => ""),
      matchedSteps: 0,
      wireInputSteps: stepCount,
      wireRequestBytes,
      httpAttempts: 0,
      rejected: false,
      streamError: false,
      ambiguous: false
    };
  }
};

// packages/extension/src/prompt.ts
import { execFileSync } from "node:child_process";
import { basename as basename2, dirname as dirname2, isAbsolute as isAbsolute2, relative as relative2 } from "node:path";
import {
  formatSkillsForPrompt,
  getDocsPath,
  getExamplesPath,
  getReadmePath,
  parseFrontmatter
} from "@earendil-works/pi-coding-agent";
function targetSkills(files) {
  const skills = /* @__PURE__ */ new Map();
  for (const { path, content } of files) {
    let frontmatter;
    try {
      ({ frontmatter } = parseFrontmatter(content));
    } catch {
      continue;
    }
    const baseDir = dirname2(path);
    const name = typeof frontmatter.name === "string" && frontmatter.name ? frontmatter.name : basename2(baseDir);
    const description = frontmatter.description;
    if (skills.has(name) || typeof description !== "string" || description.trim() === "") continue;
    skills.set(name, {
      name,
      description,
      filePath: path,
      baseDir,
      disableModelInvocation: frontmatter["disable-model-invocation"] === true,
      sourceInfo: { path, baseDir, source: "local", scope: "project", origin: "top-level" }
    });
  }
  return [...skills.values()];
}
function applyTargetContext(event, target) {
  const options = event.systemPromptOptions;
  options.cwd = target.cwd;
  options.contextFiles = target.contextFiles.map((file) => ({ ...file }));
  options.skills = targetSkills(target.skillFiles);
  if (target.customPrompt === void 0) delete options.customPrompt;
  else options.customPrompt = target.customPrompt;
  options.appendSystemPrompt = target.appendSystemPrompt ?? "";
}
function projectRoot(cwd) {
  try {
    return execFileSync("git", ["rev-parse", "--show-toplevel"], {
      cwd,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"]
    }).trim() || cwd;
  } catch {
    return cwd;
  }
}
function freezePrompt(event, target) {
  const options = event.systemPromptOptions;
  const cwd = options.cwd;
  const workspace = target?.workspace ?? projectRoot(cwd);
  const externalPaths = [];
  const resourcePath = (path, kind, index2) => {
    const rel = relative2(workspace, path);
    if (!isAbsolute2(rel) && rel !== ".." && !rel.startsWith("../")) return rel;
    const alias = `external-${kind}/${index2}/${basename2(path)}`;
    externalPaths.push(`${alias}: ${JSON.stringify(path)}`);
    return alias;
  };
  options.contextFiles = options.contextFiles?.map((file, index2) => ({
    ...file,
    path: resourcePath(file.path, "context", index2)
  })) ?? [];
  options.skills = options.skills?.map((skill, index2) => ({
    ...skill,
    filePath: resourcePath(skill.filePath, "skill", index2)
  })) ?? [];
  const docs = [];
  if (!options.customPrompt) {
    options.sections.docs = "Pi documentation locations are listed in the session section when available.";
    if (target === void 0) {
      docs.push(
        `Main documentation: ${getReadmePath()}`,
        `Additional docs: ${getDocsPath()}`,
        `Examples: ${getExamplesPath()}`
      );
    }
  }
  const marker = "<cwd>\n" + cwd.replace(/\\/g, "/") + "\n</cwd>";
  const rendered = event.systemPrompt;
  const index = rendered.lastIndexOf(marker);
  const stable = index < 0 ? rendered : (rendered.slice(0, index) + rendered.slice(index + marker.length)).trimEnd();
  const blocks = [];
  if (target) {
    let cursor = 0;
    const record2 = (text) => {
      const start = stable.indexOf(text, cursor);
      if (start < 0) throw new Error("matrix-pi: target prompt rendering changed");
      blocks.push({ start, text });
      cursor = start + text.length;
    };
    if (options.customPrompt) {
      record2(stable === options.customPrompt.trimEnd() ? stable : options.customPrompt);
    }
    if (options.appendSystemPrompt)
      record2("<addendum>\n" + options.appendSystemPrompt + "\n</addendum>");
    for (const { path, content } of options.contextFiles) {
      record2(`<project_instructions path="${path}">
${content}
</project_instructions>`);
    }
    const readers = ["read", "bash"];
    const reader = readers.find(
      (name) => options.selectedTools.includes(name) && !options.hiddenTools.includes(name)
    ) ?? (readers.some((name) => options.selectedTools.includes(name)) ? "indirect" : void 0);
    if (reader && options.skills.length) {
      const skills = formatSkillsForPrompt(options.skills, reader).trim();
      if (skills) record2("<skills>\n" + skills + "\n</skills>");
    }
  }
  return {
    ...target ? { blocks } : {},
    stable,
    session: "<session>\n" + marker + `
<workspace>
${workspace}
</workspace>
Project-relative resource paths resolve against the workspace root.
` + (externalPaths.length > 0 ? "Resolve these external resource labels to their actual paths before using tools:\n" + externalPaths.join("\n") + "\n" : "") + (docs.length > 0 ? docs.join("\n") + "\n" : "") + (target === void 0 ? "" : [
      "<environment>",
      `Working directory: ${target.cwd}`,
      `Platform: ${target.platform}`,
      `Shell: ${target.shell}`,
      ...target.osVersion === void 0 ? [] : [`OS version: ${target.osVersion}`],
      ...target.hostname === void 0 ? [] : [`Hostname: ${target.hostname}`],
      `Session start date (UTC): ${(/* @__PURE__ */ new Date()).toISOString().slice(0, 10)}`,
      "Git status at session start:",
      target.gitStatus,
      "</environment>",
      ""
    ].join("\n")) + "</session>"
  };
}
function fullPrompt(prompt) {
  return prompt.stable + "\n\n" + prompt.session;
}
var breakpoint = { mode: "explicit" };
function markLast(item, key) {
  const value = item[key];
  const blocks = typeof value === "string" ? [{ type: "input_text", text: value }] : value;
  if (!Array.isArray(blocks) || blocks.length === 0) return;
  item[key] = blocks.map(
    (block, i) => i === blocks.length - 1 ? { ...block, prompt_cache_breakpoint: breakpoint } : block
  );
}
function explicitCache(payload, prompt, key) {
  if (typeof payload !== "object" || payload === null) return payload;
  const body = payload;
  if (!Array.isArray(body.input)) return payload;
  const input = body.input;
  const systemIndex = input[0]?.type === "additional_tools" ? 1 : 0;
  const system = input[systemIndex];
  if (system?.role !== "developer" || system.content !== fullPrompt(prompt)) return payload;
  const stable = { ...system, content: prompt.stable };
  markLast(stable, "content");
  const conversation = input.slice(systemIndex + 1).map((item) => {
    const copy = { ...item };
    if (copy.type === "function_call_output" && typeof copy.output === "string") {
      copy.output = [{ type: "input_text", text: copy.output }];
    }
    return copy;
  });
  for (let i = conversation.length - 1; i >= 0; i--) {
    const item = conversation[i];
    if (item.role === "user" || item.type === "function_call_output") {
      markLast(item, item.role === "user" ? "content" : "output");
      break;
    }
  }
  return {
    ...body,
    prompt_cache_retention: void 0,
    prompt_cache_options: { mode: "explicit" },
    ...key === void 0 ? {} : { prompt_cache_key: key },
    input: [
      ...input.slice(0, systemIndex),
      stable,
      { role: "developer", content: prompt.session },
      ...conversation
    ]
  };
}
function upgradeEphemeralCache(value, cacheControl) {
  if (Array.isArray(value)) {
    let changed = false;
    const mapped = value.map((entry) => {
      const next2 = upgradeEphemeralCache(entry, cacheControl);
      if (next2 !== entry) changed = true;
      return next2;
    });
    return changed ? mapped : value;
  }
  if (typeof value !== "object" || value === null) return value;
  const record2 = value;
  let next;
  const existing = record2.cache_control;
  if (typeof existing === "object" && existing !== null && existing.type === "ephemeral") {
    next = { ...record2, cache_control: { ...cacheControl } };
  }
  if (Array.isArray(record2.content)) {
    const content = upgradeEphemeralCache(record2.content, cacheControl);
    if (content !== record2.content) next = { ...next ?? record2, content };
  }
  return next ?? value;
}
function anthropicCache(payload, prompt, ttl) {
  const body = payload;
  const system = body?.system;
  if (!Array.isArray(system) || system.length !== 1 || system[0]?.text !== fullPrompt(prompt))
    return payload;
  const cacheControl = ttl === void 0 ? { type: "ephemeral" } : { type: "ephemeral", ttl };
  const tools = ttl === void 0 || !Array.isArray(body.tools) ? body.tools : upgradeEphemeralCache(body.tools, cacheControl);
  const messages = ttl === void 0 || !Array.isArray(body.messages) ? body.messages : upgradeEphemeralCache(body.messages, cacheControl);
  return {
    ...body,
    ...tools === body.tools ? {} : { tools },
    ...messages === body.messages ? {} : { messages },
    system: [
      { type: "text", text: prompt.stable, cache_control: cacheControl },
      { type: "text", text: "\n\n" + prompt.session }
    ]
  };
}

// packages/extension/src/remote-tools.ts
import { posix as posix2 } from "node:path";
import {
  createBashToolDefinition,
  createEditToolDefinition,
  createFindToolDefinition,
  createGrepToolDefinition,
  createLsToolDefinition,
  createReadToolDefinition,
  createWriteToolDefinition,
  DEFAULT_MAX_BYTES,
  formatDimensionNote,
  formatSize,
  resizeImage,
  truncateHead,
  truncateLine,
  truncateTail
} from "@earendil-works/pi-coding-agent";
function textResult(text, details) {
  return { content: [{ type: "text", text }], details };
}
function rangeText(bytes, { path, offset, limit }) {
  const lines = bytes.toString("utf8").split("\n");
  const start = offset ? Math.max(0, offset - 1) : 0;
  if (start >= lines.length) {
    throw new Error(`Offset ${offset} is beyond end of file (${lines.length} lines total)`);
  }
  const end = limit === void 0 ? lines.length : Math.min(start + limit, lines.length);
  const truncation = truncateHead(lines.slice(start, end).join("\n"));
  let text = truncation.content;
  if (truncation.firstLineExceedsLimit) {
    const size = formatSize(Buffer.byteLength(lines[Math.floor(start)] ?? ""));
    text = `[Line ${start + 1} is ${size}, exceeds ${formatSize(DEFAULT_MAX_BYTES)} limit. Use bash: sed -n '${start + 1}p' ${path} | head -c ${DEFAULT_MAX_BYTES}]`;
  } else if (truncation.truncated) {
    const last = start + truncation.outputLines;
    const limitText = truncation.truncatedBy === "bytes" ? ` (${formatSize(DEFAULT_MAX_BYTES)} limit)` : "";
    text += `

[Showing lines ${start + 1}-${last} of ${lines.length}${limitText}. Use offset=${last + 1} to continue.]`;
  } else if (end < lines.length) {
    text += `

[${lines.length - end} more lines in file. Use offset=${end + 1} to continue.]`;
  }
  return {
    ...textResult(text, truncation.truncated ? { truncation } : void 0),
    structuredContent: text
  };
}
function imageMime(bytes) {
  if (bytes[0] === 255 && bytes[1] === 216 && bytes[2] === 255 && bytes[3] !== 247)
    return "image/jpeg";
  if (bytes.subarray(0, 8).equals(Buffer.from([137, 80, 78, 71, 13, 10, 26, 10])) && bytes.toString("ascii", 12, 16) === "IHDR")
    return "image/png";
  if (/^GIF8[79]a/.test(bytes.toString("ascii", 0, 6))) return "image/gif";
  if (bytes.toString("ascii", 0, 4) === "RIFF" && bytes.toString("ascii", 8, 12) === "WEBP")
    return "image/webp";
  if (bytes.length >= 26 && bytes.toString("ascii", 0, 2) === "BM" && bytes.readUInt32LE(10) >= 26 && bytes.readUInt32LE(10) < bytes.length)
    return "image/bmp";
  return void 0;
}
function editContent(path, original, edits) {
  if (edits.length === 0)
    throw new Error("Edit tool input is invalid. edits must contain at least one replacement.");
  const bom = original.startsWith("\uFEFF") ? "\uFEFF" : "";
  const source = original.slice(bom.length);
  const offsets = [0];
  const normalized = source.replace(/\r\n?/g, (eol, index) => {
    if (eol.length === 2) offsets.push(index + 1);
    return "\n";
  });
  const sourceIndex = (index) => {
    let left = 1;
    let right = offsets.length;
    while (left < right) {
      const middle = Math.floor((left + right) / 2);
      if (offsets[middle] - middle < index) left = middle + 1;
      else right = middle;
    }
    return index + left - 1;
  };
  const editsByPosition = edits.map(({ oldText, newText }) => {
    const match = oldText.replace(/\r\n?/g, "\n");
    const start = normalized.indexOf(match);
    if (!match || start < 0) {
      throw new Error(
        `Could not find the exact text in ${path}. The old text must match exactly.`
      );
    }
    if (normalized.indexOf(match, start + 1) !== -1) {
      throw new Error(`Found multiple occurrences in ${path}. The old text must be unique.`);
    }
    const from = sourceIndex(start);
    const to = sourceIndex(start + match.length);
    const eol = /\r\n|\r|\n/.exec(source.slice(from, to))?.[0] ?? /\r\n|\r|\n/.exec(source)?.[0] ?? "\n";
    return { from, to, text: newText.replace(/\r\n?|\n/g, eol) };
  }).toSorted((a, b) => a.from - b.from);
  let at = 0;
  const output = [bom];
  for (const { from, to, text } of editsByPosition) {
    if (from < at) throw new Error(`Edits in ${path} overlap. Use disjoint exact replacements.`);
    output.push(source.slice(at, from), text);
    at = to;
  }
  output.push(source.slice(at));
  const content = output.join("");
  if (content === original) throw new Error(`No changes made to ${path}.`);
  return content;
}
function listed(lines, limit, limited, label, empty) {
  if (lines.length === 0 && !limited) return textResult(empty, void 0);
  const truncation = truncateHead(lines.slice(0, limit).join("\n"), {
    maxLines: Number.MAX_SAFE_INTEGER
  });
  const notices = [];
  if (lines.length > limit) {
    notices.push(
      `${limit} ${label} limit reached${label === "entries" ? `. Use limit=${limit * 2} for more` : ""}`
    );
  }
  if (truncation.truncated || limited)
    notices.push(`${formatSize(DEFAULT_MAX_BYTES)} limit reached`);
  return textResult(
    truncation.content + (notices.length > 0 ? `

[${notices.join(". ")}]` : ""),
    notices.length === 0 ? void 0 : {
      ...lines.length > limit ? label === "entries" ? { entryLimitReached: limit } : { resultLimitReached: limit } : {},
      ...truncation.truncated ? { truncation } : {}
    }
  );
}
function decodeRg(data) {
  if (data?.text !== void 0) return data.text;
  return data?.bytes === void 0 ? "" : Buffer.from(data.bytes, "base64").toString("utf8");
}
function grepResult(result, limit, context) {
  if (result.exitCode !== 0 && result.exitCode !== 1) {
    throw new Error(result.stderr.trim() || `ripgrep exited with code ${result.exitCode}`);
  }
  const rows = [];
  let matches = 0;
  let reached = false;
  let linesTruncated = false;
  let lastPath = "";
  let trailingEnd = 0;
  for (const line of result.stdout.split("\n")) {
    if (!line) continue;
    let event;
    try {
      event = JSON.parse(line);
    } catch {
      if (result.outputLimited) break;
      throw new Error("matrix-pi: invalid target ripgrep output");
    }
    if (event.type !== "match" && event.type !== "context") continue;
    const name = decodeRg(event.data?.path);
    const path = posix2.isAbsolute(name) ? posix2.basename(name) : name.replace(/^\.\//, "");
    const number = event.data?.line_number;
    if (!path || number === void 0) continue;
    if (matches >= limit) {
      if (event.type === "match") reached = true;
      if (path !== lastPath || number > trailingEnd) {
        if (reached) break;
        continue;
      }
    }
    const isMatch = event.type === "match" && matches < limit;
    const { text, wasTruncated } = truncateLine(decodeRg(event.data?.lines).replace(/\r?\n?$/, ""));
    rows.push(isMatch ? `${path}:${number}: ${text}` : `${path}-${number}- ${text}`);
    linesTruncated ||= wasTruncated;
    if (isMatch && ++matches === limit) {
      lastPath = path;
      trailingEnd = number + context;
    }
  }
  if (matches === 0 && !result.outputLimited) return textResult("No matches found", void 0);
  const truncation = truncateHead(rows.join("\n"), { maxLines: Number.MAX_SAFE_INTEGER });
  const notices = [];
  if (reached)
    notices.push(
      `${limit} matches limit reached. Use limit=${limit * 2} for more, or refine pattern`
    );
  if (truncation.truncated || result.outputLimited)
    notices.push(`${formatSize(DEFAULT_MAX_BYTES)} limit reached`);
  if (linesTruncated)
    notices.push("Some lines truncated to 500 chars. Use read tool to see full lines");
  return textResult(
    truncation.content + (notices.length > 0 ? `

[${notices.join(". ")}]` : ""),
    notices.length === 0 ? void 0 : {
      ...reached ? { matchLimitReached: limit } : {},
      ...truncation.truncated ? { truncation } : {},
      ...linesTruncated ? { linesTruncated } : {}
    }
  );
}
function grepArgs(args, context) {
  return [
    "rg",
    "--no-config",
    "--json",
    "--line-number",
    "--color=never",
    "--hidden",
    ...args.ignoreCase ? ["--ignore-case"] : [],
    ...args.literal ? ["--fixed-strings"] : [],
    ...args.glob ? ["--glob", args.glob.replace(/^(!?)(?:\.\/)+/, "$1")] : [],
    ...context > 0 ? ["--context", String(context)] : [],
    "--",
    args.pattern
  ];
}
function registerRemoteTools(pi, channel, target) {
  const cwd = target.cwd;
  const pathFor = (path = ".") => targetPath(path || ".", cwd, target.home);
  const read = async (path, signal) => Buffer.from(
    await channel.execute({ method: "fs/readFile", path: pathFor(path) }, signal),
    "base64"
  );
  const write = (path, content, signal) => channel.execute(
    { method: "fs/writeFile", path: pathFor(path), content },
    signal
  );
  const search = (path, argv, signal) => channel.execute({ method: "process/search", path, argv }, signal);
  pi.registerTool({
    ...createReadToolDefinition(cwd),
    async execute(_id, args, signal, _update, ctx) {
      const bytes = await read(args.path, signal);
      const mime = imageMime(bytes);
      if (mime === void 0) return rangeText(bytes, args);
      const profile = ctx?.model?.inputLimits?.images?.resize;
      const options = profile;
      const image = await resizeImage(
        bytes,
        mime,
        mime === "image/bmp" ? {
          ...options,
          maxBytes: Math.min(
            options?.maxBytes ?? 4.5 * 1024 * 1024,
            Math.ceil(bytes.length / 3) * 4
          )
        } : options
      );
      if (image === null) {
        const text = `Read image file [${mime}]
[Image omitted: could not be resized below the inline image size limit.]`;
        return { ...textResult(text, void 0), structuredContent: text };
      }
      const dimension = formatDimensionNote(image);
      const note = `Read image file [${image.mimeType}]` + (mime === "image/bmp" && image.mimeType !== mime ? `
[Image converted from ${mime} to ${image.mimeType}.]` : "") + (dimension === void 0 ? "" : `
${dimension}`);
      const block = { type: "image", data: image.data, mimeType: image.mimeType };
      return {
        content: [{ type: "text", text: note }, block],
        details: ctx?.model && !ctx.model.input.includes("image") ? { imageUnsupportedByModel: ctx.model.id } : void 0,
        structuredContent: { ...block, note }
      };
    }
  });
  pi.registerTool({
    ...createWriteToolDefinition(cwd),
    executionMode: "sequential",
    async execute(_id, args, signal) {
      await write(args.path, args.content, signal);
      return textResult(`Successfully wrote to ${args.path}`, void 0);
    }
  });
  pi.registerTool({
    ...createEditToolDefinition(cwd),
    executionMode: "sequential",
    async execute(_id, args, signal) {
      const bytes = await read(args.path, signal);
      await write(args.path, editContent(args.path, bytes.toString("utf8"), args.edits), signal);
      return textResult(
        `Successfully replaced ${args.edits.length} block(s) in ${args.path}.`,
        void 0
      );
    }
  });
  pi.registerTool({
    ...createBashToolDefinition(cwd),
    async execute(_id, args, signal) {
      const started = performance.now();
      const result = await channel.execute(
        { method: "process/bash", ...args },
        signal
      );
      const truncation = truncateTail(result.output);
      let text = truncation.content || "(no output)";
      const { fullOutputPath, fullOutputError } = result;
      if (truncation.truncated || result.outputLimited) {
        const fullOutput = fullOutputPath ? `Full output: ${fullOutputPath}` : `Could not save the full output: ${fullOutputError ?? "target capture limit reached"}`;
        const start = truncation.totalLines - truncation.outputLines + 1;
        const range = truncation.lastLinePartial ? `Showing last ${formatSize(truncation.outputBytes)} of line ${start} (line is ${formatSize(Buffer.byteLength(result.output.trimEnd().split("\n").at(-1) ?? ""))})` : `Showing lines ${start}-${truncation.totalLines} of ${truncation.totalLines}` + (truncation.truncatedBy === "bytes" ? ` (${formatSize(DEFAULT_MAX_BYTES)} limit)` : "");
        text += `

[${range}. ${fullOutput}]`;
      }
      if (result.timedOutSeconds !== void 0) {
        throw new Error(
          `${text}

Command timed out after ${result.timedOutSeconds} seconds and was stopped. Set timeout for longer commands (default ${BASH_TIMEOUT_SECONDS}, maximum ${MAX_BASH_TIMEOUT_SECONDS} seconds).`
        );
      }
      if (result.exitCode === null)
        throw new Error(`${text}

Command terminated without an exit code`);
      if (result.exitCode !== 0) text += `

Command exited with code ${result.exitCode}`;
      return {
        ...textResult(
          text,
          truncation.truncated || result.outputLimited ? {
            truncation,
            ...fullOutputPath === void 0 ? {} : { fullOutputPath },
            ...fullOutputError === void 0 ? {} : { fullOutputError }
          } : void 0
        ),
        isError: result.exitCode !== 0,
        structuredContent: {
          output: result.output,
          truncated: result.outputLimited,
          exit_code: result.exitCode,
          wall_time_seconds: Math.round((performance.now() - started) / 100) / 10
        }
      };
    }
  });
  pi.registerTool({
    ...createLsToolDefinition(cwd),
    async execute(_id, { path, limit }, signal) {
      const entries = await channel.execute(
        {
          method: "fs/readDirectory",
          path: pathFor(path)
        },
        signal
      );
      return listed(
        entries.toSorted((a, b) => a.fileName.toLowerCase().localeCompare(b.fileName.toLowerCase())).map((entry) => entry.fileName + (entry.isDirectory ? "/" : "")),
        Math.max(1, Math.floor(limit ?? 500)),
        false,
        "entries",
        "(empty directory)"
      );
    }
  });
  pi.registerTool({
    ...createFindToolDefinition(cwd),
    async execute(_id, { path, pattern, limit }, signal) {
      const root = pathFor(path);
      const count = Math.min(5e4, Math.max(1, Math.floor(limit ?? 1e3)));
      const glob = pattern.replace(/^(?:\.\/)+/, "");
      const wholePath = glob.includes("/");
      const anchored = wholePath && !posix2.isAbsolute(glob);
      const escaped = root.replace(/\/+$/, "").replace(/[\\*?[\]{}]/g, "\\$&");
      const result = await search(
        root,
        [
          "fd",
          "--color=never",
          "--hidden",
          "--glob",
          "--max-results",
          String(count + 1),
          ...target.gitStatus === "Not a git repository" ? ["--no-require-git"] : [],
          ...wholePath ? ["--full-path"] : [],
          ...anchored && glob.toLowerCase() === glob ? ["--ignore-case"] : [],
          "--",
          anchored ? `${escaped}/${glob}` : glob
        ],
        signal
      );
      if (result.exitCode !== 0)
        throw new Error(result.stderr.trim() || `fd exited with code ${result.exitCode}`);
      const entries = result.stdout.split("\n").map((line) => line.trim().replace(/^\.\//, "")).filter(Boolean);
      return listed(
        entries,
        count,
        result.outputLimited,
        "results",
        "No files found matching pattern"
      );
    }
  });
  pi.registerTool({
    ...createGrepToolDefinition(cwd),
    async execute(_id, args, signal) {
      const context = Math.min(1e3, Math.max(0, Math.floor(args.context ?? 0)));
      const limit = Math.max(1, Math.floor(args.limit ?? 100));
      return grepResult(
        await search(pathFor(args.path), grepArgs(args, context), signal),
        limit,
        context
      );
    }
  });
}

// packages/extension/src/prefix.ts
import { createHash as createHash2 } from "node:crypto";
var HISTORY_KEYS = ["input", "messages", "contents"];
function isRecord4(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
function stableJson(value) {
  return JSON.stringify(
    value,
    (key, inner) => key === "cache_control" || key === "prompt_cache_breakpoint" ? void 0 : inner
  );
}
function isSystemEntry(entry) {
  return isRecord4(entry) && (entry.role === "system" || entry.role === "developer");
}
function splitPayload(payload) {
  if (!isRecord4(payload)) {
    return { historyKey: void 0, staticJson: stableJson(payload) ?? "null", history: [] };
  }
  const historyKey = HISTORY_KEYS.find((key) => Array.isArray(payload[key]));
  if (historyKey === void 0) {
    return { historyKey, staticJson: stableJson(payload), history: [] };
  }
  const entries = payload[historyKey];
  let systemCount = 0;
  while (systemCount < entries.length && isSystemEntry(entries[systemCount])) systemCount++;
  const rest = {};
  for (const [key, value] of Object.entries(payload)) {
    rest[key] = key === historyKey ? entries.slice(0, systemCount) : value;
  }
  return {
    historyKey,
    staticJson: stableJson(rest),
    history: entries.slice(systemCount).map((entry) => stableJson(entry))
  };
}
function sha256(text) {
  return createHash2("sha256").update(text).digest("hex");
}
var PrefixTracker = class {
  #staticFingerprint;
  #history = [];
  #index = 0;
  observe(payload, stableSystem) {
    const parts = splitPayload(payload);
    const staticFingerprint = stableSystem === void 0 ? sha256(parts.staticJson) : sha256(stableJson({ tools: requestTools(payload), system: stableSystem }));
    const staticChanged = this.#staticFingerprint !== void 0 && this.#staticFingerprint !== staticFingerprint;
    let reused = 0;
    let boundary = 0;
    while (reused < this.#history.length && reused < parts.history.length) {
      const previous = this.#history[reused];
      if (previous !== parts.history[reused]) break;
      boundary += Buffer.byteLength(previous);
      reused++;
    }
    const observation = {
      staticFingerprint,
      staticChanged,
      historyPrefixOk: reused === this.#history.length,
      historyBoundaryBytes: boundary,
      index: this.#index++
    };
    this.#staticFingerprint = staticFingerprint;
    this.#history = parts.history;
    return observation;
  }
  reset() {
    this.#staticFingerprint = void 0;
    this.#history = [];
    this.#index = 0;
  }
};
function requestTools(payload) {
  if (!isRecord4(payload)) return [];
  const config = isRecord4(payload.config) ? payload.config : void 0;
  const request = isRecord4(payload.request) ? payload.request : void 0;
  const rawTools = payload.tools ?? config?.tools ?? request?.tools;
  const tools = Array.isArray(rawTools) ? rawTools.flatMap(
    (tool) => isRecord4(tool) && Array.isArray(tool.functionDeclarations) ? tool.functionDeclarations : [tool]
  ) : [];
  const initial = Array.isArray(payload.input) ? payload.input[0] : void 0;
  return [
    ...tools,
    ...isRecord4(initial) && initial.type === "additional_tools" && Array.isArray(initial.tools) ? initial.tools : []
  ];
}
function breakpointCount(value) {
  if (Array.isArray(value))
    return value.reduce((sum, item) => sum + breakpointCount(item), 0);
  if (!isRecord4(value)) return 0;
  return Object.entries(value).reduce(
    (sum, [key, item]) => sum + (key === "prompt_cache_breakpoint" || key === "cache_control" ? 1 : breakpointCount(item)),
    0
  );
}

// packages/extension/src/index.ts
var EXTENSION_VERSION = "0.6.3";
var TARGET_PROMPT_VERSION = 1;
var SUMMARY_PROMPT = `You are a context summarization assistant. Your task is to read a conversation between a user and an AI assistant, then produce a structured summary following the exact format specified.

Do NOT continue the conversation. Do NOT respond to any questions in the conversation. ONLY output the structured summary.`;
var ALLOWED_PROVIDERS = /* @__PURE__ */ new Set([
  "google-ai-ultra",
  "deepseek",
  "openai",
  "anthropic"
]);
function isAllowedProvider(provider) {
  return ALLOWED_PROVIDERS.has(provider);
}
function contentText(content) {
  if (typeof content === "string") return content;
  return content.filter((part) => part.type === "text" && typeof part.text === "string").map((part) => part.text).join("");
}
function retainedUserTexts(ctx) {
  const texts = [];
  for (const entry of ctx.sessionManager.buildContextEntries()) {
    if (entry.type !== "message") continue;
    const message = entry.message;
    if (message.role === "user" && message.content !== void 0) {
      texts.push(contentText(message.content));
    }
  }
  return texts;
}
async function matrixPi(pi) {
  const config = parseConfig(process.env[CONFIG_ENV]);
  const allowed = new Set(config.allowedProviders.filter(isAllowedProvider));
  if (allowed.size === 0) throw new Error("matrix-pi: no permitted provider in allowedProviders");
  const channel = await ExtensionChannel.connect(config.socket, config.session);
  let target;
  const remoteTools = /* @__PURE__ */ new Set();
  try {
    const { tools, target: boundTarget } = await channel.manifest();
    target = boundTarget;
    if (Boolean(config.split) !== (target !== void 0)) {
      throw new Error("matrix-pi: target context is missing or unexpected");
    }
    if (target !== void 0) {
      registerRemoteTools(pi, channel, target);
      for (const name of REMOTE_BUILTINS) remoteTools.add(name);
    }
    if (tools.some((tool) => PI_BUILTIN_TOOL_NAMES.has(tool.name))) {
      throw new Error("matrix-pi: MCP tool name collides with a Pi built-in");
    }
    for (const tool of tools) {
      if (config.readOnly && !READ_ONLY_TOOLS.has(tool.name)) continue;
      remoteTools.add(tool.name);
      pi.registerTool({
        name: tool.name,
        label: tool.name,
        description: tool.description,
        parameters: tool.inputSchema,
        exposure: "direct",
        executionMode: "parallel",
        async execute(_callId, args, signal) {
          const result = await channel.invokeTool(
            tool.name,
            args,
            signal
          );
          return { content: result.content, isError: result.isError, details: void 0 };
        }
      });
    }
  } catch (error) {
    channel.close();
    throw error;
  }
  const tracker = new PrefixTracker();
  const ledger = new ContextLedger();
  const googleContinuation = new GoogleInteractionsContinuation();
  let frozen;
  let request;
  let snapshot;
  let creation = new CacheCreation();
  const promptEntry = target === void 0 ? "matrix-pi:frozen-prompt" : "matrix-pi:target-prompt";
  let requestsSeen = false;
  const resetRequest = () => {
    request = void 0;
    snapshot = void 0;
    creation = new CacheCreation();
  };
  const resync = (ctx) => {
    tracker.reset();
    googleContinuation.invalidate();
    resetRequest();
    ledger.rebuild(retainedUserTexts(ctx));
  };
  pi.on("session_start", (_event, ctx) => {
    resync(ctx);
    const saved = ctx.sessionManager.getEntries().findLast((entry) => entry.type === "custom" && entry.customType === promptEntry);
    const data = saved?.type === "custom" ? saved.data : void 0;
    frozen = typeof data?.stable === "string" && typeof data.session === "string" && // Legacy split entries lack the exact rendered spans. Rebuild from the bound target.
    (target === void 0 || data.cwd === target.cwd && data.version === TARGET_PROMPT_VERSION && Array.isArray(data.blocks)) ? {
      stable: data.stable,
      session: data.session,
      ...data.blocks ? { blocks: data.blocks } : {}
    } : void 0;
    channel.hello(ctx.sessionManager.getSessionId(), EXTENSION_VERSION, PI_VERSION);
  });
  pi.on("model_select", (event, ctx) => {
    if (!requestsSeen) return;
    const previous = event.previousModel;
    if (previous?.provider === event.model.provider && previous.id === event.model.id) return;
    resync(ctx);
    channel.invalidation("model_change");
  });
  pi.on("thinking_level_select", (event, ctx) => {
    if (!requestsSeen || event.level === event.previousLevel) return;
    const compat = ctx.model?.compat;
    if (compat?.supportsMidConvoEffort === true) return;
    resync(ctx);
    channel.invalidation("effort_change");
  });
  if (allowed.has("anthropic")) {
    pi.on("session_before_compact", (_event, ctx) => {
      if (ctx.model?.provider === "anthropic") {
        channel.reportPrompt({ prompt: SUMMARY_PROMPT, blocks: [], compaction: true });
      }
    });
    const endSummary = () => channel.endCompaction();
    pi.on("session_compact_failed", endSummary);
    pi.on("session_compact", endSummary);
  }
  pi.on("session_compact", (_event, ctx) => {
    resync(ctx);
    channel.invalidation("compaction");
  });
  pi.on("session_tree", (_event, ctx) => {
    resync(ctx);
    channel.invalidation("fork");
  });
  pi.on("session_shutdown", () => {
    googleContinuation.invalidate();
    channel.close();
  });
  const refusal = (ctx) => {
    if (channel.failure !== void 0) {
      return `matrix-pi: side channel unavailable (${channel.failure.message})`;
    }
    const provider = ctx.model?.provider;
    if (provider === void 0 || !allowed.has(provider)) {
      return `matrix-pi: provider ${provider ?? "<none>"} is not permitted`;
    }
    return void 0;
  };
  pi.on("input", (event, ctx) => {
    if (target !== void 0 && /^\s*\/skill:/i.test(event.text)) {
      channel.refusal(
        "matrix-pi: local skill expansion is unavailable in split placement; use read on the target skill file"
      );
      return { action: "handled" };
    }
    if (event.source !== "rpc") return { action: "continue" };
    const reason = refusal(ctx);
    if (reason !== void 0) {
      channel.refusal(reason);
      return { action: "handled" };
    }
    const pending = channel.takeContext();
    if (pending === void 0) return { action: "continue" };
    channel.consumed(pending.deliveryId);
    return { action: "transform", text: withContext(ledger.render(pending.items), event.text) };
  });
  pi.on("before_agent_start", (event) => {
    if (target !== void 0) {
      applyTargetContext(event, target);
      if (!event.systemPromptOptions.customPrompt) {
        event.systemPromptOptions.sections.docs = "Pi documentation locations are listed in the session section when available.";
      }
    }
    if (frozen === void 0) {
      frozen = freezePrompt(event, target);
      pi.appendEntry(promptEntry, {
        ...frozen,
        ...target === void 0 ? {} : { cwd: target.cwd, version: TARGET_PROMPT_VERSION }
      });
    }
    const systemPrompt = fullPrompt(frozen);
    if (allowed.has("anthropic"))
      channel.reportPrompt({ prompt: systemPrompt, blocks: frozen.blocks ?? [] });
    return { systemPrompt };
  });
  pi.on("before_provider_request", (event, ctx) => {
    const reason = refusal(ctx);
    if (reason !== void 0) {
      channel.refusal(reason);
      return void 0;
    }
    const continuation = googleContinuation.onRequest(event.payload, ctx.model);
    const payload = continuation.payload !== void 0 ? continuation.payload : ctx.model?.api === "openai-responses" && frozen !== void 0 ? explicitCache(event.payload, frozen, config.promptCacheKey) : ctx.model?.provider === "anthropic" && frozen !== void 0 ? anthropicCache(event.payload, frozen, config.anthropicCacheTtl) : event.payload;
    requestsSeen = true;
    if (continuation.resetPrefixTracker) {
      tracker.reset();
      request = void 0;
    } else if (continuation.observePrefix) {
      const observedPayload = continuation.payload !== void 0 ? event.payload : payload;
      const observation = tracker.observe(observedPayload, frozen?.stable);
      request = {
        staticFingerprint: observation.staticFingerprint,
        historyPrefixOk: observation.historyPrefixOk && !observation.staticChanged,
        historyBoundaryBytes: observation.historyBoundaryBytes,
        requestFingerprint: sha256(stableJson(observedPayload)),
        requestBytes: Buffer.byteLength(JSON.stringify(observedPayload)),
        toolCount: requestTools(observedPayload).length,
        breakpointCount: breakpointCount(observedPayload)
      };
      channel.prefix(request);
    }
    return payload === event.payload ? void 0 : payload;
  });
  pi.on("after_provider_response", (event, ctx) => {
    if (ctx.model?.provider === "openai") {
      snapshot = rateLimit("openai", event.status, Object.entries(event.headers)) ?? snapshot;
    } else if (ctx.model?.provider === "google-ai-ultra") {
      googleContinuation.onResponse(event.status, ctx.model.provider);
    }
  });
  pi.on("provider_stream_event", (event) => {
    if (event.provider === "anthropic") creation.observe(event.data);
    else if (event.provider === "google-ai-ultra") {
      googleContinuation.onStreamEvent(event.data, event.provider);
    }
  });
  pi.on("message_end", (event) => {
    const message = event.message;
    if (message.role !== "assistant") return;
    const continuation = googleContinuation.onMessageEnd(
      message
    );
    channel.modelRequest({
      kind: "model_request",
      provider: message.provider,
      model: message.model,
      ...message.thinkingLevel === void 0 ? {} : { effort: message.thinkingLevel },
      status: message.stopReason,
      durationMs: message.durationMs ?? Math.max(0, Date.now() - message.timestamp),
      input: message.usage.input,
      cachedRead: message.usage.cacheRead,
      cacheWrite: message.usage.cacheWrite,
      ...message.provider === "anthropic" ? creation.buckets(
        message.usage.cacheWrite,
        message.usage.cacheWrite1h,
        config.anthropicCacheTtl
      ) : {},
      ...message.provider === "openai" && snapshot ? { rate_limit: snapshot } : {},
      output: message.usage.output,
      ...message.usage.reasoning === void 0 ? {} : { reasoning: message.usage.reasoning },
      ...request === void 0 ? {} : { prefix: request },
      ...continuation === void 0 ? {} : { continuation }
    });
    resetRequest();
  });
  pi.on("agent_settled", () => {
    googleContinuation.onTurnSettled();
    resetRequest();
    channel.turnSettled();
  });
  const gatewayHeaders = parseHeaderLines(process.env[GATEWAY_HEADERS_ENV]);
  pi.on("before_provider_headers", (event, ctx) => {
    if (ctx.model?.provider !== "deepseek") return;
    for (const [name, value] of Object.entries(gatewayHeaders)) event.headers[name] = value;
  });
  pi.on("cache_warming_decision", () => {
    return { action: "stop" };
  });
  if (config.readOnly || target !== void 0) {
    pi.on("user_bash", () => ({
      result: {
        output: config.readOnly ? "matrix-pi: shell forbidden in read-only profile" : "matrix-pi: RPC user_bash is unavailable in split placement",
        exitCode: 1,
        cancelled: false,
        truncated: false
      }
    }));
  }
  pi.on("tool_call", (event, ctx) => {
    if (channel.failure !== void 0) {
      return { block: true, reason: "matrix-pi: side channel unavailable" };
    }
    if (config.readOnly && !READ_ONLY_TOOLS.has(event.toolName)) {
      return { block: true, reason: "matrix-pi: tool forbidden in read-only profile" };
    }
    if (target !== void 0) {
      return remoteTools.has(event.toolName) ? void 0 : {
        block: true,
        reason: "matrix-pi: tool has no target implementation"
      };
    }
    if (isToolCallEventType("write", event) || isToolCallEventType("edit", event)) {
      const decision = decideWrite(event.input.path, ctx.cwd, config.writeRoots, [
        ...config.protectedRoots,
        ...config.privateRoots ?? []
      ]);
      if (!decision.allow) return { block: true, reason: decision.reason };
    } else if (isToolCallEventType("read", event) || isToolCallEventType("grep", event) || isToolCallEventType("find", event) || isToolCallEventType("ls", event)) {
      const decision = decideRead(
        event.input.path ?? ".",
        ctx.cwd,
        config.privateRoots ?? [],
        event.toolName === "grep" || event.toolName === "find"
      );
      if (!decision.allow) return { block: true, reason: decision.reason };
    }
    return void 0;
  });
}
export {
  ALLOWED_PROVIDERS,
  EXTENSION_VERSION,
  matrixPi as default,
  isAllowedProvider
};
