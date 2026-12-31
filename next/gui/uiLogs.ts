// Same projection as src/ui_logs/read.rs. The adapter has no Vela store.
// Keep only catalogued labels for the lifetime of this signed-in dataset.
import { array, record } from "../crates/service/contract.generated.ts";
import { descriptions } from "./uiCodes.ts";

interface Anomaly {
  ts_ms: number;
  code: string;
  summary: string;
  domain: string;
  level: string;
  surface: string;
  build: string;
  trace_id?: string;
}

function project(event: unknown, surface: string, build: string, now: number): Anomaly | undefined {
  if (!record(event) || event["context_only"] === true) return;
  const fields = event["fields"];
  if (record(fields) && (fields["breadcrumb"] === true || fields["context_only"] === true)) return;
  let code = event["code"];
  if (code === "transcript.scroll.viewport_restore" && record(fields)) {
    if (fields["timed_out"] === true) code = "transcript.viewport_restore.timeout";
    else if (fields["offset_fallback"] === true) code = "transcript.viewport_restore.offset_fallback";
  }
  if (typeof code !== "string" || !Object.hasOwn(descriptions, code)) return;
  const level = event["level"];
  if (level !== "error" && level !== "warning" && level !== "critical" &&
      !code.includes(".anomaly.") && !code.startsWith("transcript.viewport_restore.")) return;
  const at = event["ts_ms"], trace = event["trace_id"];
  if (typeof at !== "number" || !Number.isSafeInteger(at)) return;
  return {
    ts_ms: Math.max(now - 7 * 86400000, Math.min(at, now + 300000)),
    level: level === "critical" || level === "error" ? level : "warning",
    domain: code.slice(0, code.indexOf(".")), code, summary: descriptions[code] ?? code, surface, build,
    ...(typeof trace === "string" && /^[a-f0-9]{32}$/.test(trace) ? { trace_id: trace } : {}),
  };
}

export class UiLogs {
  readonly #items = new Map<string, Anomaly>();
  #limited = false;
  #accepted = 0;

  async submit(req: Request, owner: unknown, dataset: unknown): Promise<Response> {
    const status = (status: number) => new Response(null, { status });
    const bound = req.headers.get("x-cowboy-dataset");
    if (bound !== null && bound !== dataset) return status(409);
    if (req.headers.has("content-encoding") ||
        !/^(application\/json|text\/plain)(;|$)/.test(req.headers.get("content-type") ?? "")) return status(415);
    const body = await req.arrayBuffer();
    if (body.byteLength > 65536) return status(413);
    const batch: unknown = await new Response(body).json().catch(() => undefined);
    if (!record(batch)) return status(400);
    if (typeof owner !== "string" || (batch["principal"] !== undefined && batch["principal"] !== owner)) return status(403);
    const events = batch["events"], id = batch["batch_id"] ?? crypto.randomUUID();
    if (!array(events) || !events.length || events.length > 64 || typeof id !== "string" ||
        !/^[a-zA-Z0-9_.:-]{1,128}$/.test(id)) return status(400);
    const surface = batch["surface"], build = batch["build"];
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", body)).join(".");
    events.forEach((item, index) => {
      const row = project(item, surface === "desktop" || surface === "mobile" || surface === "tablet" ? surface : "other",
        typeof build === "string" && /^[a-zA-Z0-9_.:+-]{1,128}$/.test(build) ? build : "unknown", Date.now());
      if (row) this.#items.set(id + ":" + digest + ":" + index, row);
    });
    for (const key of this.#items.keys()) {
      if (this.#items.size <= 1024) break;
      this.#limited = true;
      this.#items.delete(key);
    }
    this.#accepted++;
    return status(204);
  }

  report(from: number, to: number, query: URLSearchParams): {
    health: {accepted:number; refused:number; errors:number; dropped:number};
    coverage: {oldest_record_ms:number|null; retention_limited:boolean; truncated:boolean; issues:string[]};
    items: Anomaly[]; omitted:number;
    rollups:{domain:string; code:string; level:string; latest_ms:number; count:number}[];
  } {
    const all = [...this.#items.values()].sort((a,b) => b.ts_ms - a.ts_ms);
    const rows = all.filter(row => row.ts_ms >= from && row.ts_ms <= to);
    const counts = new Map<string, {domain:string; code:string; level:string; latest_ms:number; count:number}>();
    for (const {domain,code,level,ts_ms} of rows) {
      const key = code + ":" + level;
      const count = counts.get(key);
      if (count) count.count++;
      else counts.set(key, { domain, code, level, latest_ms:ts_ms, count:1 });
    }
    const filtered = rows.filter(row => (["domain","level","surface","build","code","trace_id"] as const)
      .every(k => !query.has(k) || query.get(k)?.split(",").includes(row[k] ?? "")) &&
      row.code.startsWith(query.get("code_prefix") ?? ""));
    const limit = Number(query.get("limit") ?? 50);
    return {
      health: { accepted: this.#accepted, refused: 0, errors: 0, dropped: 0 },
      coverage: { oldest_record_ms: all.at(-1)?.ts_ms ?? null, retention_limited: true,
        truncated: this.#limited, issues: ["仅包括本页本次登录期间记录的界面异常。"] },
      items: filtered.slice(0, limit), omitted: Math.max(0, filtered.length - limit),
      rollups: [...counts.values()].sort((a,b) => b.count-a.count || b.latest_ms-a.latest_ms),
    };
  }
}
