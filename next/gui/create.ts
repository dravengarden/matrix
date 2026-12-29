import { selectProfile } from "./profiles.ts";
import { agents } from "./placements.ts";
// A saved operation has exactly one destination. A lost answer permits
// receipt reads only, even if the provider policy changes before restart.
import {
  array,
  decodeId,
  decodeRequest,
  record,
  Refusal,
} from "../crates/service/contract.generated.ts";
import { linkedIds, linksOffered } from "./linked.ts";
import { strictJson } from "../contract/strict-json.ts";
import { choices, wanted } from "./placements.ts";
import { Service, type Call } from "./service.ts";
import { Folders } from "./folders.ts";
import type { Side } from "./both.ts";
import type { Json } from "./wire.ts";

interface Ports {
  read(key: string): string | null;
  write(key: string, value: string): void;
  side(provider: string): Side;
  old(req: Request): Promise<Response>;
  call: Call;
  /** No old side exists. An operation without an entry here was never sent. */
  alone?: boolean;
  /** The original Create form sends its title as a separate rename after success. */
  title?: string;
  projects?: unknown;
  settleMs?: number;
  stopChecking?: (session: string, signal: AbortSignal) => Promise<boolean>;
  /** The session exists, but not confirmed in the folder it was made for. */
  unfiled?: () => void;
}

export const destination = (provider: string): Side => (provider === "codex" ? "new" : "old");
export const refuse = (reason: string): Response =>
  new Response(reason, { status: 409, headers: { "matrix-creation-final": "1" } });
const pending = (): Response =>
  new Response("Creation unconfirmed. Check the same request.", { status: 503 });

async function digest(text: string): Promise<string> {
  const bytes = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return Array.from(new Uint8Array(bytes), (b) => b.toString(16).padStart(2, "0")).join("");
}

async function providerOf(body: Json, req: Request, ports: Ports): Promise<string | undefined> {
  const provider = body["provider"];
  if (typeof provider === "string" && provider !== "")
    return body["agent_id"] === undefined ? provider : undefined;
  if (typeof body["agent_id"] !== "string") return undefined;
  const response = await ports.call("/api/agents", {
    cache: "no-store",
    redirect: "error",
    signal: req.signal,
  });
  if (!response.ok) return undefined;
  const raw: unknown = await response.json();
  if (!record(raw) || !array(raw["agents"])) return undefined;
  const agent = raw["agents"].filter(record).find((a) => a["id"] === body["agent_id"]);
  if (
    agent === undefined ||
    typeof agent["runtime"] !== "string" ||
    (body["agent_revision"] !== undefined && body["agent_revision"] !== agent["revision"])
  )
    return undefined;
  return agent["backend"] === "codex.deepseek" ? "codex-deepseek" : agent["runtime"];
}

export class Creation {
  readonly #ports: Ports;
  constructor(ports: Ports) {
    this.#ports = ports;
  }

  async handle(req: Request, supplied?: string): Promise<Response> {
    try {
      return await this.#handle(req, supplied);
    } catch {
      return pending();
    }
  }

  async #projects(signal: AbortSignal): Promise<unknown> {
    if (this.#ports.projects !== undefined) return this.#ports.projects;
    const reply = await this.#ports.call("/v1/projects", { signal, cache: "no-store", redirect: "error" });
    return reply.ok ? reply.json() : undefined;
  }

  async #resolve(raw: Json, signal:AbortSignal):Promise<Json|undefined> {
    if(typeof raw["agent_id"]!=="string"||!raw["agent_id"].startsWith("agt_"))return wanted(raw);
    const picked=selectProfile(agents(await this.#projects(signal)),raw);
    if(!picked)return undefined;
    return {...wanted(picked),profile:{id:raw["agent_id"],revision:raw["agent_revision"]}};
  }

  async #handle(req: Request, supplied?: string): Promise<Response> {
    const operation = req.headers.get("idempotency-key");
    if (operation === null || decodeId(operation) instanceof Refusal)
      return refuse("Missing creation key.");
    const read = req.headers.get("matrix-receipt-only") === "1";
    const key = "create:" + operation;
    const saved = this.#ports.read(key);
    const form = this.#ports.alone && this.#ports.title !== undefined && !read;
    const text = supplied ?? await req.clone().text();
    // A fresh form accepts receipt reads only on reuse. No digest task
    // (which may never run after reload) or saved copy of the raw form.
    const hash = form ? undefined : await digest(
      JSON.stringify([new URL(req.url).pathname, req.headers.get("matrix-provider"), text]),
    );
    if (saved !== null) {
      const entry: unknown = JSON.parse(saved);
      if (!record(entry) || entry["operation"] !== operation) return pending();
      if (!read && (form || entry["hash"] === undefined)) return pending();
      if (!read && hash !== entry["hash"])
        return refuse("This operation already belongs to another request.");
      if (entry["side"] === "old") {
        const headers = new Headers(req.headers);
        headers.delete("matrix-provider");
        headers.set("matrix-creation-receipt", "1");
        headers.set("matrix-receipt-only", "1");
        return this.#ports.old(
          new Request(req.url, { method: "POST", headers, body: "", signal: req.signal }),
        );
      }
      if (entry["side"] === "new" && entry["prepared"] === true) {
        if (read) return refuse("No session was created. Check the project and submit again.");
        const raw = strictJson(text, 8_388_608, 64);
        const provider = entry["provider"];
        const body = record(raw) ? await this.#resolve(raw, req.signal) : undefined;
        if (body === undefined || typeof provider !== "string") return pending();
        return this.#place(req, body, provider, key, operation, hash);
      }
      const session = entry["session"];
      if (entry["side"] !== "new" || typeof session !== "string" || !session.startsWith("n-"))
        return pending();
      if (entry["done"] === true) return Response.json({ session_id: session });
      // Older adapters cached a negative lookup as if the POST itself had failed.
      if (typeof entry["refusal"] === "string" &&
          entry["refusal"] !== "No creation was found for this request. Check Sessions before creating another.")
        return refuse(entry["refusal"]);
      return this.#send(key, entry, session, operation, true, req.signal);
    }
    // A receipt from before the adapter was installed can only be
    // checked on the old side, never reconstituted from a payload.
    if (read && this.#ports.alone === true)
      return refuse("No session was created. Check the project and submit again.");
    if (read)
      return text === "" && req.headers.get("matrix-creation-receipt") === "1"
        ? this.#ports.old(req)
        : pending();
    const raw = strictJson(text, 8_388_608, 64);
    if (!record(raw)) return refuse("Invalid session request.");
    const body = await this.#resolve(raw,req.signal);
    if (!body) return refuse("Agent unavailable or changed. Check the selection.");
    const provider = await providerOf(body, req, this.#ports).catch(() => undefined);
    if (provider === undefined) return refuse("Cannot verify this agent. Check the selection.");
    const side = this.#ports.side(provider);
    if (side === "old") {
      if (linkedIds(body["context_sources"]) && body["context_sources"].length > 0)
        return refuse("Cannot send linked sessions to another service.");
      try {
        this.#ports.write(key, JSON.stringify({ operation, hash, side }));
      } catch {
        return refuse("Cannot save the operation. Nothing was sent.");
      }
      const headers = new Headers(req.headers);
      headers.delete("matrix-provider");
      return this.#ports.old(new Request(req, { headers }));
    }
    const sources = body["context_sources"];
    if (sources !== undefined && (!linkedIds(sources) || (sources.length > 0 && !this.#ports.alone)))
      return refuse(
        "Context sources are unavailable for a new session here. Remove them before creating it.",
      );
    if (form) return this.#place(req, body, provider, key, operation, hash);
    // A navigation to sign in may interrupt even the placement read.
    // This phase proves no Create was attempted. A receipt read cannot advance it.
    try {
      this.#ports.write(
        key,
        JSON.stringify({
          operation,
          hash,
          side,
          provider,
          prepared: true,
          first: body["initial_prompt"],
        }),
      );
    } catch {
      return refuse("Cannot save the operation. Nothing was sent.");
    }
    return this.#place(req, body, provider, key, operation, hash);
  }

  async #place(
    req: Request,
    body: Json,
    provider: string,
    key: string,
    operation: string,
    hash: string | undefined,
  ): Promise<Response> {
    const offer = await this.#projects(req.signal).catch(() => undefined);
    if (offer === undefined)
      return refuse("Cannot load projects. Check your sign-in and connection.");
    const sources = body["context_sources"] ?? [];
    if (!linkedIds(sources) || (sources.length && (!this.#ports.alone || !linksOffered(offer))))
      return refuse("Linked sessions are unavailable. Check the selection.");
    const enabled = record(offer) && offer["session_options"] === true;
    if (!enabled && (body["model"] !== undefined || body["effort"] !== undefined))
      return refuse("Model and effort choices are unavailable.");
    const folder = body["folder_id"];
    const inside = typeof folder === "string" && folder !== "";
    if (inside && !(this.#ports.alone === true && record(offer) && offer["folders"] === true))
      return refuse("Folders are unavailable for this session. Choose the top level.");
    const list = choices(offer, provider);
    if (list.length === 0) return refuse("No project and account are available for this provider.");
    const placement = list.find(
      (o) =>
        o.project === body["project"] &&
        o.account === body["provider_account_id"] &&
        o.machine === body["machine_id"],
    );
    if (placement === undefined)
      return refuse("This project and account are not available together. Choose again.");
    const { mode, model, effort } = body;
    if (mode !== undefined && placement.modes?.some((m) => m.value === mode) !== true)
      return refuse("The access mode is unavailable for this account.");
    if (hash === undefined && this.#ports.read(key) !== null) return pending();
    const session = "n-" + (hash === undefined ? operation : crypto.randomUUID());
    const title = this.#ports.title;
    const request = decodeRequest({
      tag: "create",
      ...(title && this.#ports.alone && record(offer) && offer["rename"] === true ? { title } : {}),
      session,
      operation,
      provider,
      project: placement.project,
      ...(sources.length ? { sources } : {}),
      ...(body["profile"]===undefined?{}:{agent:body["profile"]}),
      ...(model === undefined ? {} : { model }),
      ...(effort === undefined ? {} : { effort }),
      ...(mode === undefined ? {} : { mode }),
      ...(body["initial_prompt"] === undefined ? {} : { first: body["initial_prompt"] }),
    });
    if (request instanceof Refusal && request.field === "title")
      return refuse("Use a session title of at most 160 characters.");
    if (request instanceof Refusal || req.signal.aborted)
      return refuse("Check the first prompt and project.");
    const entry = {
      operation,
      hash,
      side: "new",
      session,
      account: placement.account,
      request,
      ...(inside ? { folder } : {}),
    };
    try {
      this.#ports.write(key, JSON.stringify(entry));
    } catch {
      return refuse("Cannot save the project. Nothing was sent.");
    }
    return this.#send(key, entry, session, operation, false, req.signal);
  }

  async #send(
    key: string,
    entry: Json,
    session: string,
    operation: string,
    read: boolean,
    signal: AbortSignal,
  ): Promise<Response> {
    const account = entry["account"];
    if (typeof account !== "string" || !/^[A-Za-z0-9_-]{1,48}$/.test(account)) return pending();
    const service = new Service((path, init) =>
      this.#ports.call(read ? path : "/accounts/" + account + path,
        !read && this.#ports.alone && typeof init.body === "string" && new Blob([init.body]).size <= 65536
          ? { ...init, keepalive: true } : init),
    );
    const lookup = { tag: "lookup", session, operation };
    let answer = await service.command(read ? lookup : entry["request"]);
    // A fast positive can resolve a reload immediately. A miss can overtake
    // the keepalive POST. As for Send, require two spaced negative reads.
    // Even then, only the person can abandon the check. Never cache a miss.
    let misses = 0;
    if (read) {
      for (let i = 0; i < 2; i++) {
        // Before registration the service can also give an inconclusive
        // result. Retry only the read. Uncertainty breaks the sequence.
        if (!(answer.tag === "refused" && answer.reason === "never accepted") &&
            !(this.#ports.alone && answer.tag === "unknown")) break;
        await new Promise((resolve) => setTimeout(resolve, this.#ports.settleMs ?? 10_000));
        if (signal.aborted) return pending();
        answer = await service.command(lookup);
        misses = answer.tag === "refused" && answer.reason === "never accepted" ? misses + 1 : 0;
      }
    }
    if (
      read &&
      (misses === 2 || (answer.tag === "unknown" && answer.canStopChecking === true)) &&
      (await this.#ports.stopChecking?.(session, signal)) === true
    )
      return refuse("Creation still unconfirmed. Check Sessions before creating another.");
    if (!read && (answer.tag === "refused" || answer.tag === "signed_out")) {
      const refusal =
        answer.tag === "refused" ? answer.reason : "Sign in again. The session was not created.";
      this.#ports.write(key, JSON.stringify({ ...entry, refusal }));
      return refuse(refusal);
    }
    if (answer.tag !== "ok") return pending();
    const reply = answer.response;
    if (
      !(read
        ? reply.tag === "lookup_result" &&
          reply.record.summary.session === session &&
          reply.operation === operation
        : reply.tag === "accepted" && reply.session === session && reply.operation === operation)
    )
      return pending();
    // Before the entry is done: a page closed here files it when it checks again.
    const folder = entry["folder"];
    if (typeof folder === "string") {
      const folders = new Folders(new Service(this.#ports.call), () => undefined);
      if (!(await folders.file(operation, session, folder))) this.#ports.unfiled?.();
    }
    this.#ports.write(key, JSON.stringify({ ...entry, request: undefined, refusal: undefined, done: true }));
    return Response.json({ session_id: session });
  }
}
