import { decodePersonStop, Refusal } from "../crates/service/contract.generated.ts";
import type { Call } from "./service.ts";

export function stopPath(path: string): boolean {
  return /^\/api\/sessions\/n-[^/]+\/calls\/c-[^/]+\/cancel$/.test(path);
}

export async function stopCall(call: Call, path: string, signal: AbortSignal): Promise<Response> {
  const parts = path.split("/");
  const query = decodePersonStop({ session: parts[3], call: parts[5], operation: "stop-" + crypto.randomUUID() });
  if (query instanceof Refusal) return new Response(null, { status: 400 });
  return call("/v1/calls/stop", {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(query), signal,
  });
}
