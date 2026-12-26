/// <reference lib="dom" />
import { decodeCommand, Refusal } from "./contract.generated.ts";
import { view } from "./rules.ts";
import { parse } from "./json.ts";

function record(input: unknown): input is Readonly<Record<string, unknown>> {
  return typeof input === "object" && input !== null && !Array.isArray(input);
}

async function handle(request: Request): Promise<Response> {
  const path = new URL(request.url).pathname;
  if (path === "/healthz" && request.method === "GET") return new Response("ok");
  const offline = path === "/transition";
  if (request.method !== "POST" || (!offline && path !== "/view"))
    return new Response(null, { status: 400 });
  const refuse = () => new Response(null, { status: 422 });
  const bytes = await request.arrayBuffer();
  if (bytes.byteLength > 1048576) return new Response(null, { status: 413 });
  let raw: unknown;
  try {
    raw = parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes), false);
  } catch {
    return refuse();
  }
  if (!record(raw)) return refuse();
  const command = decodeCommand(offline ? raw["input"] : raw);
  if (command instanceof Refusal) return refuse();
  const answer = view(command);
  if (answer instanceof Refusal) return refuse();
  const body = JSON.stringify(answer);
  if (new TextEncoder().encode(body).length > 1048576) return refuse();
  if (!offline) return new Response(body, { headers: { "content-type": "application/json" } });
  // Offline Pack gate only. No state, no outgoing work.
  const snapshot = raw["snapshot"];
  if (!record(snapshot) || snapshot["state"] !== null) return refuse();
  return Response.json({
    actorId: snapshot["actorId"],
    expectedVersion: snapshot["version"],
    opId: raw["op_id"],
    events: [answer],
    objects: [],
    messages: [],
    wakes: [],
    effects: [],
    resources: [],
    reservations: [],
  });
}
const worker: { readonly fetch: typeof handle } = { fetch: handle };
export default worker;
