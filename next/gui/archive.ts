// R11 serves the original envelopes. A hop is always read through its
// descendant, even when the parent also appears in the archive list.
import { array, record } from "../crates/service/contract.generated.ts";
import type { Call } from "./service.ts";
import type { Json } from "./wire.ts";

const valid = (id: unknown): id is string =>
  typeof id === "string" && !id.startsWith("n-") && /^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/.test(id);
const position = (v: unknown): v is number =>
  typeof v === "number" && Number.isSafeInteger(v) && v >= 0;

function cursor(url: URL, name: string) {
  const value = url.searchParams.get(name);
  if (value === null) return undefined;
  if (
    !/^\d+$/.test(value) ||
    !position(Number(value)) ||
    url.searchParams.getAll(name).length !== 1
  )
    throw new Error("Invalid cursor");
  return Number(value);
}

async function page(
  call: Call,
  path: string,
  signal: AbortSignal,
  owner: string | undefined,
  before: number | undefined,
) {
  const reply = await call(path, { signal });
  if (!reply.ok) throw new Error("Missing part");
  const raw: unknown = await reply.json();
  if (
    !record(raw) ||
    !array(raw["events"]) ||
    !position(raw["first"]) ||
    !position(raw["last"]) ||
    raw["last"] < raw["first"]
  )
    throw new Error("Invalid page");
  const first = raw["first"],
    last = raw["last"];
  const events: Json[] = [];
  let from = before ?? last + 1;
  for (let i = raw["events"].length - 1; i >= 0; i--) {
    const event = raw["events"][i];
    if (
      !record(event) ||
      !position(event["seq"]) ||
      event["seq"] >= from ||
      event["seq"] < first ||
      event["seq"] > last
    )
      throw new Error("Invalid sequence");
    if (owner === undefined) {
      if (
        !record(event["update"]) ||
        !position(event["ts_ms"]) ||
        event["session_id"] !== undefined
      )
        throw new Error("Invalid helper row");
    } else if (event["session_id"] !== owner) throw new Error("Wrong conversation");
    from = event["seq"];
    events.push(event);
  }
  if (events.length === 0 && from > first && (last !== 0 || owner === undefined))
    throw new Error("Missing rows");
  return { events: events.reverse(), from, reached: events.length === 0 || from === first, last };
}

export class Archive {
  readonly #rows = new Map<string, Json>();
  readonly #omitted = new Map<string, string>();
  readonly #notice: (message: string) => void;
  constructor(notice: (message: string) => void = () => undefined) {
    this.#notice = notice;
  }
  async load(call: Call): Promise<void> {
    this.#rows.clear();
    this.#omitted.clear();
    const signal = AbortSignal.timeout(3500);
    let path = "/v1/archive";
    let digest: unknown;
    try {
      for (;;) {
        const reply = await call(path, { signal });
        if (!reply.ok) throw new Error("Unavailable");
        const result: unknown = await reply.json();
        if (!record(result) || !array(result["sessions"])) throw new Error("Invalid list");
        if (path === "/v1/archive") {
          digest = result["digest"];
          if (array(result["left_out"]))
            for (const row of result["left_out"]) {
              if (record(row) && valid(row["id"]) && typeof row["reason"] === "string")
                this.#omitted.set(row["id"], row["reason"]);
            }
        } else if (digest !== result["digest"]) throw new Error("Archive changed");
        for (const row of result["sessions"]) {
          if (!record(row) || !valid(row["id"]) || this.#rows.has(row["id"]))
            throw new Error("Invalid archive row");
          this.#rows.set(row["id"], row);
        }
        const next = result["next"];
        if (next === undefined) return;
        const tail = result["sessions"].at(-1);
        if (!valid(next) || !record(tail) || tail["id"] !== next || signal.aborted)
          throw new Error("Invalid continuation");
        path = "/v1/archive?after=" + encodeURIComponent(next);
      }
    } catch {
      this.#rows.clear();
      this.#notice(
        "The archive list is unavailable. Only device copies of earlier sessions can be shown.",
      );
    }
  }
  rows(saved: readonly Json[]): Json[] {
    const all = new Map<string, Json>();
    for (const row of saved) if (valid(row["id"])) all.set(row["id"], row);
    for (const [id, row] of this.#rows) all.set(id, row);
    return [...all].map(([id, row]) => {
      const reason = this.#omitted.get(id);
      const source = this.#rows.has(id)
        ? "Archive"
        : reason === undefined
          ? "Device copy"
          : "Device copy · " + reason;
      return {
        ...row,
        status: "exited",
        title:
          source +
          " · " +
          (typeof row["title"] === "string" && row["title"] !== "" ? row["title"] : id),
        history_unavailable: source + " · read only",
      };
    });
  }
  async read(req: Request, call: Call): Promise<Response> {
    const url = new URL(req.url);
    const unavailable = (part: string) => {
      const message = "The archive cannot provide this " + part + ".";
      if (!req.signal.aborted) this.#notice(message);
      return new Response(message, { status: 404 });
    };
    const absent = () => new Response("Unavailable in the archive.", { status: 404 });
    if (req.method !== "GET") return absent();
    let part = "conversation";
    try {
      const attachment = /^\/api\/artifacts\/([a-fA-F0-9]{64}\.(?:png|jpg|webp|gif|avif))$/.exec(
        url.pathname,
      );
      if (attachment !== null) {
        part = "attachment";
        const response = await call("/v1/archive/attachments/" + String(attachment[1]), {
          signal: req.signal,
        });
        return response.ok ? response : unavailable(part);
      }
      if (url.pathname.startsWith("/api/artifacts/")) return unavailable("attachment");
      const match =
        /^\/api\/(?:history\/([^/]+)|sessions\/([^/]+)\/(bootstrap|lineage|lineage\/([^/]+)\/history|subagents\/([^/]+)\/transcript))$/.exec(
          url.pathname,
        );
      if (match === null) return absent();
      const id = decodeURIComponent(match[1] ?? match[2] ?? "");
      const child = match[5],
        hop = match[4];
      if (child !== undefined) part = "helper conversation";
      else if (match[3]?.startsWith("lineage") === true) part = "earlier part of the conversation";
      if (!this.#rows.has(id)) return valid(id) ? unavailable(part) : absent();
      const path = "/v1/archive/" + encodeURIComponent(id);
      const signal = AbortSignal.any([req.signal, AbortSignal.timeout(15000)]);
      const before = cursor(url, "before_seq");
      if (child !== undefined) {
        const after = cursor(url, "after_seq");
        if (before !== undefined && after !== undefined) return absent();
        const base = path + "?child=" + encodeURIComponent(decodeURIComponent(child));
        const read = (limit?: number) =>
          page(
            call,
            base + (limit === undefined ? "" : "&before=" + String(limit)),
            signal,
            undefined,
            limit,
          );
        let current = await read(before);
        if (current.events.length === 0) return unavailable(part);
        if (after === undefined)
          return Response.json({
            events: current.events,
            more_before: !current.reached,
            more_after: false,
          });
        // The GUI may resume from a cached prefix. R11 pages backwards only.
        // Return the closest following page, never skip to the last one.
        let following: Json | undefined;
        while (!current.reached && current.from > after + 1) {
          const older = await read(current.from);
          if (!older.events.some((e) => Number(e["seq"]) > after)) break;
          following = current.events[0];
          current = older;
        }
        const events = current.events.filter((e) => Number(e["seq"]) > after);
        // The GUI asks again from one before a coalesced message. Include
        // the following row if the page would only repeat that message.
        if (following !== undefined && events.at(-1)?.["seq"] === after + 1) events.push(following);
        return Response.json({
          events,
          more_after: Number(events.at(-1)?.["seq"]) < current.last,
          more_before: false,
        });
      }
      let owner = id;
      let edge: number | undefined;
      if (match[3] === "lineage" || hop !== undefined) {
        const response = await call(path + "/about", { signal });
        if (!response.ok) return unavailable(part);
        const about: unknown = await response.json();
        if (!record(about) || !record(about["lineage"]) || !array(about["hops"]))
          return unavailable(part);
        const lineage = about["lineage"];
        if (lineage["session_id"] !== id || !array(lineage["hops"])) return unavailable(part);
        if (hop === undefined) {
          const copied = about["hops"];
          const hops = lineage["hops"].map((row) => {
            if (record(row) && copied.includes(row["session_id"])) return row;
            this.#notice("An earlier part of this conversation is missing from the archive.");
            return record(row) ? { ...row, history_state: "unavailable" } : row;
          });
          return Response.json({ ...lineage, hops });
        }
        owner = decodeURIComponent(hop);
        const metadata = lineage["hops"].find((row) => record(row) && row["session_id"] === owner);
        if (
          !valid(owner) ||
          !about["hops"].includes(owner) ||
          !record(metadata) ||
          !position(metadata["edge_version"])
        )
          return unavailable(part);
        edge = metadata["edge_version"];
        if (edge !== cursor(url, "edge_version"))
          return Response.json({ edge_version: edge }, { status: 409 });
      }
      const history = match[1] !== undefined || hop !== undefined;
      if (history && (before === undefined || before === 0)) return absent();
      const query = new URLSearchParams();
      if (hop !== undefined) query.set("hop", owner);
      if (history) query.set("before", String(before));
      const { events, reached, from } = await page(
        call,
        path + (history ? "?" + query.toString() : ""),
        signal,
        owner,
        history ? before : undefined,
      );
      if (history)
        return Response.json({
          events,
          reached_start: reached,
          next_before_seq: reached ? null : from,
          ...(hop === undefined ? {} : { session_id: owner, edge_version: edge, is_sealed: true }),
        });
      return Response.json({
        messages: [{ type: "snapshot", session_id: id, events, reached_start: reached }],
      });
    } catch {
      return unavailable(part);
    }
  }
}
