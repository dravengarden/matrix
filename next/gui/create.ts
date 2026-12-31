import { isTruthy } from "./truth.ts";
import { selectProfile } from "./profiles.ts";
import { mayRepeat } from "./resend.ts";
import { agents, accountProvider } from "./placements.ts";
// A saved operation has exactly one destination. Without a ledger mark
// a lost answer permits receipt reads only.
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
import { acknowledged, Service, type Answer, type Call } from "./service.ts";
import { Folders } from "./folders.ts";
import type { Side } from "./both.ts";
import type { Json } from "./wire.ts";

interface Ports {
  ledger?: string;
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
  stopChecking?: (session: string, signal: AbortSignal) => Promise<boolean>;
  /** Read the receipt once. The caller comes back by itself. */
  once?: boolean;
  /** Between two reads of a receipt. */
  pause?: (ms: number, signal: AbortSignal) => Promise<void>;
  /** The session exists, but not confirmed in the folder it was made for. */
  unfiled?: () => void;
}

export const destination = (provider: string): Side => (provider === "codex" ? "new" : "old");
export const refuse = (reason: string): Response =>
  new Response(reason, { status: 409, headers: { "matrix-creation-final": "1" } });
const pending = (): Response =>
  new Response("Creation unconfirmed. Check the same request.", { status: 503 });

const pause = (ms: number, signal: AbortSignal): Promise<void> => new Promise((resolve) => {
  const finish = () => { clearTimeout(timer); signal.removeEventListener("abort", finish); resolve(); };
  const timer = setTimeout(finish, ms);
  signal.addEventListener("abort", finish);
  if (signal.aborted) finish();
});
/** So long a Create may be behind the read of its receipt before a person is
 *  asked whether to stop looking. */
const LATE_MS = 20_000;
/** A check that nobody ends goes on so long. The next one takes it up again. */
const CHECK_MS = 60_000;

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
    if(picked == null)return undefined;
    return {...wanted(picked),profile:{id:raw["agent_id"],revision:raw["agent_revision"]}};
  }

  async #handle(req: Request, supplied?: string): Promise<Response> {
    const operation = req.headers.get("idempotency-key");
    if (operation === null || decodeId(operation) instanceof Refusal)
      return refuse("Missing creation key.");
    const read = req.headers.get("matrix-receipt-only") === "1";
    const key = "create:" + operation;
    const saved = this.#ports.read(key);
    const form = this.#ports.alone === true && this.#ports.title !== undefined && !read;
    const text = supplied ?? await req.clone().text();
    // A fresh form accepts receipt reads only on reuse. No digest task
    // (which may never run after reload) or saved copy of the raw form.
    const hash = form === true ? undefined : await digest(
      JSON.stringify([new URL(req.url).pathname, req.headers.get("matrix-provider"), text]),
    );
    if (saved !== null) {
      const entry: unknown = JSON.parse(saved);
      if (!record(entry) || entry["operation"] !== operation) return pending();
      if (!read && (form === true || entry["hash"] === undefined)) return pending();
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
      const request = decodeRequest(entry["request"]);
      const resume = isTruthy(this.#ports.ledger) && entry["ledger"] === this.#ports.ledger &&
        !(request instanceof Refusal) && request.tag === "create" && request.operation === operation && request.session === session &&
        mayRepeat("/v1/commands", request, {
          account: accountProvider(await this.#projects(req.signal).catch(() => undefined), entry["account"]),
        });
      return this.#send(key, entry, session, operation, !resume, req.signal);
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
    if (body == null) return refuse("Agent unavailable or changed. Check the selection.");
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
    if (sources !== undefined && (!linkedIds(sources) || (sources.length > 0 && this.#ports.alone !== true)))
      return refuse(
        "Context sources are unavailable for a new session here. Remove them before creating it.",
      );
    if (form === true) return this.#place(req, body, provider, key, operation, hash);
    // A navigation to sign in may interrupt even the placement read.
    // This phase proves no Create was attempted. A receipt read cannot advance it.
    try {
      this.#ports.write(key, JSON.stringify({
        operation, hash, side, provider, prepared: true, first: body["initial_prompt"],
      }));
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
    if (!linkedIds(sources) || (sources.length > 0 && (this.#ports.alone !== true || !linksOffered(offer))))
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
        (o.of ?? o.account) === body["provider_account_id"] &&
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
      ...((title != null && title !== "") && this.#ports.alone === true && record(offer) && offer["rename"] === true ? { title } : {}),
      session,
      operation,
      provider,
      project: placement.project,
      ...(sources.length > 0 ? { sources } : {}),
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
      ledger: this.#ports.ledger,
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

  async #send(key: string, entry: Json, session: string, operation: string,
    read: boolean, signal: AbortSignal): Promise<Response> {
    const account = entry["account"];
    if (typeof account !== "string" || !/^[A-Za-z0-9_-]{1,48}$/.test(account)) return pending();
    const service = new Service((path, init) =>
      this.#ports.call(read ? path : "/accounts/" + account + path,
        !read && this.#ports.alone === true && typeof init.body === "string" && new Blob([init.body]).size <= 65536
          ? { ...init, keepalive: true } : init),
    );
    const lookup = { tag: "lookup", session, operation };
    const answer = read
      ? await this.#receipt(service, lookup, session, signal)
      : await service.command(entry["request"]);
    if (answer === "stopped")
      return refuse("Creation still unconfirmed. Check Sessions before creating another.");
    if (read && answer.tag === "refused" && answer.reason === "operation closed")
      return refuse("Taken back. It can never run.");
    if (!read && (answer.tag === "refused" || answer.tag === "signed_out")) {
      const refusal =
        answer.tag === "refused" ? answer.reason : "Sign in again. The session was not created.";
      this.#ports.write(key, JSON.stringify({ ...entry, refusal }));
      return refuse(refusal);
    }
    const confirmed = read
      ? answer.tag === "ok" && answer.response.tag === "lookup_result" &&
        answer.response.record.summary.session === session && answer.response.operation === operation
      : acknowledged(answer, "accepted", session, operation);
    if (!confirmed) return pending();
    // Before the entry is done: a page closed here files it when it checks again.
    const folder = entry["folder"];
    if (typeof folder === "string") {
      const folders = new Folders(new Service(this.#ports.call), () => undefined);
      if (!(await folders.file(operation, session, folder))) this.#ports.unfiled?.();
    }
    this.#ports.write(key, JSON.stringify({ ...entry, request: undefined, refusal: undefined, done: true }));
    return Response.json({ session_id: session });
  }

  /** A read can overtake the Create it asks for. It repeats nothing, so it goes
   *  on by itself until the session is there. Only a person gives it up. */
  async #receipt(service: Service, lookup: Json, session: string, signal: AbortSignal): Promise<Answer | "stopped"> {
    const wait = this.#ports.pause ?? pause;
    const over = new AbortController();
    const either = AbortSignal.any([signal, over.signal]);
    let question: Promise<void> | undefined;
    let choice: "open" | "stop" | "go on" | undefined;
    let limit = CHECK_MS;
    try {
      for (let waited = 0, ms = 1000; ; ms = Math.min(ms * 2, waited < CHECK_MS ? 5000 : 30_000)) {
        const answer = await service.command(lookup);
        const missing = (answer.tag === "refused" && answer.reason === "never accepted") ||
          (answer.tag === "unknown" && answer.canStopChecking === true);
        if (this.#ports.once === true || signal.aborted || (!missing && answer.tag !== "unknown")) return answer;
        if (choice === "stop") return "stopped";
        if (choice !== "open" && waited >= (missing ? limit : LATE_MS)) return answer;
        if (missing && waited >= LATE_MS && choice === undefined && this.#ports.stopChecking != null) {
          choice = "open";
          const end = waited + CHECK_MS - LATE_MS;
          question = this.#ports.stopChecking(session, either).catch(() => false).then((yes) => {
            choice = yes ? "stop" : "go on";
            limit = end;
          });
        }
        await Promise.race([wait(ms, either), ...(choice === "open" && question != null ? [question] : [])]);
        waited += ms;
      }
    } finally {
      // A session that turned up closes the question.
      over.abort();
    }
  }
}
