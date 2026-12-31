import { record } from "../crates/service/contract.generated.ts";
import {
  decodeDocumentReply,
  decodeDocuments,
  decodeBlockReaderView,
  decodeBlockReaderWrite,
  Refusal,
  type T_BlockReaderView,
} from "../crates/service/preferences/contract.generated.ts";
import { translationRequest } from "./translation.ts";
import { Origins } from "./origins.ts";
import type { Json } from "./wire.ts";
const scope = "doc_translation";
const page = "/v1/settings/translation-blocks";
const provider = "codex";
const unavailable = () =>
  Response.json(
    { error: { code: "Only the named Codex translation account is available." } },
    { status: 422 },
  );
const invalid = () =>
  Response.json({ error: { code: "Translation status unconfirmed." } }, { status: 503 });

function prefs(view: T_BlockReaderView) {
  const { model_name, ...rest } = view.values;
  return {
    scope,
    revision: view.revision,
    values: {
      ...rest,
      provider,
      model: model_name,
      base_url: null,
      account_id: view.account_id,
      machine_id: null,
    },
  };
}
function stats(view: T_BlockReaderView) {
  return { total_rows: view.total_rows, total_bytes: view.total_bytes };
}

export async function blockRequest(
  req: Request,
  path: string,
  choice: unknown,
  call: (path: string, init: RequestInit) => Promise<Response>,
  descriptor: Json,
  origins?: Origins,
): Promise<Response | undefined> {
  if (!record(choice) || choice["translation_blocks"] !== true) return undefined;
  if (
    !path.startsWith("/api/doc-translation/") &&
    path !== "/api/preferences/doc_translation" &&
    path !== "/api/preferences"
  )
    return undefined;
  const signal = req.signal;
  const send = (url: string, body: unknown, method: string) =>
    call(url, {
      signal,
      method,
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    });
  if (
    req.method === "POST" &&
    (path === "/api/doc-translation/cached" || path === "/api/doc-translation/blocks")
  ) {
    const body: unknown = await req.json();
    if (!record(body) || Object.hasOwn(body, "retry")) return unavailable();
    const retry = req.headers.get("x-matrix-translation-retry");
    if (retry !== null && path.endsWith("/cached")) return unavailable();
    const named = origins?.name(body) ?? body;
    const q = decodeDocuments(retry === null ? named : { ...named, retry });
    if (q instanceof Refusal) return unavailable();
    const response = await send(
      path.endsWith("/cached") ? "/v1/translation/cached" : "/v1/translation/blocks",
      q,
      "POST",
    );
    if (!response.ok) return response;
    const data = decodeDocumentReply(await response.json());
    return data instanceof Refusal ? invalid() : Response.json(data);
  }
  if (req.method === "DELETE" && path === "/api/doc-translation/cache") {
    const query = new URL(req.url).searchParams;
    const hash = query.get("route_hash");
    if (query.size !== 0 && (query.size !== 1 || hash === null || !/^sha256:[0-9a-f]{64}$/.test(hash)))
      return unavailable();
    const response = await call("/v1/translation/cache/" + (hash ?? "all"), {
      method: "DELETE",
      signal,
    });
    if (!response.ok) return response;
    const data = decodeBlockReaderView(await response.json());
    return data instanceof Refusal || data.deleted_rows === undefined
      ? invalid()
      : Response.json({ deleted_rows: data.deleted_rows, stats: stats(data) });
  }
  if (path === "/api/doc-translation/translator" && req.method === "GET")
    return Response.json({ plugin: null, connected: false });
  if (path.startsWith("/api/doc-translation/documents")) return unavailable();
  const save = path === "/api/preferences" && req.method === "PUT";
  const raw: unknown = save
    ? await req
        .clone()
        .json()
        .catch(() => undefined)
    : undefined;
  if (save && (!record(raw) || raw["scope"] !== scope)) return undefined;
  if (
    !save &&
    (req.method !== "GET" ||
      !["/api/preferences/doc_translation", "/api/doc-translation/stats"].includes(path))
  )
    return undefined;
  const response = await call(page, { signal });
  if (!response.ok) return response;
  const v = decodeBlockReaderView(await response.json());
  if (v instanceof Refusal) return invalid();
  if (save && record(raw)) {
    const changes = raw["changes"];
    if (
      !record(changes) ||
      Object.keys(changes).length === 0 ||
      Object.keys(changes).some((k) => !Object.hasOwn(prefs(v).values, k))
    )
      return unavailable();
    const {
      model,
      provider: next,
      base_url,
      account_id,
      machine_id,
      ...rest
    } = { ...prefs(v).values, ...changes };
    if (
      next !== provider ||
      model !== v.values.model_name ||
      base_url !== null ||
      account_id !== v.account_id ||
      machine_id !== null
    )
      return unavailable();
    const edit = decodeBlockReaderWrite({
      dataset: req.headers.get("x-cowboy-dataset"),
      operation: raw["operation"],
      expected_revision: raw["expected_revision"],
      values: { ...rest, model_name: model },
    });
    if (edit instanceof Refusal) return unavailable();
    const reply = await send(page, edit, "PUT");
    if (reply.status === 428)
      return Response.json({ error: { code: "step_up_required" } }, { status: 428 });
    if (!reply.ok && reply.status !== 409) return reply.status === 422 ? unavailable() : invalid();
    const result = decodeBlockReaderView(await reply.json().catch(() => undefined));
    if (result instanceof Refusal) return invalid();
    return reply.ok
      ? Response.json({ preferences: prefs(result) })
      : Response.json(
          { current: prefs(result), error: { code: "revision_conflict" } },
          { status: 409 },
        );
  }
  if (path.endsWith("/stats"))
    return Response.json({
      enabled: v.values.enabled,
      provider_model: provider + "/" + v.values.model_name + ":" + (v.values.reasoning_effort === "none" ? "low" : v.values.reasoning_effort),
      route_hash: v.route_hash,
      daily_tokens_used: v.daily_tokens_used,
      daily_token_budget: v.daily_token_budget,
      account_id: v.account_id,
      account_label: v.account_label,
      choices: {
        accounts: [{ id: v.account_id, label: v.account_label, available: v.account_available, default: true }],
        default_account_label: v.account_label,
        machines: [],
      },
      stats: stats(v),
    });
  return Response.json({
    preferences: prefs(v),
    dataset: { user_id: descriptor["user_id"], dataset_id: v.dataset },
  });
}

function offered(choice: unknown): boolean {
  return record(choice) && choice["translation_blocks"] === true;
}

// One reader per signed-in page. A late document belongs to its original reader.
export class Reader {
  readonly #origins = new Origins();

  async document<T extends Response | undefined>(
    choice: unknown, answer: Promise<T>, session?: string,
  ): Promise<T> {
    const result = await answer;
    if (result !== undefined && offered(choice)) await this.#origins.observe(result, session);
    return result;
  }

  async request(
    req: Request, path: string, choice: () => unknown, read: (signal: AbortSignal) => Promise<boolean>,
    call: (path: string, init: RequestInit) => Promise<Response>, descriptor: Json,
  ): Promise<Response | undefined> {
    // A document can open before the first list.
    if (path.startsWith("/api/doc-translation/") && choice() === undefined)
      await read(req.signal).catch(() => false);
    const current = choice();
    // A block request must never fall through to a whole-document translator.
    return offered(current)
      ? blockRequest(req, path, current, call, descriptor, this.#origins)
      : translationRequest(req, path, current, call, descriptor);
  }
}
