import { array, record, decodeChildLookup, decodeChildRead, decodeChildPage, fromService, Refusal } from "../crates/service/contract.generated.ts";
import { strictJson } from "../contract/strict-json.ts";
import { activity } from "./activity.ts";
import type { Call } from "./service.ts";
import type { Json } from "./wire.ts";

export function childPath(path: string): "GET" | "POST" | undefined {
  if (/^\/api\/sessions\/n-[^/]+\/subagents\/lookup$/.test(path)) return "POST";
  if (/^\/api\/sessions\/n-[^/]+\/subagents\/[^/]+\/transcript$/.test(path)) return "GET";
  return undefined;
}

type Target = { position: number; worker: string; sequence: number };
type Outcome = "done" | "failed" | "stopped";
export type Finished = Target & { child: string; title: string; status: Outcome; changed: number };

/** What the worker reported as the end of a child, in the words of the page.
 *  An end without an outcome is not one. */
function outcome(update: Json): Outcome | undefined {
  const { state, stopReason: reason, error } = update;
  if (state === "done" || state === "failed") return state;
  if (state === "killed" || state === "cancelled" || state === "stopped") return "stopped";
  if (state !== "idle") return undefined;
  if (reason === "cancelled") return "stopped";
  if (reason === "end_turn") return typeof error === "string" && error !== "" ? "failed" : "done";
  return typeof reason === "string" && ["error", "refusal", "max_tokens", "max_turn_requests"].includes(reason) ? "failed" : undefined;
}

export class Children {
  readonly #seen = new Map<string, Target & { session: string; child: string; title: string; status: Outcome | undefined; changed: number | undefined }>();
  readonly #call: Call;
  constructor(call: Call) {
    this.#call = call;
  }
  /** `changed` is the time of the report. A live frame has none. */
  remember(session: string, update: Json, target: Target & { changed?: number }): void {
    const child = update["sessionId"];
    if (typeof child !== "string" || update["sessionUpdate"] !== "cowboy_subagent") return;
    const key = JSON.stringify([session, child]);
    const known = this.#seen.get(key);
    if (known !== undefined && known.position === target.position) known.changed ??= target.changed;
    if ((known?.position ?? 0) >= target.position) return;
    if (this.#seen.size >= 2048) {
      const oldest = this.#seen.keys().next();
      if (oldest.done !== true) this.#seen.delete(oldest.value);
    }
    this.#seen.set(key, { session, worker: target.worker, sequence: target.sequence, position: target.position,
      child, title: typeof update["title"] === "string" ? update["title"] : "", status: outcome(update), changed: target.changed });
  }
  /** The newest children that ended, with the time the service recorded. Each
   *  end is looked up once. A failed lookup leaves the page as it was. */
  async finished(session: string, signal: AbortSignal): Promise<Finished[]> {
    const ended = () => [...this.#seen.values()].filter((one) => one.session === session && one.status !== undefined)
      .sort((a, b) => b.position - a.position).slice(0, 32);
    const ids = ended().filter((one) => one.changed === undefined).map((one) => one.child);
    if (ids.length > 0) await this.#lookup(session, ids, signal).catch(() => undefined);
    return ended().flatMap(({ status, changed, ...one }) =>
      status === undefined || changed === undefined ? [] : [{ ...one, status, changed }]);
  }
  async #lookup(session: string, ids: readonly string[], signal: AbortSignal): Promise<void> {
    await this.read(new Request(`https://page.invalid/api/sessions/${encodeURIComponent(session)}/subagents/lookup`, {
      method: "POST", body: JSON.stringify({ ids }), signal,
    }));
  }
  // Activity positions are local to a worker. Never merge by title or by
  // transcript position, which can belong to a different worker generation.
  assignments(session: string, worker: string): ReadonlySet<number> {
    const positions = new Set<number>();
    for (const target of this.#seen.values()) {
      if (target.session === session && target.worker === worker) positions.add(target.sequence);
    }
    return positions;
  }
  async stop(session: string, child: unknown): Promise<void> {
    if (typeof child !== "string") throw new Error("Missing child");
    const target = this.#seen.get(JSON.stringify([session, child]));
    if (target == null) throw new Error("No observed assignment");
    await activity(this.#call).stop({
      session, operation: crypto.randomUUID(), worker: target.worker, position: target.sequence, slot: 0,
    });
  }
  async read(req: Request): Promise<Response> {
    const url = new URL(req.url);
    const [, , , session, , child] = url.pathname.split("/").map(decodeURIComponent);
    if (session === undefined || child === undefined) return new Response(null, { status: 400 });
    const lookup = req.method === "POST";
    const input = lookup ? strictJson(await req.text(), 65536, 4) : undefined;
    const ids = record(input) && array(input["ids"]) ? input["ids"] : [];
    const after = url.searchParams.get("after_seq");
    const before = url.searchParams.get("before_seq");
    if (after !== null && before !== null) return new Response(null, { status: 400 });
    const query = lookup ? decodeChildLookup({ session, ids }) : decodeChildRead({
      session, child,
      ...(after === null ? {} : { after: Math.floor(Number(after) / 2) }),
      ...(before === null ? {} : { before: Math.ceil(Number(before) / 2) }),
    });
    if (query instanceof Refusal) return new Response(null, { status: 400 });
    const response = await this.#call(lookup ? "/v1/children/lookup" : "/v1/children/read", {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(query), signal: req.signal,
    });
    if (!response.ok) return response;
    const raw: unknown = await response.json();
    const page = fromService(() => decodeChildPage(raw));
    if (page instanceof Refusal) return new Response(null, { status: 502 });
    const items = new Map<string, Json>();
    const events: Json[] = [];
    for (const row of page.events) {
      const u = strictJson(row.data, 2 ** 22, 64);
      if (!record(u)) throw new Error("Invalid observation");
      const id = u["sessionId"];
      if (lookup && typeof id === "string" && ids.includes(id) && u["sessionUpdate"] === "cowboy_subagent") {
        this.remember(session, u, row);
        items.set(id, { id, status: "found", anchor_seq: row.position, update: { ...u, observedSeq: row.position } });
      } else if (!lookup && u["childSessionId"] === child && u["sessionUpdate"] === "cowboy_subagent_event" && record(u["update"])) {
        // Reserve the preceding number for a worker-reported gap.
        const seq = row.position * 2;
        if (!Number.isSafeInteger(seq)) throw new Error("Invalid observation position");
        if (typeof u["dropped"] === "number" && u["dropped"] > 0 && seq - 1 > Number(after))
          events.push({ seq: seq - 1, ts_ms: row.changed, update: { sessionUpdate: "cowboy_observation_gap", dropped: u["dropped"] } });
        events.push({ seq, ts_ms: row.changed, update: u["update"] });
      } else throw new Error("Wrong observation");
    }
    return Response.json(lookup
      ? { items: ids.map((id) => (typeof id === "string" ? items.get(id) : undefined) ?? { id, status: "not_found" }) }
      : { schema: 1, events, more_before: after === null && page.more, more_after: after !== null && page.more });
  }
}
