// Pass only the legacy Drafts protocol, bound to the same person as the
// in-memory editor. Never forward credentials supplied by a document.
import { array, record } from "../crates/service/contract.generated.ts";
import type { Call } from "./service.ts";
import { CHANGED, draftConfirmed, learnDrafts } from "./trash.ts";
import type { Json } from "./wire.ts";

function parsed(text: string | undefined): unknown {
  try {
    return JSON.parse(text ?? "");
  } catch {
    return undefined;
  }
}

export function sessionDraftRequest(url: URL, method: string):
  { action: "trash" | "restore"; id: string; session?: string } | undefined {
  if (url.search !== "" || method !== "POST") return;
  const path = url.pathname.replace(/%3a/gi, ":");
  const trash = /^\/api\/sessions\/(n-[\w.:-]+)\/drafts\/([\w.:-]+)\/trash$/.exec(path);
  if ((trash?.[1] != null && trash?.[1] !== "") && (trash[2] != null && trash[2] !== "")) return { action: "trash", session: trash[1], id: trash[2] };
  const restore = /^\/api\/drafts\/([\w-]+)\/restore-to-session$/.exec(path);
  if ((restore?.[1] != null && restore?.[1] !== "")) return { action: "restore", id: restore[1] };
  return undefined;
}

export class Library {
  #binding = "";
  #dataset = "";
  #version = 0;
  #active = false;
  #reading = false;
  #dirty = false;
  readonly #call: Call;

  constructor(call: Call) {
    this.#call = call;
  }

  async bind(person: string, dataset: unknown): Promise<void> {
    if (typeof dataset !== "string") throw new Error("Missing dataset");
    const bytes = new TextEncoder().encode("matrix.gui.off:" + person);
    const hash = await crypto.subtle.digest("SHA-256", bytes);
    this.#binding = Array.from(new Uint8Array(hash), (b) => b.toString(16).padStart(2, "0")).join("");
    this.#dataset = dataset;
  }

  async request(req: Request, offers: unknown, changed?: (session: string) => void): Promise<Response> {
    if (!record(offers) || offers["draft_library"] !== true)
      return new Response(null, { status: 503 });
    if (this.#binding === "" || req.headers.get("x-cowboy-dataset") !== this.#dataset)
      return new Response(null, { status: 428 });
    const url = new URL(req.url);
    const move = sessionDraftRequest(url, req.method);
    if (move != null) {
      const body = parsed(await req.text());
      if (!record(body) || offers["drafts"] !== true) return new Response(null, { status: 409 });
      const session = move.session ?? body["session_id"];
      if (typeof session !== "string" || !/^n-[\w.:-]+$/.test(session))
        return new Response(null, { status: 409 });
      this.#active = true;
      const result = await this.#call("/v1/drafts/library/session/change", {
        headers: { "matrix-library": this.#binding, "content-type": "application/json" },
        method: "POST",
        signal: req.signal,
        body: JSON.stringify({ ...body, ...move }),
      });
      // Older services refuse all scheduled moves. New ones return 410 after admission.
      // A conflict does not establish that the scheduled send was stopped.
      if (move.action === "trash" && record(body["expected_schedule"]) && result.status === 409) {
        return Response.json({
          error: "Could not move this draft to Trash. It may still send at its scheduled time.",
        }, { status: 409 });
      }
      if (result.ok) changed?.(session);
      return result;
    }
    const path = url.pathname.slice("/api/drafts".length);
    const read = req.method === "GET" && /^(?:\/[a-zA-Z0-9_-]{1,128}(?:\/history\/(?:index|[0-9]+))?)?$/.test(path);
    const change = req.method === "POST" && (path === "/mutations" || path === "/purge");
    if (url.search !== "" || (!read && !change)) return new Response(null, { status: 404 });
    const sent = change ? await req.text() : undefined;
    if (path === "/purge" && offers["delete_permanently"] !== true && offers["empty_trash"] !== true)
      return Response.json({ error: "Deleting permanently is switched off here. Nothing was deleted." }, { status: 409 });
    if (path === "/purge" && !draftConfirmed(parsed(sent)))
      return Response.json({ error: CHANGED }, { status: 409 });
    this.#active = true;
    const reply = await this.#call("/v1/drafts/library" + path, {
      headers: { "matrix-library": this.#binding, "content-type": "application/json" },
      method: req.method,
      signal: req.signal,
      ...(sent !== undefined ? { body: sent } : {}),
    });
    if (reply.ok && (path === "" || path === "/mutations"))
      learnDrafts(await reply.clone().json().catch(() => undefined));
    return reply;
  }

  async announce(send: (message: Json) => void, signal: AbortSignal): Promise<void> {
    if (!this.#active || this.#binding === "") return;
    this.#dirty = true;
    if (this.#reading) return;
    this.#reading = true;
    try {
      while (this.#dirty && !signal.aborted) {
        this.#dirty = false;
        const reply = await this.#call("/v1/drafts/library", {
          signal: AbortSignal.any([signal, AbortSignal.timeout(15000)]),
          headers: { "matrix-library": this.#binding },
        });
        if (!reply.ok) return;
        const list: unknown = await reply.json();
        if (signal.aborted || !record(list) || !array(list["entries"]) || !array(list["purged"])) return;
        learnDrafts(list);
        send({ type: "sync_patch", state: "drafts", version: ++this.#version,
          value: [...list["entries"], ...list["purged"]], confirmed: [] });
      }
    } finally {
      this.#reading = false;
    }
  }
}
