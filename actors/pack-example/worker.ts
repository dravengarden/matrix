/// <reference lib="dom" />
import { decodeCommand, decodeState, Refusal } from "./contract.generated";
import { step } from "./rules";

function record(value: unknown): value is Readonly<Record<string, unknown>> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

async function handle(request: Request): Promise<Response> {
  const path = new URL(request.url).pathname;
  if (path === "/healthz") return new Response("ok");
  if (request.method !== "POST" || path !== "/transition")
    return new Response(null, { status: 400 });
  const raw: unknown = await request.json();
  if (record(raw) && record(raw["snapshot"])) {
    const snapshot = raw["snapshot"];
    const state = snapshot["state"] === null ? null : decodeState(snapshot["state"]);
    const input = decodeCommand(raw["input"]);
    if (!(state instanceof Refusal) && !(input instanceof Refusal)) {
      const next = step(state);
      if (!(next instanceof Refusal)) {
        return Response.json({
          actorId: snapshot["actorId"],
          expectedVersion: snapshot["version"],
          opId: raw["op_id"],
          state: next,
          events: [input.nowMs],
          objects: [],
          messages: [],
          wakes: [],
          effects: [],
          resources: [],
          reservations: [],
        });
      }
    }
  }
  return new Response(null, { status: 422 });
}

const worker: { readonly fetch: typeof handle } = { fetch: handle };
export default worker;
