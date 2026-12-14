// Canonical Cowboy Agent API SDK module (`cowboy-ts-v1`) for the
// `Cowboy sandbox` workerd isolate (listLike proxies, keyed positional and
// object aliases, strict unknown-operation hints) without Node/Bun globals.

const LIST_KEYS = {
  "calls.list": ["calls"],
  "docs.list": ["docs"],
  "commands.list": ["commands"],
  "subagents.list": ["subagents"],
  "workflows.list": ["workflows"],
  "automations.list": ["automations"],
  "automations.runs": ["runs"],
  "automations.triage": ["items"],
  "machines.list": ["machines"],
  "sessions.list": ["sessions"],
  "usage.list": ["accounts"],
  "control.list": ["operations", "domains"],
};
const ARRAY_METHODS = [
  "map",
  "filter",
  "find",
  "findIndex",
  "some",
  "every",
  "forEach",
  "reduce",
  "flatMap",
  "slice",
  "includes",
  "at",
];
function listLike(op, value) {
  const key = LIST_KEYS[op]?.find((k) => Array.isArray(value?.[k]));
  if (!key) return value;
  const items = value[key];
  const hidden = (name, descriptor) =>
    Object.defineProperty(value, name, { enumerable: false, ...descriptor });
  for (const name of ARRAY_METHODS) {
    if (!(name in value)) {
      hidden(name, { value: (...args) => items[name](...args) });
    }
  }
  hidden("length", { get: () => items.length });
  hidden(Symbol.iterator, { value: () => items[Symbol.iterator]() });
  return value;
}

const PASSTHROUGH = new Set(["then", "toJSON", "constructor"]);
function suggestFor(namespace, key, target) {
  const has = (name) => Object.prototype.hasOwnProperty.call(target, name);
  if (namespace === "") {
    if (key === "status") {
      return has("session")
        ? "use the top-level matrix_status tool (or matrix.session.info() for this session)"
        : "use the top-level matrix_status tool";
    }
    if (key === "help" && has("api")) {
      return "use matrix.api.help(topic)";
    }
    if ((key === "projects" || key === "workspaces") && has("control")) {
      return 'use matrix.control.read("projects.workspaces", {})';
    }
    if (key === "tasks") {
      const alt = [];
      if (has("calls")) alt.push("matrix.calls.list()");
      if (has("subagents")) alt.push("matrix.subagents.list()");
      if (alt.length > 0) return `use ${alt.join(" or ")}`;
    }
    return null;
  }
  if (namespace === "calls" && (key === "status" || key === "get" || key === "read" || key === "info")) {
    const alt = [];
    if (has("inspect")) alt.push("matrix.calls.inspect(call_id) to inspect state");
    if (has("wait")) alt.push("matrix.calls.wait(call_id, timeout_ms) to wait");
    if (has("result")) alt.push("matrix.calls.result(call_id, {offset, chars}) to read the result");
    if (alt.length > 0) return `use ${alt.join(", ")}`;
  }
  if (namespace === "sessions" && (key === "get" || key === "status" || key === "read") && has("info")) {
    return "use matrix.sessions.info(id)";
  }
  if (namespace === "session") {
    if ((key === "get" || key === "status" || key === "read" || key === "me") && has("info")) {
      return "use matrix.session.info()";
    }
    if (key === "timeline" && has("history")) {
      return "use matrix.session.history({limit, chars})";
    }
  }
  if (namespace === "widgets" && key === "get" && has("read")) {
    return "use matrix.widgets.read(widget_id)";
  }
  if (namespace === "machines" && (key === "get" || key === "info" || key === "status") && has("read")) {
    return "use matrix.machines.read(id)";
  }
  if (namespace === "commands" && (key === "status" || key === "get") && has("read")) {
    return "use matrix.commands.read(command_id)";
  }
  if (namespace === "subagents" && (key === "status" || key === "get") && has("read")) {
    return "use matrix.subagents.read(subagent_id)";
  }
  if (namespace === "documents" && key === "get" && has("read")) {
    return "use matrix.documents.read(id)";
  }
  if (namespace === "automations" && (key === "read" || key === "status") && has("get")) {
    return has("runs")
      ? "use matrix.automations.get(id) or matrix.automations.runs(id)"
      : "use matrix.automations.get(id)";
  }
  if (namespace === "workflows" && (key === "read" || key === "status") && has("get")) {
    return "use matrix.workflows.get(workflow_id)";
  }
  return null;
}
const strict = (object, path, hint, namespace = "") =>
  new Proxy(object, {
    get(target, key, receiver) {
      if (typeof key !== "string" || key in target || PASSTHROUGH.has(key)) {
        return Reflect.get(target, key, receiver);
      }
      const suggestion = suggestFor(namespace, key, target);
      const suffix = suggestion
        ? `; ${suggestion}${hint && !suggestion.includes("matrix.api.help") ? hint : ""}`
        : hint;
      const error = new Error(
        `${path}.${key} does not exist; ${path} has: ${Object.keys(target).join(", ")}${suffix}`,
      );
      error.code = "unknown_operation";
      throw error;
    },
  });

const none = () => ({});
const query = (q) => q ?? {};
const plain = (value) =>
  value !== null && typeof value === "object" && !Array.isArray(value);
const keyed = (key, aliases, shape = (value, q) => ({ ...q, [key]: value })) =>
(first, ...rest) => {
  if (!plain(first)) return shape(first, ...rest);
  const args = { ...(plain(rest[0]) ? rest[0] : {}), ...first };
  for (const alias of aliases) {
    if (!(key in args) && alias in args) {
      args[key] = args[alias];
      delete args[alias];
    }
  }
  return args;
};
const id = keyed("id", ["session_id"]);
const callId = keyed("call_id", ["id"]);
const sessionId = keyed("session_id", ["id"]);

export default function createSdk(rawCall, kinds = /** @type {string[]} */ (/*query-kinds*/[])) {
  const call = async (op, args) => listLike(op, await rawCall(op, args));
  const namespace = (name, methods) =>
    strict(
      Object.freeze(
        Object.fromEntries(
          Object.entries(methods).map(([method, shape]) => [
            method,
            (...values) => call(`${name}.${method}`, shape(...values)),
          ]),
        ),
      ),
      `matrix.${name}`,
      "",
      name,
    );

  // Coalesce synchronous siblings before any request crosses the broker.
  // The broker still charges individual queries on every batch.
  let pending = [];
  const flush = async () => {
    const batch = pending;
    pending = [];
    try {
      const queries = batch.map(x => x.ast);
      const resolve = batch.map(x => x.resolver);
      const results = await call("query.batch", resolve.some(Boolean) ? { queries, resolve } : { queries });
      batch.forEach(({ resolve }, i) => resolve(results[i]));
    } catch (error) {
      batch.forEach(({ reject }) => reject(error));
    }
  };
  const pull = (ast, resolver = null) => new Promise((resolve, reject) => {
    if (!pending.length) Promise.resolve().then(flush);
    pending.push({ ast, resolver, resolve, reject });
  });
  const bind = (kind) => ({
    find: (options = {}) => pull("from" in options ? null : { ...options, from: kind }),
    describe: (options = {}) => pull("describe" in options ? null : { ...options, describe: kind }),
    diff: (options) => pull("kind" in options ? null : { ...options, kind }),
    get: (options) => {
      const q = typeof options === "string" ? { ref: options } : options;
      const qualify = id => typeof id === "string" && !id.includes(":") ? kind + ":" + id : id;
      const ref = Array.isArray(q.ref) ? q.ref.map(qualify) : qualify(q.ref);
      return pull([ref].flat().every(r => typeof r === "string" && r.startsWith(kind + ":"))
        ? { ...q, ref } : null);
    },
  });
  const withLive = (q, live) => {
    const { live: flag = live, ...ast } = q;
    if (flag === undefined) return ast;
    if (typeof flag !== "boolean" || "source" in ast) return null;
    return flag ? { ...ast, source: "live" } : ast;
  };
  const cards = Object.freeze({
    kinds: () => pull({ describe: "domains" }),
    describe: (first, options) => {
      if (!plain(first)) return bind(first).describe(typeof options === "string" ? { facet: options } : options);
      const { kind, ...rest } = first;
      return bind(kind).describe(rest);
    },
    list: (first, filter, cursor) => {
      const { kind, ...options } = plain(first) ? first : { kind: first,
        ...(filter === undefined ? {} : { where: filter }), ...(cursor === undefined ? {} : { cursor }) };
      if ("filter" in options) {
        if ("where" in options) return pull(null);
        options.where = options.filter;
        delete options.filter;
      }
      return pull(withLive({ ...options, from: kind }));
    },
    get: (first, live) => pull(withLive(plain(first) ? first : { ref: first }, live)),
    facet: (first, facet, cursor) => pull(withLive(plain(first) ? first :
      { ref: first, facet, ...(cursor === undefined ? {} : { cursor }) })),
    resolve: (first, workspace) => {
      const { agent, route, inherit, ref, ...options } = plain(first) ? first : { ref: first };
      if ([agent, route, inherit, ref].filter(x => x !== undefined).length !== 1) return pull(null);
      const qualify = (kind, id) => typeof id === "string" && id.startsWith(kind + ":") ? id : kind + ":" + id;
      const id = agent !== undefined ? qualify("agent", agent) : route !== undefined ? qualify("route", route) :
        inherit === true ? "inherit" : ref;
      return pull({ ref: id }, { ...options, ref: id, ...(workspace === undefined ? {} : { workspace }) });
    },
  });
  const matrix = strict(
    Object.freeze({
      ...(kinds.length ? {
        query: ast => pull(ast),
        describe: (first, options) => first === undefined ? pull({ describe: "domains" }) : cards.describe(first, options),
        ...Object.fromEntries(kinds.filter(k => k !== "session").map(k => [k, Object.freeze(bind(k))])),
        cards,
      } : {}),
      control: namespace("control", {
        list: keyed("domain", [], (domain) =>
          domain === undefined ? {} : { domain }),
        describe: keyed("name", []),
        read: (name, input, selection) => ({
          name,
          input: input ?? {},
          ...(selection === undefined ? {} : { selection }),
        }),
      }),
      api: namespace("api", { help: keyed("topic", []) }),
      models: namespace("models", { resolve: query }),
      superagent: namespace("superagent", {
        catalog: none,
        document: (docId, options) => ({ ...options, id: docId }),
        context: (session_id, options) => ({ ...options, session_id }),
      }),
      preferences: namespace("preferences", {
        schema: none,
        get: (scope) => ({ scope }),
      }),
      skills: namespace("skills", {
        list: none,
        get: keyed("uri", ["id"]),
        read: keyed("uri", ["id"]),
        config: keyed("group", ["id"]),
        load: keyed("id", []),
        prompt: keyed("name", [], (name, args) => ({ name, args: args ?? {} })),
      }),
      accounts: namespace("accounts", {
        usage: (account_id) => ({ account_id }),
        browser: (account_id) => ({ account_id }),
        revocation_status: (account_id) => ({ account_id }),
        transition_status: (operation) => ({ operation }),
        list: none,
        login_options: (account_id, machine_id) => ({ account_id, machine_id }),
        logins: (account_id, q) => ({ ...q, account_id }),
        login_status: (account_id, request_id) => ({ account_id, request_id }),
      }),
      browsers: namespace("browsers", {
        list: none,
      }),
      session: strict(Object.freeze({
        ...(kinds.includes("session") ? bind("session") : {}),
        ...namespace("session", {
        info: none,
        usage: none,
        queue: query,
        drafts: query,
        message: (msgId, q) => ({ ...q, id: msgId }),
        events: query,
        history: query,
        event: (seq, q) => ({ ...q, seq }),
        search: query,
        }),
      }), "matrix.session", "", "session"),
      calls: namespace("calls", {
        list: query,
        capabilities: query,
        inspect: callId,
        wait: keyed("call_id", ["id"], (call_id, timeout_ms) =>
          plain(timeout_ms)
            ? { ...timeout_ms, call_id }
            : { call_id, timeout_ms }),
        result: callId,
        observe: (request_id) => ({ request_id }),
      }),
      sessions: namespace("sessions", {
        list: query,
        info: id,
        usage: id,
        queue: sessionId,
        drafts: sessionId,
        message: (session_id, msgId, q) => ({ ...q, session_id, id: msgId }),
        events: sessionId,
        history: sessionId,
        event: (session_id, seq, q) => ({ ...q, session_id, seq }),
        search: sessionId,
      }),
      usage: namespace("usage", {
        list: query,
        read: keyed("account", ["account_id", "id"]),
        diagnostics: query,
      }),
      machines: namespace("machines", {
        list: query,
        read: keyed("id", ["machine", "machine_id"]),
      }),
      configuration: namespace("configuration", {
        schema: (scope, q) => ({ ...q, scope }),
        read: (scope, q) => ({ ...q, scope }),
      }),
      docs: namespace("docs", {
        list: none,
        read: keyed("doc_id", ["id"]),
      }),
      documents: namespace("documents", {
        list: query,
        read: keyed("id", ["document_id"]),
      }),
      widgets: namespace("widgets", {
        list: query,
        read: keyed("widget_id", ["id"]),
      }),
      commands: namespace("commands", {
        list: query,
        read: keyed("command_id", ["id"]),
      }),
      subagents: namespace("subagents", {
        list: query,
        read: keyed("subagent_id", ["id"]),
      }),
      automations: namespace("automations", {
        list: query,
        get: keyed("id", ["automation", "slug"]),
        runs: keyed("id", ["automation", "slug"]),
        run_detail: keyed("run_id", ["id"]),
        triage: query,
      }),
      swarm: namespace("swarm", {
        status: none,
        models: none,
        read: query,
      }),
      workflows: namespace("workflows", {
        list: none,
        get: keyed("workflow_id", ["id"]),
      }),
      code: namespace("code", {
        search: (text, q) =>
          typeof text === "string" ? { ...q, query: text } : (text ?? {}),
        outline: keyed("path", []),
        hover: query,
        diagnostics: (paths) => (Array.isArray(paths) ? { paths } : (paths ?? {})),
        checks: none,
        summary: none,
        symbols: (text, q) =>
          typeof text === "string" ? { ...q, query: text } : (text ?? {}),
      }),
    }),
    "matrix",
    "; help is matrix.api.help(topic)",
  );

  return { matrix };
}
