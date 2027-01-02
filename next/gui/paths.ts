import { isTruthy } from "./truth.ts";
import { pageRequest } from "./pages.ts";
import { taskMethod } from "./tasks.ts";
import { dismissPath, dismissInput } from "./callVisibility.ts";
import { stopPath } from "./callStop.ts";
import { approvalInput, approvalPath } from "./callAsks.ts";
import { childPath } from "./children.ts";
// Present GUI HTTP families at b509b09c71. Every descendant inherits its
// family's policy. Only two exact conversation reads, the file names, the
// checkout reads, project check starts and call reads have translations.
import { linkedIds } from "./linked.ts";
import { callRead } from "./called.ts";
import { checkoutRead } from "./checkout.ts";
import { array, record } from "../crates/service/contract.generated.ts";
import { strictJson } from "../contract/strict-json.ts";

const legacy = new Set([
  "admin",
  "admission",
  "agent-tools",
  "agents",
  "artifacts",
  "auth",
  "automations",
  "browser-index",
  "browsers",
  "cards",
  "code",
  "cowboy-integration",
  "doc-translation",
  "drafts",
  "evals",
  "experiments",
  "folders",
  "logs",
  "machines",
  "metrics",
  "notifications",
  "observability",
  "pinned-docs",
  "plugins",
  "policy-profiles",
  "preferences",
  "project-placements",
  "project-policies",
  "provider-accounts",
  "providers",
  "review-recognizers",
  "session-maintenance",
  "superagent",
  "supply",
  "sync",
  "telemetry",
  "trash",
  "upgrades",
  "usage",
  "web-push",
  "workspaces",
]);
type Kind = "old" | "purge" | "session" | "read" | "files" | "info" | "fork" | "lineage" | "inherited" | "create" | "unknown";
export function classify(path: string): Kind {
  if (path === "/api/sessions" || path === "/api/execution-sessions") return "create";
  if (path === "/api/trash/purge-plan") return "purge";
  if (/^\/api\/(history\/[^/]+|sessions\/[^/]+\/bootstrap)$/.test(path)) return "read";
  if (/^\/api\/sessions\/[^/]+\/files$/.test(path)) return "files";
  if (/^\/api\/sessions\/[^/]+\/info$/.test(path)) return "info";
  if (/^\/api\/sessions\/[^/]+\/(fork|duplicate)$/.test(path)) return "fork";
  if (/^\/api\/sessions\/[^/]+\/lineage$/.test(path)) return "lineage";
  if (/^\/api\/sessions\/n-[^/]+\/lineage\/n-[^/]+\/history$/.test(path)) return "inherited";
  if (/^\/api\/(code\/)?(sessions|history)\//.test(path)) return "session";
  return legacy.has(path.split("/")[2] ?? "") ? "old" : "unknown";
}

const namesSession = /(^|[_-])sessions?([_-]?ids?)?$|sessionIds?$/i;
const mentions = (text: string): boolean => /^n-[^\s/]+$/.test(text);
function encoded(text: string): boolean {
  for (let i = 0; i < 4; i++) {
    if (mentions(text)) return true;
    if (!/%[\da-f]{2}/i.test(text)) return false;
    try {
      text = decodeURIComponent(text);
    } catch {
      return mentions(text);
    }
  }
  return mentions(text);
}

// Account for IDs used as keys too (for example placement and title maps).
// Text is opaque on known routes. A new, unknown shape is conservative.
export function namesNew(value: unknown, unknownPath = false, key = ""): boolean {
  if (typeof value === "string") {
    if (
      !unknownPath &&
      /^(body|text|content|message|title|initial_prompt|prompt|description)$/.test(key)
    )
      return false;
    return encoded(value);
  }
  if (array(value)) return value.some((item) => namesNew(item, unknownPath, key));
  return (
    record(value) &&
    Object.entries(value).some(([k, v]) => encoded(k) || namesNew(v, unknownPath, k))
  );
}

export function sessionRefs(value: unknown, key = ""): string[] {
  if (typeof value === "string") return namesSession.test(key) ? [value] : [];
  if (array(value)) return value.flatMap((v) => sessionRefs(v, key));
  if (!record(value)) return [];
  return Object.entries(value).flatMap(([k, v]) => sessionRefs(v, k));
}

async function payload(req: Request, supplied?: string): Promise<unknown> {
  if (req.body === null) return null;
  const type = req.headers.get("content-type") ?? "";
  if (/^(multipart\/form-data|application\/x-www-form-urlencoded)/i.test(type))
    return [...(await req.formData()).entries()];
  const text = supplied ?? await req.text();
  if (text === "") return null;
  if (type.includes("json") || /^\s*[[{]/.test(text)) return strictJson(text, 16_777_216, 64);
  return text;
}

export type Destination = "old" | "new" | "create" | "refused";
export async function inspect(req: Request, allowLinks = false, supplied?: string): Promise<Destination> {
  try {
    const url = new URL(req.url);
    const parts = url.pathname.split("/").map(decodeURIComponent);
    if (parts.some((p) => /[\\/?#%]/.test(p))) return "refused";
    const path = parts.join("/");
    if (/^\/api\/sessions\/n-[A-Za-z0-9_.:-]+\/hibernate$/.test(path))
      return req.method === "POST" && url.search === "" && req.body === null ? "new" : "refused";
    if (/^\/api\/sessions\/n-[\w.:-]+\/draft-copies\/[\w.:-]+$/.test(path))
      return req.method === "DELETE" && url.search === "" ? "new" : "refused";
    // The answer names the asking session and goes to this page's own route.
    if (path === "/api/extension-requests")
      return ["GET", "POST"].includes(req.method) && url.search === "" ? "old" : "refused";
    if (dismissPath(path))
      return req.method === "POST" && url.search === "" && ((await dismissInput(req)) != null) ? "new" : "refused";
    if (approvalPath(path))
      return req.method === "POST" && url.search === "" && ((await approvalInput(req)) != null) ? "new" : "refused";
    if (stopPath(path))
      return req.method === "POST" && url.search === "" && req.body === null ? "new" : "refused";
    if ((pageRequest(path, url.searchParams)) != null) return req.method === "GET" ? "new" : "refused";
    const task = taskMethod(path);
    if ((task != null && task !== "")) return req.method === task && url.search === "" ? "new" : "refused";
    const child = childPath(path);
    if (child !== undefined) return child === req.method ? "new" : "refused";
    if (req.method === "POST" && checkoutRead(path)?.what === "checks" && url.search === "") return "new";
    if (checkoutRead(path) !== undefined || callRead(path) !== undefined)
      return req.method === "GET" ? "new" : "refused";
    const kind = classify(path);
    const query = [...url.searchParams.entries()];
    if (kind === "files" && parts[3]?.startsWith("n-") === true)
      return req.method === "GET" &&
        query
          .map(([k]) => k)
          .sort()
          .join() === "limit,q"
        ? "new"
        : "refused";
    if (/^\/api\/sessions\/n-[^/]+\/sidebar-detach$/.test(path))
      return req.method === "POST" && query.length === 0 ? "new" : "refused";
    if (/^\/api\/sessions\/n-[^/]+\/reload$/.test(path)) {
      if (req.method === "PUT" && url.search === "") return "new";
      if (req.method === "POST" && query.length === 2 && url.searchParams.get("upgrade_provider") === "true" &&
        isTruthy(url.searchParams.get("expected_generation_digest"))) return "new";
      if (req.method === "GET" && query.length === 0) return "new";
      if (req.method === "POST" && (query.length === 0 || url.search === "?confirm_active_turn=true")) return "new";
      return "refused";
    }
    if (/^\/api\/sessions\/n-[^/]+\/(delivery-options|delivery\/[^/]+)$/.test(path))
      return req.method === "GET" && query.length === 0 ? "new" : "refused";
    if (/^\/api\/sessions\/n-[^/]+\/delivery-policy$/.test(path))
      return req.method === "PUT" && query.length === 0 ? "new" : "refused";
    if (/^\/api\/sessions\/n-[^/]+\/config-revert$/.test(path))
      return req.method === "GET" && query.length === 0 ? "new" : "refused";
    if (/^\/api\/sessions\/n-[^/]+\/(config-revert\/restore|queue\/[^/]+\/wrap-up)$/.test(path))
      return req.method === "POST" && query.length === 0 ? "new" : "refused";
    if (/^\/api\/sessions\/n-[^/]+\/prompt$/.test(path))
      return req.method === "POST" && query.length === 0 ? "new" : "refused";
    if (/^\/api\/sessions\/n-[A-Za-z0-9_.:-]+\/duplicate\/options$/.test(path))
      return req.method === "POST" && url.search === "" ? "new" : "refused";
    if (kind === "fork" && parts[3]?.startsWith("n-") === true)
      return req.method === "POST" && query.length === 0 ? "new" : "refused";
    if (kind === "inherited")
      return req.method === "GET" && /^\d{1,15}$/.test(url.searchParams.get("before_seq") ?? "")
        ? "new"
        : "refused";
    if ((kind === "info" || kind === "lineage") && parts[3]?.startsWith("n-") === true)
      return req.method === "GET" && query.length === 0 ? "new" : "refused";
    if (kind === "read" && parts[3]?.startsWith("n-") === true) {
      const allowed = parts[2] === "history" ? "before_seq" : "since_seq";
      if (
        req.method !== "GET" ||
        new Set(query.map(([k]) => k)).size !== query.length ||
        namesNew(query, true) ||
        query.some(([k, v]) =>
          k === "v" && parts[2] === "history"
            ? false
            : k !== allowed || !/^\d+$/.test(v) || !Number.isSafeInteger(Number(v)),
        )
      )
        return "refused";
      return "new";
    }
    const file = path.startsWith("/api/code/sessions/") && parts[4] === "file";
    if (
      parts.some(encoded) ||
      query.some(([k, v]) => encoded(k) || (!(file && k === "path") && encoded(v)))
    )
      return "refused";
    const body = await payload(req, supplied);
    // One plan never deletes on both sides.
    if (kind === "purge" && req.method === "POST" && query.length === 0 && record(body)) {
      const sessions = body["sessions"];
      const refs = array(sessions) ? sessions.map((it) => (record(it) ? it["id"] : undefined)) : [];
      if (refs.length > 0 && refs.every((id) => typeof id === "string" && id.startsWith("n-")))
        return "new";
    }
    if (allowLinks && kind === "create" && req.method === "POST" && record(body)) {
      const { context_sources, ...rest } = body;
      if (linkedIds(context_sources) && !namesNew(rest)) return "create";
    }
    if (namesNew(body, kind === "unknown")) return "refused";
    if (kind === "create" && req.method === "POST") return "create";
    return "old";
  } catch {
    return "refused";
  }
}
