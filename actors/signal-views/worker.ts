/// <reference lib="dom" />
import { decodeCommand, Refusal } from "./contract.generated";
import { view } from "./rules";

function record(value: unknown): value is Readonly<Record<string, unknown>> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

async function handle(request: Request): Promise<Response> {
  const path = new URL(request.url).pathname;
  if (path === "/healthz" && request.method === "GET") return new Response("ok");
  if (request.method !== "POST" || (path !== "/view" && path !== "/transition"))
    return new Response(null, { status: 400 });
  const body = await request.arrayBuffer();
  if (body.byteLength > 1048576) return new Response(null, { status: 413 });
  const refuse = () => new Response(null, { status: 422 });
  let raw: unknown;
  try {
    raw = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(body));
  } catch {
    return refuse();
  }
  const replay = path === "/transition";
  const input = decodeCommand(replay && record(raw) ? raw["input"] : raw);
  if (input instanceof Refusal) return refuse();
  if (replay && input.facts.length !== 0) return refuse();
  const answer = view(input);
  if (answer instanceof Refusal) return refuse();
  const encoded = JSON.stringify(answer);
  if (new TextEncoder().encode(encoded).length > 1048576) return refuse();
  if (!replay) return new Response(encoded, { headers: { "content-type": "application/json" } });
  // Replay only the empty fixture. No measured value can enter an actor event.
  if (!record(raw) || !record(raw["snapshot"]) || raw["snapshot"]["state"] !== null)
    return refuse();
  return Response.json({
    actorId: raw["snapshot"]["actorId"],
    expectedVersion: raw["snapshot"]["version"],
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
