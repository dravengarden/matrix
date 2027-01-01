// One recording, two independent transports. Never use the adapter to generate
// expected events. Synthetic turns extend the checked-in worker capture.
import { readFileSync } from "node:fs";
import { catalog, pinned } from "./catalog.mjs";
const read = (name) => readFileSync("next/gui/fixture/" + name, "utf8");
const recorded = read("recorded.jsonl")
  .trim()
  .split("\n")
  .map((line) => JSON.parse(line).frame.event);
const forms = JSON.parse(read("forms.json"));
const say = (text, user = false) => ({
  event: "update",
  update: {
    sessionUpdate: user ? "user_message_chunk" : "agent_message_chunk",
    content: { type: "text", text },
  },
});
const start = { event: "turn_started", turn_id: "first", command_id: "first" };
const end = { event: "turn_ended", turn_id: "first", stop_reason: "EndTurn" };
const markdown =
  "## Results\n\n- Check the inputs\n- [Read the guide](/guide)\n\n```ts\nconst total = 3 + 2;\n```\n\n| Test | Result |\n| --- | --- |\n| Sum | Passed |\n\n![Mark](/icon-192.png)";
const notice = (severity, title) => ({
  event: "update",
  update: { sessionUpdate: "notice", severity, title, description: "Check the working directory." },
});
// The new service knows internal IDs and tells the page the names beside them.
// The original page knows only the names. The new page keeps the IDs in its data
// and draws the names, so an ID which a person can read is a fault.
const RAW = {
  machines: { "host-one": "studio", "host-two": "office" },
  accounts: { "codex-main": "personal", "codex-spare": "spare", "google-main": "research" },
};
export const INTERNAL = Object.values(RAW).flatMap((names) => Object.keys(names));
const model = (now, ...others) => [
  {
    id: "model",
    name: "Model",
    type: "select",
    currentValue: now,
    options: [now, ...others].map((value) => ({ value, name: value })),
  },
];
const sessions = new Map();
function add(name, title, events, {
  busy = false, request, queue = [], child = false,
  provider = "codex", account = "codex-main", machine = "host-one", project = "demo",
  options, service = {}, page = {},
} = {}) {
  const session = "n-" + name;
  const created = Date.UTC(2026, 11, 3, 6) - sessions.size * 60000;
  const approvals = Number(name === "approval"),
    questions = Number(name === "question");
  const summary = {
    session,
    provider,
    title,
    ...(project ? { project } : {}),
    ...(account ? { login_scope: account } : {}),
    created_ms: created,
    changed_ms: created,
    last: events.length,
    activity: busy ? "busy" : "idle",
    approvals,
    questions,
    queued: queue.length,
    start: { tag: "ready" },
    tree: true,
    changes: true,
    calls: true,
    ...(child
      ? {
          parent: "n-recorded",
          call: { id: "c-" + name, purpose: "task", state: "finished", notice: "none" },
        }
      : {}),
    ...(options ? { options } : {}),
    ...service,
  };
  const row = {
    id: session,
    provider,
    title,
    cwd: project,
    workspace_name: project || provider,
    ...(project ? { workspace_id: project } : {}),
    ...(account ? { provider_account_id: "bound-" + account, owner_user_id: "demo" } : {}),
    machine_id: RAW.machines[machine],
    created_at_ms: created,
    origin: "web",
    status: busy ? "busy" : "running",
    ...(child ? { parent_session_id: "n-recorded", parent_relation: "spawned" } : {}),
    ...(request ? { attention: { approvals, questions } } : {}),
    ...page,
  };
  const transcript = [],
    envelopes = [],
    items = [];
  for (const [i, event] of events.entries()) {
    const position = i + 1,
      base = { session_id: session, seq: position };
    const user = event.update?.sessionUpdate === "user_message_chunk";
    const prompt = event.cmid ?? "p-" + position;
    if (user)
      items.push({
        prompt,
        text: event.update.content.text,
        state: busy
          ? {
              tag: "running",
              ...(request
                ? {
                    approval: {
                      tag: "approval",
                      epoch: 1,
                      sequence: events.length,
                      request: request.request_id,
                      question: "question",
                      options: request.options.map((o) => o.optionId),
                    },
                  }
                : {}),
            }
          : { tag: "delivered", reply: "Done." },
      });
    transcript.push({
      position,
      ...(user ? { prompt } : {}),
      frame: JSON.stringify({
        type: "runtime",
        frame: {
          type: "worker_event",
          session_id: session,
          worker_epoch: "worker-1",
          runtime_seq: position,
          event,
        },
      }),
    });
    if (event.event === "update" && !event.update.sessionUpdate.startsWith("cowboy_"))
      envelopes.push({
        ...base,
        kind: "update",
        update: event.update,
        ...(user ? { cmid: prompt } : {}),
      });
    if (event.event === "turn_ended")
      envelopes.push({
        ...base,
        kind: "turn_end",
        stop_reason: event.stop_reason,
        usage: event.usage,
      });
    if (event.event === "status" || event.event === "turn_started")
      envelopes.push({ ...base, kind: "lifecycle", status: event.state ?? "busy", detail: null });
    if (event.event === "permission_request")
      envelopes.push({
        ...base,
        kind: event.event,
        request_id: event.request_id,
        options: event.options,
        tool_call: event.tool_call,
      });
  }
  const waiting = queue.map((text, i) => ({
    prompt: "q-" + i,
    text,
    state: { tag: "waiting", reason: { tag: "queued" } },
  }));
  sessions.set(session, {
    summary,
    row,
    options,
    transcript,
    record: {
      tag: "record",
      summary,
      items: [...items, ...waiting],
      queue: { prompts: waiting.map((x) => x.prompt) },
    },
    bootstrap: {
      messages: [
        { type: "snapshot", session_id: session, events: envelopes, reached_start: true },
        {
          type: "sync_patch",
          state: "queue:" + session,
          version: 1,
          value: {
            queue: waiting.map(({ prompt, text }) => ({
              id: prompt,
              cmid: prompt,
              text,
              content: [],
            })),
            drafts: [],
          },
          confirmed: [],
        },
        ...(options ? [{ type: "config_options", session_id: session, options }] : []),
        { type: "session_updated", session: row },
      ],
    },
  });
}
add("recorded", "Fix addition", recorded);
add("markdown", "Read the results", [start, say("Show the results", true), say(markdown), end]);
add("child", "Check tests", [start, say("Check tests", true), say("Tests passed."), end], {
  child: true,
});
for (const [name, key] of [
  ["approval", "command"],
  ["question", "single choice"],
]) {
  const request = forms.find((f) => f.name === key).request;
  add(name, "Waiting for " + name, [start, say("Ask me", true), request], { busy: true, request });
}
add(
  "long",
  "Long history",
  Array.from({ length: 120 }, (_, n) => [
    { ...start, turn_id: "t" + n, command_id: "t" + n },
    say("Check " + n, true),
    say("Finished step " + n),
    { ...end, turn_id: "t" + n },
  ]).flat(),
);
add("running", "Run tests", [start, say("Run the checks", true), say("Running the checks")], {
  busy: true,
  queue: ["Check the report", "Write notes"],
});
add("error", "Build failure", [start, say("Build it", true), notice("error", "Build failed"), end]);
add("notices", "Workspace notice", [
  start,
  say("Inspect it", true),
  notice("warning", "Workspace changed"),
  end,
]);
// Every state and every provider a list can hold, on two Machines, with and
// without a project. The page draws each from the provider catalog.
const turn = [start, say("Do it", true), say("Done."), end];
const agy = { provider: "antigravity", account: "google-main" };
const wait = { resource_wait: "The agent stopped", resource_wait_action: "reload" };
add("agy", "Compare layouts", turn, { ...agy, options: model("gemini-neon-high", "gemini-dawn") });
add("claude", "Draft the notes", turn, {
  provider: "claude-code", account: "", options: model("claude-opus-5-6", "claude-sonnet-5"),
});
add("free", "Plan without a project", turn, {
  account: "codex-spare", machine: "host-two", project: "", options: model("gpt-6-sol", "gpt-6-luna"),
});
const release = { current: "1.2.3", source: "sha256:" + "a".repeat(64) };
const target = { version: "9.0.0", digest: "sha256:" + "b".repeat(64), when_idle: false };
add("pinned", "Update offered", turn, {
  service: { update: { ...release, epoch: 1, version: target.version, target: target.digest, scheduled: false } },
  page: { provider_version: release.current, provider_generation_digest: release.source, provider_update_available: target },
});
add("rested", "Ended worker", turn, { service: { again: "offered" }, page: { status: "exited" } });
add("dead", "Dead worker in its place", turn, {
  service: { again: "offered", worker: { attempt_id: "dead", state: "available" } }, page: wait,
});
add("reload", "Message waits for a reload", turn, {
  queue: ["Go on"], service: { again: "offered" }, page: { status: "exited", ...wait },
});
add("starting", "Starting worker", turn, {
  service: { activity: "starting" }, page: { status: "starting" },
});
add("crashed", "Refused start", turn, {
  service: { start: { tag: "refused", reason: "Machine full" } },
  page: { status: "crashed", resource_wait: "Machine full" },
});
add("child-agy", "Read the sources", turn, {
  ...agy, child: true, busy: true, project: "", options: model("gemini-neon-high"),
  service: { call: { id: "c-child-agy", purpose: "task", state: "open", notice: "none" } },
});
add("child-ask", "Pick a layout", turn, {
  ...agy, child: true,
  service: { call: { id: "c-child-ask", purpose: "task", state: "needs_person", notice: "owed" } },
  page: {
    attention: { approvals: 0, questions: 0, other: 1 },
    resource_wait: "Call needs a person.",
  },
});
const all = [...sessions.values()];
/** The mark each row must have, by its session. */
export const MARKED = Object.fromEntries(all.map(({ summary: { session, provider } }) =>
  [session, catalog(provider)[0].manifest.display.name]));
const expires = Date.UTC(2026, 11, 3, 7, 3);
const who = { account: "Signed in", user_id: "demo", role: "operator", auth_enabled: true,
  primary_auth_method: "matrix", primary_reauth_due_at_ms: expires, session_reauth_kind: null };
const card = (kind, id, name, state, rev, facts) => ({ ref: kind + ":" + id, name, state, rev, facts });
const since = new Date(1796277000000).toISOString();
const cards = {
  account: [
    card("account", "personal", "personal", "Signed in", "1",
      { provider: "codex", machine: "studio", places: "1 of 4", sessions: "n-running" }),
    card("account", "spare", "spare", "Signed in", "1", { provider: "codex", machine: "office", places: "0 of 2" }),
    card("account", "research", "research", "Signed in", "1",
      { provider: "antigravity", machine: "studio", places: "0 of 2" }),
  ],
  machine: [
    card("machine", "studio", "studio", "online", "1796277000000", { since, used: 1, maximum: 4, version: "fixture" }),
    card("machine", "office", "office", "online", "1796277000000", { since, used: 0, maximum: 2, version: "fixture" }),
  ],
  workspace: [card("workspace", "demo", "demo", "configured", "studio", { machine: "studio" })],
  agent: [
    card("agent", "demo", "Codex", "ready", "1", { runtime: "codex", account: "personal", model: "Default" }),
    card("agent", "research", "Antigravity", "ready", "1",
      { runtime: "antigravity", account: "research", model: "Default" }),
  ],
};
const path = "README.md",
  text = "# Read this\n\nThe result is **five**.\n",
  size = text.length,
  revision = "a-1";
const file = { path, name: path, kind: "file", size, mtime_ms: null, mime_hint: "text/plain" };
const diff =
  "diff --git a/README.md b/README.md\n--- a/README.md\n+++ b/README.md\n@@ -1 +1 @@\n-Old result\n+The result is five\n";
const studio = {
  id: "studio",
  display_name: "studio",
  platform: "linux",
  architecture: "x86_64",
  status: "online",
  local: false,
  connected: true,
  schedulable: true,
  workspaces: [{ id: "demo", display_name: "demo", canonical_path: "demo" }],
  components: [{ id: { kind: "machine_host" }, state: "active", version: "fixture",
    generation: "", active_leases: 1 }],
  plugins: [],
  capacity: { max_sessions: 4, draining: false },
  active_sessions: 1,
};
const office = {
  ...studio, id: "office", display_name: "office", workspaces: [], active_sessions: 0,
  components: [{ ...studio.components[0], active_leases: 0 }],
  capacity: { max_sessions: 2, draining: false },
};
const accounts = [
  { id: "bound-codex-main", provider: "codex", label: "personal", machine: "studio" },
  { id: "bound-codex-spare", provider: "codex", label: "spare", machine: "office" },
  { id: "bound-google-main", provider: "antigravity", label: "research", machine: "studio" },
];
const dataset = { dataset_id: "dataset-" + "0".repeat(64), user_id: "demo" };
const counters = {
  db_bytes: 0, events_rows: all.reduce((n, s) => n + s.transcript.length, 0),
  sessions_live: all.length, sessions_deleted: 0, daemon_rss_bytes: 0,
};
const answers = {
  "/v1/settings/metrics": counters,
  "/api/admission/profiles": { profiles: [] },
  "/api/metrics": {
    ...counters,
    observability_pending: 0, observability_accepted_batches: 0, observability_dropped_batches: 0,
    observability_failed_log_batches: 0, observability_failed_metric_batches: 0,
    observability_failed_trace_batches: 0,
  },
  "/api/preferences/about": {
    dataset,
    choices: {
      usage_order: [{ id: "bound-codex-main", name: "personal" }, { id: "bound-codex-spare", name: "spare" }],
      machine_order: [{ id: "studio", name: "studio" }, { id: "office", name: "office" }],
    },
    preferences: { scope: "about", revision: 1, values: {
      usage_order: ["bound-codex-main", "bound-codex-spare"], machine_order: ["studio", "office"], usage_top_bar_hidden: [],
    } },
  },
  "/api/provider-accounts": {
    dataset, session_admission: "enabled",
    // As the original service since every sign-in has a named account.
    retired_default_providers: ["claude-code", "codex", "antigravity"],
    account_controls: { loaded: true, accounts: accounts.map(({ id, provider }) => ({
      account_id: id, provider_id: provider, admitted: true, requires_admission: false,
      supports_logout: false, state: "ok", revision: 1, fences: [], stop_confirmed: false,
      uncertain_effects: [],
    })) },
    registry: {
      revision: 1,
      defaults: { codex: "bound-codex-main", antigravity: "bound-google-main" },
      accounts: accounts.map(({ id, provider, label }) => ({ id, label, enabled: true, provider_id: provider })),
    },
  },
  "/api/provider-accounts/usage": { accounts: accounts.map(({ id, provider, machine }) => ({
    account_id: id, provider_id: provider, machine_id: machine, refreshing: false, signed_in: true,
  })) },
  "/api/usage": { refreshed_at_ms: 1796277000000, next_refresh_at_ms: 1796280600000, refresh_interval_ms: 3600000, providers: [] },
  "/api/usage/executors": { providers: {}, machines: [
    { id: "studio", name: "studio", status: "online" }, { id: "office", name: "office", status: "online" },
  ] },
  "/api/agents": {
    agents: [["demo", "Codex", "codex", "personal"], ["research", "Antigravity", "antigravity", "research"]]
      .map(([id, name, runtime, account]) => ({
        id, name, runtime, backend: runtime, account_id: account, account_label: account,
        revision: 1, model: null, effort: null, allow_session_override: true, archived: false, usable: true,
      })),
  },
  "/api/agents/options": {
    runtimes: ["codex", "antigravity"].map((id) => ({ id, backends: [{ id, accounts: [], choices: [] }] })),
  },
  "/api/agents/placement": {
    ready: true,
    agent_id: "demo",
    agent_revision: 1,
    machine_id: "studio",
    runtime_machine_id: "studio",
    cwd: "demo",
  },
  "/v1/diff": { text: diff, limited: false, mark: "m-1" },
  "/v1/settings/usage": { usage: [] },
  "/v1/settings/about": { about: "fixture" },
  "/v1/settings/machines": {
    machines: [
      {
        machine: "host-one",
        connected: true,
        since_ms: 1796277000000,
        used: 1,
        maximum: 4,
        version: "fixture",
      },
      {
        machine: "host-two",
        connected: true,
        since_ms: 1796277000000,
        used: 0,
        maximum: 2,
        version: "fixture",
      },
    ],
  },
  "/v1/settings/capacity": { capacity: [
    { label: "codex-main", machine: "host-one", maximum: 4, holders: ["n-running"] },
    { label: "codex-spare", machine: "host-two", maximum: 2, holders: [] },
    { label: "google-main", machine: "host-one", maximum: 2, holders: [] },
  ] },
  "/v1/settings/providers": {
    providers: [
      ["codex-main", "codex", true],
      ["codex-spare", "codex", false],
      ["google-main", "antigravity", true],
    ].map(([label, provider, primary]) => ({
      label, provider, primary, signed_in: true, generation: 1, holds: [], pending: false,
      can_login: false, can_logout: false, uncertain: false,
    })),
  },
  "/api/sessions/n-recorded/calls": {
    calls: ["child-ask", "child-agy", "child"].map((name) => {
      const { row, summary } = sessions.get("n-" + name);
      const machine = row.machine_id;
      return {
        call_id: "c-" + name,
        request_id: "c-" + name,
        provider: row.provider,
        provider_account_id: row.provider_account_id,
        purpose: "task",
        labels: { title: row.title },
        placement: { parent_session_id: "n-recorded", machine_id: machine, workspace_id: summary.project ?? "" },
        child_session_id: row.id,
        state: { finished: "completed", open: "running", needs_person: "waiting_input" }[summary.call.state],
        created_at_ms: row.created_at_ms,
        updated_at_ms: row.created_at_ms,
        configuration: summary.options ? { model: summary.options[0].currentValue } : null,
        input_revision: row.id,
        has_result: summary.call.state === "finished",
        runtime_machine_id: machine,
        provider_version: null,
        cancel_requested: false,
        error: null,
      };
    }),
  },
  "/api/project-policies": {
    schema: 1,
    revision: "fixture",
    default_runtime_machine_id: null,
    machines: {},
  },
  "/api/auth/status": {
    product_capabilities: ["cards_query_v1", "agent_placement_v1"],
    registration: { enabled: false, mode: "disabled", accepts_registration: false },
    me: who,
    providers: [{ id: "matrix", display_name: "Matrix", button_label: "Sign in", start_url: "/auth/sign-in" }],
    password_enabled: false,
    login_method_order: ["matrix"],
    logout: { provider_logout: "never", backchannel_logout: false },
    session: {
      activity_sliding_enabled: false, idle_timeout_ms: 86400000,
      passkey_max_age_ms: 86400000, passkey_warning_ms: 0,
      primary_max_age_ms: 86400000, primary_warning_ms: 0,
    },
  },
  "/api/auth/me": who,
  "/api/auth/devices": { devices: [] },
  "/api/auth/sessions": {
    sessions: [{
      id: "fixture-browser", current: true, client_kind: "browser", principal_class: "human",
      created_at_ms: Date.UTC(2026, 11, 3, 6), last_seen_at_ms: Date.UTC(2026, 11, 3, 6, 3),
      expires_at_ms: expires, primary_auth_method: "matrix",
    }],
    active_clients: [], authorized_clients: 1, limit: 4, active_limit: 4, enforcement: "observe",
  },
  "/v1/settings/security": { sessions: [{ current: true, expires_ms: expires }] },
  "/api/sync/dataset": {
    schema: "dravengarden.cowboy.product-sync-dataset/v1",
    dataset_id: "dataset-" + "0".repeat(64),
    user_id: "demo",
    database_version: 2,
    outbox_contract: "atomic-delta-v1",
  },
  "/api/plugins": {
    providers: catalog("codex", "antigravity", "claude-code").concat(pinned("codex", release)),
    authentications: [],
    authentication_executors: [],
    platform: { hosts: [] },
  },
  "/api/workspaces": {
    workspaces: [{ id: "demo", name: "demo", path: "demo", machine_id: "studio" }],
  },
  "/v1/me": { person: "demo", expires_ms: expires },
  "/v1/projects": {
    accounts: [
      { machine: "host-one", provider: "codex", scope: "codex-main" },
      { machine: "host-two", provider: "codex", scope: "codex-spare" },
      { machine: "host-one", provider: "antigravity", scope: "google-main" },
    ].map((account) => ({ ...account, version: "1.0.0", digest: "sha256:" + "0".repeat(64) })),
    session_login: true,
    session_provider_update: true,
    projects: [{ machine: "host-one", name: "demo" }],
    display_names: RAW,
    uploads: true,
    rename: true,
    settings_providers: true,
    settings_usage: true,
    settings_about: true,
    settings_machines: true,
    settings_capacity: true,
  },
  "/v1/tree": { entries: [{ name: path, directory: false }], truncated: false },
  "/v1/file": { size, revision, text },
  "/v1/changes": {
    entries: [{ path, status: "modified", added: 1, removed: 1, mark: "m-1" }],
    truncated: false,
    hidden: 0,
    base: false,
    revision,
  },
};
export function serve(dist, modern, earlier = false, delayMs = 0) {
  return Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    idleTimeout: 0,
    websocket: {
      open(ws) {
        for (const msg of [
          { type: "sessions", sessions: all.map((s) => s.row) },
          { type: "machines", revision: 1, machines: [studio, office], resync: true },
          ...["title", "order", "workspace-order", "folders"].map((state) => ({
            type: "sync_patch",
            state,
            version: 1,
            confirmed: [],
            resync: true,
            value:
              state === "title" ? {} : state === "folders" ? { folders: [], placement: {} } : [],
          })),
          ...all.map(({ row }) => ({
            type: "sync_patch",
            state: "mobile-review:" + row.id,
            version: 0,
            resync: true,
            confirmed: [],
            value: { mode: "git", tabs: [], progress: {}, positions: {} },
          })),
          ...all.flatMap(({ row, options }) =>
            options ? [{ type: "config_options", session_id: row.id, options }] : [],
          ),
          { type: "bootstrap_complete" },
        ])
          ws.send(JSON.stringify(msg));
      },
      message(ws, raw) {
        if (JSON.parse(raw).type === "connection_probe") ws.send(raw);
      },
    },
    async fetch(req, server) {
      if (delayMs) await Bun.sleep(delayMs);
      const p = new URL(req.url).pathname,
        json = Response.json;
      if (!modern && p === "/device-proof.js")
        return new Response(
          'self.CowboyDeviceProof={install(){},resetChallenge(){},proof:async()=>"fixture"}',
          { headers: { "content-type": "application/javascript" } },
        );
      if (!modern && p.endsWith("/manifest"))
        return json({
          apiVersion: 1,
          provider: "worktree",
          revision,
          project: "",
          changeCount: 1,
          bufferMode: "unavailable",
          language: {
            provider: "",
            state: "unavailable",
            diagnostics: false,
            inlayHints: false,
            semanticTokens: false,
            hover: false,
            navigation: false,
            outline: false,
          },
        });
      if (p === "/version") return json({ version: "fixture" });
      if (p === "/ws" && !modern && server.upgrade(req)) return;
      if (p.startsWith("/v1/") && modern) {
        if (p === "/v1/watch")
          return new Response(
            new ReadableStream({
              start(c) {
                c.enqueue(new TextEncoder().encode("{}\n"));
              },
            }),
            { headers: { "content-type": "application/x-ndjson" } },
          );
        if (p === "/v1/commands" || p === "/v1/transcript") {
          const b = await req.json(),
            s = sessions.get(b.session);
          if (p === "/v1/transcript") {
            const events = s.transcript.filter(
              (e) => e.position > (b.after ?? 0) && e.position < (b.before ?? Infinity),
            );
            return json({
              first: 1,
              last: s.transcript.length,
              events: b.after === undefined ? events.slice(-128) : events.slice(0, 128),
            });
          }
          if (b.tag === "list")
            return json({ tag: "listing", sessions: all.map((s) => s.summary) });
          if (b.tag === "history") {
            const from = b.after?.position ?? 0,
              position = from + 32;
            return json({
              ...s.record,
              items: s.record.items.slice(from, position),
              ...(position < s.record.items.length ? { next: { position } } : {}),
            });
          }
          throw Error("Unexpected command " + b.tag);
        }
        if (delayMs && p === "/v1/me") return json({ person: "demo", expires_ms: Date.now() + 3600000 });
        if (answers[p]) return json(answers[p]);
      }
      if (p.startsWith("/api/") && !modern) {
        if (answers[p]) return json(answers[p]);
        if (p === "/api/cards/query") {
          const query = await req.json();
          if (query.describe) return json("agent workspace account machine");
          if (query.ref) return json(Object.values(cards).flat().find((c) => c.ref === query.ref) ?? { error: "not_found" });
          return json({ items: cards[query.from] ?? [] });
        }
        if (p === "/api/history/n-long") {
          const before = Number(new URL(req.url).searchParams.get("before_seq"));
          const older = sessions.get("n-long").bootstrap.messages[0].events.filter(e => e.seq < before);
          const events = older.slice(-128);
          const reached = events.length === older.length;
          return json({ events, reached_start: reached, next_before_seq: reached ? null : events[0].seq });
        }
        if (p.endsWith("/calls")) return json({ calls: [] });
        if (p.endsWith("/bootstrap")) return json(sessions.get(p.split("/")[3]).bootstrap);
        if (p.endsWith("/artifacts/tree"))
          return json({ root: "", entries: [file], truncated: false, total_count: null });
        if (p.endsWith("/artifacts/file"))
          return json({ ...file, encoding: "utf8", text, truncated: false });
        if (p.endsWith("/diff"))
          return json({
            apiVersion: 1,
            path,
            revision: "m-1",
            changeFingerprint: "m-1",
            text: diff,
            added: 1,
            removed: 1,
            truncated: false,
            limited: false,
          });
        if (p.endsWith("/tree"))
          return json({
            apiVersion: 1,
            path: "",
            revision: "",
            entries: [{ name: path, path, kind: "file", ignored: false }],
            truncated: false,
          });
        if (p.endsWith("/file"))
          return json({
            apiVersion: 1,
            path,
            size,
            revision,
            text,
            truncated: false,
            limited: false,
          });
        if (p.endsWith("/changes"))
          return json({
            apiVersion: 1,
            revision,
            changes: [
              {
                path,
                status: "modified",
                staged: false,
                unstaged: true,
                fingerprint: "m-1",
                additions: 1,
                deletions: 1,
              },
            ],
            truncated: false,
            hiddenCount: 0,
            comparisons: [],
            fetchAvailable: false,
          });
      }
      if (p === "/advance" && req.method === "POST") {
        earlier = false;
        return json({});
      }
      const asset = Bun.file(dist + (p === "/" ? "/index.html" : p));
      if (earlier && (p === "/" || p === "/sw.js"))
        return new Response(
          (await asset.text())
            .replace('content="development"', 'content="cowboy-v2108"')
            .replace(/cowboy-v(\d+)/g, (_, n) => "cowboy-v" + (Number(n) - 1)),
          { headers: { "Content-Type": asset.type } },
        );
      if (delayMs && p.startsWith("/assets/") && await asset.exists())
        return new Response(asset, { headers: { "Cache-Control": "public, max-age=31536000, immutable" } });
      return (await asset.exists()) ? new Response(asset) : json({}, { status: 404 });
    },
  });
}
