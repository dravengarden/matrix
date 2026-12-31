import { readObject } from "./inspect.ts";
// Local fixture. The GUI build is served unchanged, commands go to the service's
// own in-memory fixture (cargo run -p service --features test-fixture -- --fake-person codex),
// and a scripted worker writes the frames that the real service would have stored.
import {
  decodeResponse,
  record,
  Refusal,
  type T_Entry,
} from "../../crates/service/contract.generated.ts";

const [dist, service] = process.argv.slice(2);
if (dist === undefined || service === undefined) throw new Error("usage: serve.ts DIST SERVICE");

interface Row {
  readonly position: number;
  readonly frame: string;
  readonly prompt?: string;
}
const streams = new Map<string, Row[]>();
const ends = new Set<() => void>();
const watchers = new Set<(session: string) => void>();
const encoder = new TextEncoder();
const rows = (session: string): Row[] => {
  const found = streams.get(session) ?? [];
  streams.set(session, found);
  return found;
};
function put(session: string, event: unknown, prompt?: string): void {
  const all = rows(session);
  const position = (all.at(-1)?.position ?? 0) + 1;
  const frame = JSON.stringify({
    type: "runtime",
    frame: { type: "worker_event", session_id: session, worker_epoch: "worker-1", runtime_seq: position, event },
  });
  all.push({ position, frame, ...(prompt === undefined ? {} : { prompt }) });
  for (const notify of watchers) notify(session);
}
const update = (session: string, value: unknown, prompt?: string): void =>
  put(session, { event: "update", update: value, cmid: null }, prompt);

async function forward(body: string): Promise<Response> {
  const reply = await fetch(`http://${service ?? ""}/v1/commands`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body,
  });
  return new Response(await reply.text(), {
    status: reply.status,
    headers: { "content-type": "application/json" },
  });
}
async function items(session: string): Promise<readonly T_Entry[]> {
  const reply = decodeResponse(await (await forward(JSON.stringify({ tag: "history", session }))).json());
  return !(reply instanceof Refusal) && reply.tag === "record" ? reply.items : [];
}

const answer =
  "Yes. The check ran after your approval.\n\n```sh\nbun test sum.test.ts\n```\n\n| Test | Result |\n| --- | --- |\n| adds two numbers | passed |\n| keeps zero | passed |\n\nThis text arrived **piece by piece** while the page was open.";

// Plays the worker for the prompt at the head of the queue.
const running = new Set<string>();
async function work(session: string): Promise<void> {
  if (running.has(session)) return;
  running.add(session);
  const asked = new Set<string>();
  try {
    for (;;) {
      const all = await items(session);
      const open = all.find((item) => item.state.tag === "waiting" && item.state.reason.tag === "approval");
      if (open === undefined || open.state.tag !== "waiting" || open.state.reason.tag !== "approval") break;
      const { request, options } = open.state.reason;
      if (!asked.has(request)) {
        asked.add(request);
        put(session, { event: "turn_started", turn_id: open.prompt, command_id: open.prompt });
        update(session, { sessionUpdate: "user_message_chunk", content: { type: "text", text: open.text } }, open.prompt);
        await Bun.sleep(400);
        const command = { command: "bun test sum.test.ts", cwd: "/work" };
        const call = { toolCallId: `check-${open.prompt}`, title: command.command, kind: "execute", rawInput: command };
        update(session, { sessionUpdate: "tool_call", status: "pending", ...call });
        put(session, {
          event: "permission_request",
          request_id: request,
          tool_call: call,
          options: options.map((id) => ({
            optionId: id,
            name: id === "allow" ? "Allow once" : "Reject",
            kind: id === "allow" ? "allow_once" : "reject_once",
          })),
        });
      }
      const state = await decision(session, open.prompt);
      const allowed = state === "delivered";
      put(session, { event: "permission_resolved", request_id: request, option_id: allowed ? "allow" : "deny" });
      update(session, {
        sessionUpdate: "tool_call_update",
        toolCallId: `check-${open.prompt}`,
        status: allowed ? "completed" : "failed",
        rawOutput: { formatted_output: allowed ? "2 pass\n0 fail\n" : "rejected", exit_code: allowed ? 0 : 1 },
      });
      if (allowed)
        for (const part of answer.match(/[\s\S]{1,12}/g) ?? []) {
          update(session, {
            sessionUpdate: "agent_message_chunk",
            messageId: `reply-${open.prompt}`,
            content: { type: "text", text: part },
          });
          await Bun.sleep(60);
        }
      put(session, { event: "turn_ended", turn_id: open.prompt, stop_reason: allowed ? "EndTurn" : "Cancelled" });
    }
  } finally {
    running.delete(session);
  }
}
async function decision(session: string, prompt: string): Promise<string> {
  for (;;) {
    const state = (await items(session)).find((item) => item.prompt === prompt)?.state.tag ?? "kept";
    if (state !== "waiting") return state;
    await Bun.sleep(100);
  }
}

async function transcript(raw: unknown): Promise<Response> {
  if (!record(raw) || typeof raw["session"] !== "string") return Response.json({}, { status: 422 });
  const all = rows(raw["session"]);
  const { after, before } = raw;
  const range =
    typeof after === "number"
      ? all.filter((row) => row.position > after).slice(0, 128)
      : all.filter((row) => typeof before !== "number" || row.position < before).slice(-128);
  return Response.json({ events: range, first: all[0]?.position ?? 0, last: all.at(-1)?.position ?? 0 });
}

function watch(): Response {
  let stop = (): void => undefined;
  const body = new ReadableStream<Uint8Array>({
    start(controller): void {
      const line = (value: unknown): void => controller.enqueue(encoder.encode(JSON.stringify(value) + "\n"));
      const notify = (session: string): void => line({ session });
      const beat = setInterval(() => line({}), 10_000);
      watchers.add(notify);
      const end = (): void => { stop(); controller.close(); };
      ends.add(end);
      line({});
      stop = (): void => {
        watchers.delete(notify);
        ends.delete(end);
        clearInterval(beat);
      };
    },
    cancel: () => stop(),
  });
  return new Response(body, { headers: { "content-type": "application/x-ndjson" } });
}

async function command(request: Request): Promise<Response> {
  const body = await request.text();
  console.log(body);
  const reply = await forward(body);
  const asked: unknown = readObject(body);
  if (reply.ok && record(asked) && asked["tag"] === "prompt" && typeof asked["session"] === "string") {
    const session = asked["session"];
    setTimeout(() => void work(session).catch(error => globalThis.reportError(error)), 100);
  }
  return reply;
}

// The old server, as far as the GUI needs it for one conversation.
const oldId = "sess-old00001";
const oldRow = { id: oldId, provider: "claude", machine_id: "local", cwd: "/work", workspace_name: "work", title: "Session of the old Matrix", status: "running", origin: "web", created_at_ms: 1_798_200_000_000 };
const oldEvents: unknown[] = [];
const oldSockets = new Set<Bun.ServerWebSocket<undefined>>();
let oldAway = false;
let newAway = false;
const say = (message: unknown): void => {
  for (const socket of oldSockets) socket.send(JSON.stringify(message));
};
const oldEvent = (value: Readonly<Record<string, unknown>>): void => {
  const envelope = { session_id: oldId, seq: oldEvents.length + 1, ...value };
  oldEvents.push(envelope);
  say({ type: "event", envelope });
};
const oldText = (sessionUpdate: string, content: string, cmid?: string): void =>
  oldEvent({ kind: "update", ...(cmid === undefined ? {} : { cmid }), update: { sessionUpdate, content: { type: "text", text: content } } });
oldText("user_message_chunk", "Which side is this?", "c-old");
oldText("agent_message_chunk", "This conversation lives on the **old** server.");
oldEvent({ kind: "turn_end", stop_reason: "EndTurn" });
let oldVersion = 1;
const oldQueue = (confirmed: readonly string[]): unknown => ({ type: "sync_patch", state: `queue:${oldId}`, version: ++oldVersion, value: { queue: [], drafts: [] }, confirmed });
const oldSocket = {
  open(socket: Bun.ServerWebSocket<undefined>): void {
    oldSockets.add(socket);
    for (const message of [
      { type: "sessions", sessions: [oldRow] },
      { type: "machines", revision: 1, machines: [], resync: true },
      ...(["title", "order", "workspace-order", "folders"] as const).map((state) => ({
        type: "sync_patch", state, version: 1, confirmed: [], resync: true,
        value: state === "title" ? {} : state === "folders" ? { folders: [], placement: {} } : [],
      })),
      { type: "bootstrap_complete" },
    ]) socket.send(JSON.stringify(message));
  },
  message(_socket: Bun.ServerWebSocket<undefined>, raw: string | Buffer): void {
    console.log(`OLD ${raw.toString()}`);
    const asked: unknown = JSON.parse(raw.toString());
    if (!record(asked) || asked["type"] !== "submit" || typeof asked["text"] !== "string" || typeof asked["cmid"] !== "string") return;
    oldText("user_message_chunk", asked["text"], asked["cmid"]);
    say(oldQueue([asked["cmid"]]));
    oldText("agent_message_chunk", "Answered by the old server.");
    oldEvent({ kind: "turn_end", stop_reason: "EndTurn" });
  },
  close(socket: Bun.ServerWebSocket<undefined>): void {
    oldSockets.delete(socket);
  },
};
const oldAnswers: Readonly<Record<string, unknown>> = {
  "/api/auth/status": { registration: { enabled: false, mode: "disabled", accepts_registration: false }, me: { account: "owner", user_id: "owner", role: "owner", auth_enabled: false } },
  "/api/auth/me": { account: "owner", user_id: "owner", role: "owner", auth_enabled: false },
  "/api/sync/dataset": { schema: "dravengarden.cowboy.product-sync-dataset/v1", dataset_id: `dataset-${"0".repeat(64)}`, user_id: "owner", database_version: 2, outbox_contract: "atomic-delta-v1" },
  "/api/plugins": { providers: [], authentications: [], authentication_executors: [], platform: { hosts: [] } },
};
function oldApi(path: string): Response {
  if (path.includes("n-")) console.log(`WRONG SIDE ${path}`);
  if (path === `/api/sessions/${oldId}/bootstrap`)
    return Response.json({ messages: [{ type: "snapshot", session_id: oldId, events: oldEvents, reached_start: true }, oldQueue([]), { type: "session_updated", session: oldRow }] });
  const known = oldAnswers[path];
  return known === undefined ? Response.json({}, { status: 404 }) : Response.json(known);
}
const gone = (): Response => new Response(null, { status: 502 });

const built = await Bun.build({ entrypoints: [import.meta.dir + "/../install.ts"], target: "browser", format: "iife" });
const adapter = await built.outputs[0]?.text();
if (adapter === undefined) throw new Error("adapter build");
const page = (await Bun.file(dist + "/index.html").text()).replace("<head>", `<head><script src="/adapter.js" data-old="${process.env["OLD"] ?? "off"}"></script>`);

const session = "n-recorded";
await forward(JSON.stringify({ tag: "create", operation: "create", session, provider: "codex" }));
for (const [index, line] of (await Bun.file(import.meta.dir + "/recorded.jsonl").text()).trim().split("\n").entries())
  rows(session).push({ position: index + 1, frame: line, ...(line.includes("user_message_chunk") ? { prompt: "first" } : {}) });

const server = Bun.serve({
  hostname: "127.0.0.1",
  port: Number(process.env["PORT"] ?? 0),
  idleTimeout: 60,
  websocket: oldSocket,
  async fetch(request, self): Promise<Response | undefined> {
    const { pathname } = new URL(request.url);
    if (pathname === "/fixture/away") {
      const which = await request.text();
      oldAway = which === "old";
      newAway = which === "new";
      if (oldAway) for (const socket of oldSockets) socket.close();
      if (newAway) for (const end of ends) end();
      return new Response("ok");
    }
    if (oldAway && (pathname === "/ws" || pathname.startsWith("/api/"))) return gone();
    if (newAway && pathname.startsWith("/v1/")) return gone();
    if (pathname === "/ws") return self.upgrade(request, { headers: { "sec-websocket-protocol": "cowboy-sync-v1" } }) ? undefined : gone();
    if (pathname.startsWith("/api/")) return oldApi(pathname);
    if (pathname === "/v1/commands") return await command(request);
    if (pathname === "/v1/transcript") return await transcript(await request.json());
    if (pathname === "/v1/watch") return watch();
    if (pathname === "/adapter.js") return new Response(adapter, { headers: { "content-type": "text/javascript" } });
    if (pathname === "/version") return new Response("probe");
    const file = Bun.file(dist + pathname);
    if (pathname !== "/" && pathname !== "/sw.js" && (await file.exists())) return new Response(file);
    return pathname.includes(".") ? new Response(null, { status: 404 }) : new Response(page, { headers: { "content-type": "text/html" } });
  },
});
console.log(server.url.href);
