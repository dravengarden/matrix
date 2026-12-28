import { decodeExtensionAsk, record, Refusal } from "../crates/service/contract.generated.ts";
import type { Question } from "./checkout.ts";
import type { Service } from "./service.ts";

const fields = new Set(["pluginId", "pluginVersion", "generationDigest", "remote", "view", "item", "filter", "page"]);

function readQuery(query: URLSearchParams): object {
  const val = (key: string) => query.get(key) ?? undefined;
  return {
    plugin: val("pluginId"), version: val("pluginVersion"), digest: val("generationDigest"),
    remote: val("remote"), view: val("view"), page: Number(val("page") ?? "1"),
    ...(query.has("item") ? { item: val("item") } : {}),
    ...(query.has("filter") ? { filter: val("filter") } : {}),
  };
}

// The Machine returns the existing extension protocol. Its closed response
// is checked at the service and decoded by the page's extension reader.
function response(raw: unknown): object | Refusal {
  return record(raw) && typeof raw["type"] === "string" &&
    ["inventory", "page", "detail", "unavailable"].includes(raw["type"]) ? raw : new Refusal();
}

export async function extensionRead(service: Service, { session, query, what, signal }: Question): Promise<Response> {
  const invalid = () => Response.json({ type: "unavailable", code: "invalid_request" });
  const inventory = what === "extensions";
  if ((inventory && query.size > 0) ||
      [...query.keys()].some((key) => !fields.has(key) || query.getAll(key).length !== 1)) return invalid();
  const ask = decodeExtensionAsk({ session, ...(inventory ? {} : { resource: readQuery(query) }) });
  if (ask instanceof Refusal) return invalid();
  signal.throwIfAborted();
  const read = await service.read("/v1/extensions", ask, response);
  signal.throwIfAborted();
  return Response.json(read.tag === "ok" ? read.value : { type: "unavailable", code: "machine_unavailable" },
    { headers: { "cache-control": "no-store" } });
}
