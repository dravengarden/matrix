import { decodeExtensionAsk, decodePullAsk, array, record, Refusal } from "../crates/service/contract.generated.ts";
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
    ["inventory", "page", "detail", "pulls", "review", "unavailable"].includes(raw["type"]) ? raw : new Refusal();
}

export async function extensionRead(service: Service, { session, query, what, signal }: Question, pulls: boolean): Promise<Response> {
  const invalid = () => Response.json({ type: "unavailable", code: "invalid_request" });
  const inventory = what === "extensions";
  const discovery = query.get("discovery") === "true";
  const review = query.get("review") === "true";
  const pull = review || discovery;
  const allowed = new Set(fields);
  if (pull) {
    if (!pulls || (review && discovery) || (discovery && !["true", "false"].includes(query.get("currentRepository") ?? ""))) return invalid();
    for (const key of review ? ["review","repository","repositoryId","revision"] :
      ["discovery","relation","state","currentRepository","account"]) allowed.add(key);
  }
  if ((inventory && query.size > 0) ||
      [...query.keys()].some((key) => !allowed.has(key) || query.getAll(key).length !== 1)) return invalid();
  const ask = pull ? decodePullAsk({
    session, resource: readQuery(query),
    ...(review ? {review: {
      ...(query.has("repositoryId") ? { repository_id:query.get("repositoryId") } : {}),
      ...(query.has("revision") ? {revision:query.get("revision")} : {}),
      ...(query.has("repository") ? {repository:query.get("repository")} : {}),
    }} : { discovery: {
      relation:query.get("relation") ?? "author", state:query.get("state") ?? "open",
      current:query.get("currentRepository") === "true",
      ...(query.has("account") ? {account:query.get("account")} : {}),
    }}),
  }) : decodeExtensionAsk({ session, ...(inventory ? {} : { resource: readQuery(query) }) });
  if (ask instanceof Refusal) return invalid();
  signal.throwIfAborted();
  const read = await service.read(pull ? "/v1/pulls" : "/v1/extensions", ask, response);
  if (!pulls && read.tag === "ok" && record(read.value) && array(read.value["extensions"])) {
    const extensions = read.value["extensions"].map((ext) =>
      record(ext) && array(ext["views"]) ? { ...ext, views: ext["views"].map((view) =>
        record(view) ? {...view, review:null, discovery:false} : view) } : ext);
    signal.throwIfAborted();
    return Response.json({...read.value, extensions}, { headers: { "cache-control": "no-store" } });
  }
  signal.throwIfAborted();
  return Response.json(read.tag === "ok" ? read.value : { type: "unavailable", code: "machine_unavailable" },
    { headers: { "cache-control": "no-store" } });
}
