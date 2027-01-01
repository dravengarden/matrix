import { nonEmpty } from "./truth.ts";
// Same projection as src/ui_logs/read.rs. This history is of the page and the service;
// Vela gets only the code and the count of a report (timings.ts).
// Forward only catalogued anomalies. An older service keeps page-local reports.
import { decodeUiBatch, decodeUiHistory, Refusal } from "../crates/service/account/contract.generated.ts";
import type { Call } from "./service.ts";
import { array, record } from "../crates/service/contract.generated.ts";
import { descriptions } from "./uiCodes.ts";

const path = "/v1/settings/ui-history";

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
  /** Names of the anomalies that are new here. */
  readonly #told: ((code: string, level: string) => void) | undefined;
  constructor(told?: (code: string, level: string) => void) { this.#told = told; }
  readonly #items = new Map<string, Anomaly>();
  #limited = false;
  #shared = false;
  async history(call: Call, signal: AbortSignal): Promise<UiLogs> {
    const answer = await call(path, { signal, cache:"no-store", redirect:"error" });
    if (!answer.ok) throw new Error("无法读取界面异常记录。");
    const history = decodeUiHistory(await answer.json());
    if (history instanceof Refusal) throw new Error("无法读取界面异常记录。");
    const result = new UiLogs();
    result.#shared = true;
    result.#accepted = this.#accepted;
    result.#limited = history.truncated;
    for (const { digest, surface, build, item } of history.items) {
      const code = item.code.replaceAll("_dot_", ".");
      const row = project({ ...item, code }, surface, build, Date.now());
      if (row == null) throw new Error("无法识别界面异常记录。");
      result.#items.set(digest + ":" + item.index, row);
    }
    return result;
  }

  #accepted = 0;

  async submit(req: Request, owner: unknown, dataset: unknown, save?: Call): Promise<Response> {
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
    if (!array(events) || events.length === 0 || events.length > 64 || typeof id !== "string" ||
        !/^[a-zA-Z0-9_.:-]{1,128}$/.test(id)) return status(400);
    const surface = batch["surface"], build = batch["build"];
    const digest = Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", body)),
      byte => byte.toString(16).padStart(2, "0")).join("");
    const screen = surface === "desktop" || surface === "mobile" || surface === "tablet" ? surface : "other";
    const version = typeof build === "string" && /^[a-zA-Z0-9_.:+-]{1,128}$/.test(build) ? build : "unknown";
    const items = events.flatMap((item, index) => {
      const row = project(item, screen, version, Date.now());
      if (row == null) return [];
      if (!this.#items.has(digest + ":" + index)) this.#told?.(row.code, row.level);
      this.#items.set(digest + ":" + index, row);
      const {ts_ms, level, code, trace_id} = row;
      return [{index, ts_ms, level, code:code.replaceAll(".", "_dot_"), ...((trace_id != null && trace_id !== "") ? {trace_id} : {})}];
    });
    for (const key of this.#items.keys()) {
      if (this.#items.size <= 1024) break;
      this.#limited = true;
      this.#items.delete(key);
    }
    if (save != null && items.length > 0) {
      const packet = decodeUiBatch({digest, surface:screen, build:version, items});
      if (packet instanceof Refusal) return status(400);
      const written = await save(path, {method:"POST", cache:"no-store", redirect:"error",
        headers:{"content-type":"application/json"}, body:JSON.stringify(packet), signal:AbortSignal.timeout(5000)});
      if (written.status !== 204) return status(written.ok ? 503 : written.status);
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
      if (count != null) count.count++;
      else counts.set(key, { domain, code, level, latest_ms:ts_ms, count:1 });
    }
    const filtered = rows.filter(row => ((["domain","level","surface","build","code","trace_id"] as const)
      .every(k => !query.has(k) || query.get(k)?.split(",").includes(row[k] ?? "") === true)) &&
      row.code.startsWith(query.get("code_prefix") ?? ""));
    const limit = Number(query.get("limit") ?? 50);
    return {
      health: { accepted: this.#accepted, refused: 0, errors: 0, dropped: 0 },
      coverage: { oldest_record_ms: all.at(-1)?.ts_ms ?? null, retention_limited: true,
        truncated: this.#limited, issues: [this.#shared ? "最多保留最近七天的 1024 条界面异常。" : "仅包括本页本次登录期间记录的界面异常。"] },
      items: filtered.slice(0, limit), omitted: Math.max(0, filtered.length - limit),
      rollups: [...counts.values()].sort((a,b) => nonEmpty(b.count-a.count) ?? b.latest_ms-a.latest_ms),
    };
  }
}
