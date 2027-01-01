/**
 * The new service as far as its page needs it, inside the page: loaded before
 * the client adapter (`next/gui/install.ts`), so everything the adapter lets
 * out arrives here and is noted. Nothing in this file knows which functions
 * the page shows.
 */
import type { NewServiceBoot, NewServiceControls } from "./contract";

type Json = Record<string, unknown>;
interface Item {
  readonly prompt: string;
  text: string;
  state: Json;
  moved?: boolean;
  steers?: Json[];
}
interface Conversation {
  summary: Json & { session: string };
  items: Item[];
  drafts: Map<string, string>;
  events: Json[];
}

const page = globalThis as typeof globalThis & {
  matrixNewServiceBoot?: NewServiceBoot;
  matrixNewService?: NewServiceControls;
};
const boot = page.matrixNewServiceBoot ?? {};
const START = Date.UTC(2026, 11, 3, 6, 0, 0);
const requests: string[] = [];
const commands: Json[] = [];
const watchers = new Set<(session: string) => void>();
const ends = new Set<() => void>();
const conversations = new Map<string, Conversation>();
let lose: string | undefined;
// The adapter reloads the document on expiry. Keep the fake service
// signed out until the test explicitly signs back in.
let signedOut = boot.signedOut === true || sessionStorage.getItem("visual-expired") === "yes";

const MODES = [
  { value: "read-only", name: "Read-only" },
  { value: "workspace-write", name: "Workspace access" },
  { value: "agent", name: "Auto review" },
  { value: "agent-full-access", name: "Full access", default: true },
];
const EFFORTS = ["low", "medium", "high"];
const SCOPES: Record<string, string> = { codex: "personal", antigravity: "research" };
const options = (): Json[] => [
  {
    id: "model",
    name: "Model",
    type: "select",
    currentValue: "astra",
    options: [
      { value: "astra", name: "Astra" },
      { value: "luna", name: "Luna" },
    ],
  },
  {
    id: "effort",
    name: "Effort",
    type: "select",
    currentValue: "high",
    options: EFFORTS.map((value) => ({ value, name: value })),
  },
];

function put(row: Conversation, event: Json, prompt?: string): void {
  const position = row.events.length + 1;
  row.events.push({
    position,
    ...(prompt === undefined ? {} : { prompt }),
    frame: JSON.stringify({
      type: "runtime",
      frame: {
        type: "worker_event",
        session_id: row.summary.session,
        worker_epoch: "worker-1",
        runtime_seq: position,
        event,
      },
    }),
  });
  row.summary["last"] = position;
}
const say = (row: Conversation, update: Json, prompt?: string): void =>
  put(row, { event: "update", update, cmid: null }, prompt);

function add(session: string, title: string, provider: string, turns: number): Conversation {
  const row: Conversation = {
    summary: {
      session,
      provider,
      title,
      project: "demo",
      created_ms: START - conversations.size * 3_600_000,
      changed_ms: START,
      last: 0,
      activity: "idle",
      approvals: 0,
      questions: 0,
      queued: 0,
      context: { used: 54_000, size: 258_000 },
      start: { tag: "ready" },
      options: options(),
      ...(boot.accounts ? { login_scope: SCOPES[provider] } : {}),
    },
    items: [],
    drafts: new Map(),
    events: [],
  };
  conversations.set(session, row);
  for (let turn = 1; turn <= turns; turn += 1) {
    const prompt = `p-${session}-${turn}`;
    const text = `Step ${turn}: check the next part of the change.`;
    row.items.push({ prompt, text, state: { tag: "delivered", reply: "Done." } });
    put(row, { event: "turn_started", turn_id: prompt, command_id: prompt });
    say(row, { sessionUpdate: "user_message_chunk", content: { type: "text", text } }, prompt);
    say(row, {
      sessionUpdate: "agent_message_chunk",
      messageId: `reply-${turn}`,
      content: {
        type: "text",
        text: `Step ${turn} is done. Each check ran on the exact commit that will be released.`,
      },
    });
    put(row, { event: "turn_ended", turn_id: prompt, stop_reason: "EndTurn" });
  }
  return row;
}

const first = add("n-first", "Check the release", "codex", 5);
add("n-second", "Write the release notes", "codex", 1);
add("n-third", "Compare two themes", "antigravity", 1);
if (boot.running === true) {
  const prompt = "p-running";
  const text = "Then compare the two reports.";
  first.items.push({ prompt, text, state: { tag: "running" } });
  put(first, { event: "turn_started", turn_id: prompt, command_id: prompt });
  say(first, { sessionUpdate: "user_message_chunk", content: { type: "text", text } }, prompt);
  first.summary["activity"] = "busy";
  if (boot.offers === true) first.summary["steer"] = { prompt };
}
for (let index = 1; index <= (boot.queued ?? 0); index += 1)
  first.items.push({
    prompt: `q-${index}`,
    text: `Waiting prompt ${index}`,
    state: { tag: "waiting", reason: { tag: "queued" } },
  });

if (boot.waking !== undefined) {
  first.items.push({
    prompt: "p-waking",
    text: "Continue with the release.",
    state: { tag: "waiting", reason: { tag: "queued" } },
  });
  first.summary["start"] =
    boot.waking === "starting"
      ? { tag: "starting", attempt_id: "a-2", reason: "Waiting for worker readiness." }
      : { tag: "refused", reason: "The worker could not start." };
}
/** Stored readings: a five-hour and a weekly window of each account. */
function settings(name: string): Response {
  const reset = Math.floor(Date.now() / 1000) + 7_200;
  const old = boot.quotaOld === true;
  const google = old ? Date.now() - 28 * 3.6e6 : Date.now();
  if (name === "usage")
    return Response.json({
      usage: [
        {
          label: "personal",
          quota: {
            read_ms: Date.now(),
            short: { used: 38, reset },
            week: { used: 61, reset: reset + 200_000 },
          },
        },
        {
          label: "research",
          quota: {
            read_ms: google,
            limits: [
              {
                id: "gemini-5h",
                name: "Gemini Models",
                used: 12,
                reset: old ? reset - 90_000 : reset,
                minutes: 300,
              },
              { id: "gemini-w", name: "Gemini Models", used: 44, reset, minutes: 10_080 },
            ],
          },
          refresh: {
            last_ms: Date.now() - 60_000,
            next_ms: Date.now() + 240_000,
            busy: false,
            ...(old ? { failed: "no_reading" } : {}),
          },
        },
      ],
    });
  if (name !== "providers") return Response.json({}, { status: 404 });
  const row = {
    primary: true,
    signed_in: true,
    generation: 1,
    holds: [],
    pending: false,
    can_login: false,
    can_logout: false,
    uncertain: false,
  };
  return Response.json({
    providers: [
      { ...row, label: "personal", provider: "codex" },
      { ...row, label: "research", provider: "antigravity" },
    ].filter(({ label }) => !boot.accounts?.gone?.includes(label)),
  });
}

const waiting = ({ state }: Item): boolean =>
  state["tag"] === "waiting" && (state["reason"] as Json)["tag"] === "queued";
const order = (row: Conversation): string[] => row.items.filter(waiting).map((i) => i.prompt);
function summary(row: Conversation): Json {
  row.summary["queued"] = order(row).length;
  if (boot.offers) row.summary["drafts"] = row.drafts.size;
  return row.summary;
}
const record = (row: Conversation): Json => ({
  tag: "record",
  summary: summary(row),
  items: row.items,
  queue: { prompts: order(row) },
});
const problem = (field: string, rule: string): Response =>
  Response.json({ tag: "error", field, rule: `not accepted: ${rule}`, value: "" }, { status: 409 });

function edit(row: Conversation, body: Json): Response | undefined {
  const target = row.items.find((item) => item.prompt === body["prompt"]);
  if (body["tag"] === "reorder") {
    const next = body["prompts"] as string[];
    if (JSON.stringify(order(row)) !== JSON.stringify(body["expected"]))
      return problem("prompt", "queue changed");
    const sorted = next.map((id) => row.items.find((item) => item.prompt === id));
    row.items = [
      ...row.items.filter((item) => !waiting(item)),
      ...sorted.filter((item) => item !== undefined),
    ];
    return undefined;
  }
  if (target === undefined || !waiting(target))
    return problem("prompt", "prompt already dispatched");
  if (body["tag"] === "replace") target.text = String(body["text"]);
  else {
    // join/view.rs distinguishes withdrawal from a retained, recoverable prompt.
    target.moved = false;
    target.state = { tag: "kept", reason: "Removed from the queue by a person." };
  }
  return undefined;
}

function command(body: Json): Response {
  if (body["tag"] === "list")
    return Response.json({ tag: "listing", sessions: [...conversations.values()].map(summary) });
  if (body["tag"] === "create")
    add(String(body["session"]), "New session", String(body["provider"]), 0);
  const row = conversations.get(String(body["session"]));
  if (row === undefined) return problem("session", "expected an existing session");
  const { operation } = body;
  const session = row.summary.session;
  const accepted = { tag: "accepted", session, operation };
  switch (body["tag"]) {
    case "history":
      return Response.json(record(row));
    case "drafts":
      return Response.json({
        tag: "drafts",
        session,
        items: [...row.drafts].map(([id, text]) => ({ id, revision: 1, text })),
      });
    case "save_draft":
      row.drafts.set(String(operation), String(body["text"]));
      for (const notify of watchers) notify(session);
      return Response.json({ ...accepted, tag: "stored" });
    case "lookup":
      return Response.json({ tag: "lookup_result", operation, record: record(row) });
    case "set_option":
      for (const option of row.summary["options"] as Json[])
        if (option["id"] === body["option"]) option["currentValue"] = body["value"];
      return Response.json({ ...accepted, tag: "stored" });
    case "rename":
      row.summary["title"] = body["title"];
      return Response.json({ ...accepted, tag: "stored" });
    case "prompt":
      row.items.push({
        prompt: String(operation),
        text: String(body["text"]),
        state: { tag: "waiting", reason: { tag: "queued" } },
      });
      break;
    case "withdraw":
    case "replace":
    case "reorder": {
      const refused = edit(row, body);
      if (refused !== undefined) return refused;
      break;
    }
    default:
      break;
  }
  setTimeout(() => {
    for (const notify of watchers) notify(session);
  }, 0);
  return Response.json(accepted);
}

function watch(signal: AbortSignal | null | undefined): Response {
  const encoder = new TextEncoder();
  let stop = (): void => undefined;
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      const line = (value: Json): void =>
        controller.enqueue(encoder.encode(`${JSON.stringify(value)}\n`));
      const notify = (session: string): void => line({ session });
      watchers.add(notify);
      const end = (): void => controller.close();
      ends.add(end);
      stop = () => {
        watchers.delete(notify);
        ends.delete(end);
      };
      signal?.addEventListener("abort", () => {
        stop();
        controller.error(signal.reason);
      });
      line({});
    },
    cancel: () => stop(),
  });
  return new Response(body, { headers: { "content-type": "application/x-ndjson" } });
}

async function serve(path: string, init: RequestInit | undefined): Promise<Response> {
  const body = (
    typeof init?.body === "string" && init.body !== "" ? JSON.parse(init.body) : {}
  ) as Json;
  if (path === "/auth/sign-out") {
    signedOut = true;
    return new Response(null, { status: 204 });
  }
  if (signedOut) return Response.json({}, { status: 401 });
  if (path === "/v1/commands" && body["tag"] === "list" && boot.silent === true)
    return new Promise(() => undefined);
  if (path === "/v1/me") return Response.json({ person: "demo", expires_ms: Date.now() + 3.6e6 });
  if (path === "/v1/settings/security")
    return Response.json({ sessions: [{ current: true, expires_ms: Date.now() + 3.6e6 }] });
  if (
    path === "/v1/session-tools" &&
    boot.offers &&
    body["session"] === "n-first" &&
    !body["change"]
  )
    return Response.json({ session: body["session"], provider: "codex", base: 0, revision: 0 });
  if (path === "/v1/projects")
    return Response.json({
      accounts: [
        { machine: "studio", provider: "codex", scope: "personal", access_modes: MODES },
        { machine: "studio", provider: "antigravity", scope: "research" },
      ].filter(({ scope }) => !boot.accounts?.gone?.includes(scope)),
      ...(boot.accounts?.names ? { display_names: { accounts: boot.accounts.names } } : {}),
      projects: ["demo", "website"].map((name) => ({ machine: "studio", name })),
      ...(boot.quota === true
        ? {
            settings_quota: true,
            settings_limits: true,
            settings_usage: true,
            settings_providers: true,
          }
        : {}),
      ...(boot.offers === true
        ? {
            session_options: true,
            uploads: true,
            rename: true,
            drafts: true,
            queue_control: true,
            session_tools: true,
            settings_agents: true,
            agent_catalog: {
              enabled: true,
              open: 2,
              policies: [{ provider: "codex", revision: 0 }],
            },
          }
        : {}),
    });
  if (path === "/v1/watch") return watch(init?.signal);
  if (path === "/v1/transcript") {
    const all = conversations.get(String(body["session"]))?.events ?? [];
    const { after, before } = body as { after?: number; before?: number };
    const range = all
      .filter(({ position }) => Number(position) > (after ?? 0))
      .filter(({ position }) => Number(position) < (before ?? Number.POSITIVE_INFINITY));
    return Response.json({
      events: after === undefined ? range.slice(-128) : range.slice(0, 128),
      first: all.length === 0 ? 0 : 1,
      last: all.length,
    });
  }
  if (boot.quota === true && path.startsWith("/v1/settings/"))
    return settings(path.slice("/v1/settings/".length));
  if (path !== "/v1/commands") return Response.json({}, { status: 404 });
  const answer = command(body);
  if (body["tag"] !== lose) return answer;
  lose = undefined;
  return new Response(null, { status: 502 });
}

const READS = new Set(["list", "history", "lookup", "drafts"]);
const network = globalThis.fetch.bind(globalThis);
globalThis.fetch = async (input, init) => {
  const request = input instanceof Request ? input : undefined;
  const url = new URL(request?.url ?? String(input), location.href);
  const api = url.pathname.startsWith("/api/");
  if (url.origin !== location.origin || !(api || /^\/(v1|auth)\//.test(url.pathname)))
    return network(input, init);
  let named = `${init?.method ?? request?.method ?? "GET"} ${url.pathname}`;
  if (url.pathname === "/v1/commands") {
    const body = JSON.parse(String(init?.body)) as Json;
    named += ` ${String(body["tag"])}`;
    if (!READS.has(String(body["tag"]))) commands.push(body);
  }
  if (
    url.pathname === "/v1/session-tools" &&
    typeof init?.body === "string" &&
    JSON.parse(init.body).change
  )
    named += " change";
  requests.push(named);
  if (api) return new Response(null, { status: 502 });
  return arrive(url.pathname, await serve(url.pathname, init));
};
/** The answer as a slow line or a slow service brings it. */
async function arrive(path: string, answer: Response): Promise<Response> {
  await new Promise((resolve) => setTimeout(resolve, boot.late?.[path] ?? 0));
  return answer;
}
globalThis.WebSocket = new Proxy(globalThis.WebSocket, {
  construct(_target, [url]: [string]): object {
    requests.push(`SOCKET ${new URL(url, location.href).pathname}`);
    throw new Error("The page of the new service opens no socket.");
  },
});

page.matrixNewService = {
  requests: () => requests,
  commands: () => commands,
  signOut: () => {
    sessionStorage.setItem("visual-expired", "yes");
    signedOut = true;
    for (const end of ends) end();
  },
  loseNext: (tag) => {
    lose = tag;
  },
  dispatch: (prompt) => {
    const target = first.items.find((item) => item.prompt === prompt);
    if (!target || !waiting(target)) throw new Error("No waiting prompt to take");
    const previous = first.items.find((item) => item.state["tag"] === "running");
    if (previous) {
      previous.state = { tag: "delivered", reply: "Done." };
      put(first, { event: "turn_ended", turn_id: previous.prompt, stop_reason: "EndTurn" });
    }
    target.state = { tag: "running" };
    put(first, { event: "turn_started", turn_id: prompt, command_id: prompt });
    say(
      first,
      { sessionUpdate: "user_message_chunk", content: { type: "text", text: target.text } },
      prompt,
    );
    first.summary["steer"] = { prompt };
  },
};
