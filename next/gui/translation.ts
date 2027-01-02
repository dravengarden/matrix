import { record } from "../crates/service/contract.generated.ts";
import { freshSignIn } from "./freshSignIn.ts";
import {
  decodeReaderAgain,
  decodeReaderDocument,
  decodeReaderFocus,
  decodeReaderUsage,
  decodeReaderView,
  decodeReaderWrite,
  Refusal,
  type T_ReaderView,
} from "../crates/service/preferences/contract.generated.ts";
import type { Json } from "./wire.ts";
const scope = "doc_translation";
const page = "/v1/settings/translation";
const documents = "/api/doc-translation/documents";
// The page's settings know models and providers. This service has one
// translator, which its release names, and nothing of it can be chosen here.
const fixed = {
  target_lang: "zh-CN",
  provider: "openai-compatible",
  model: "torres",
  reasoning_effort: "none",
  base_url: null,
  account_id: null,
  machine_id: null,
} as const;
const provider_model = fixed.provider + "/" + fixed.model;
const error = (code: string, status: number) =>
  Response.json({ error: { code } }, { status });
const unavailable = () => error("Only the translator of this service is available.", 422);
const invalid = () => error("Translation status unconfirmed.", 503);

function prefs(view: T_ReaderView) {
  return { scope, revision: view.revision, values: { ...fixed, ...view.values } };
}

/** A document's requests go on as they are, once they have the known form. */
async function reading(
  req: Request,
  path: string,
  call: (path: string, init: RequestInit) => Promise<Response>,
): Promise<Response> {
  const rest = path.slice(documents.length);
  const [, id, action = ""] = /^\/([0-9a-f]{32})(?:\/(events|focus|retranslate))?$/.exec(rest) ?? [];
  if (rest !== "" && id === undefined) return unavailable();
  const query = new URL(req.url).searchParams;
  const reader = query.get("reader");
  const init: RequestInit = { method: req.method, signal: req.signal };
  let suffix = "";
  switch (req.method + " " + (id === undefined ? "new" : action)) {
    case "GET events":
    case "DELETE ":
      if (query.size !== 1 || (reader == null || reader === "")) return unavailable();
      suffix = "?" + new URLSearchParams({ reader }).toString();
      break;
    case "POST new":
    case "PUT focus":
    case "POST retranslate": {
      const raw: unknown = await req.json().catch(() => undefined);
      const body =
        id === undefined
          ? decodeReaderDocument(raw)
          : action === "focus"
            ? decodeReaderFocus(raw)
            : decodeReaderAgain(raw);
      if (query.size !== 0 || body instanceof Refusal) return unavailable();
      init.headers = { "content-type": "application/json" };
      init.body = JSON.stringify(body);
      break;
    }
    default:
      return unavailable();
  }
  const reply = await call("/v1/translation/documents" + rest + suffix, init);
  if (reply.ok) return reply;
  // The page drops this body unwatched. In WebKit that fails loudly once the
  // reader is closed, so there is none.
  void ((reply.body?.cancel()) ?? Promise.resolve()).catch(() => undefined);
  return new Response(null, { status: reply.status });
}

export async function translationRequest(
  req: Request,
  path: string,
  choice: unknown,
  call: (path: string, init: RequestInit) => Promise<Response>,
  descriptor: Json,
): Promise<Response | undefined> {
  if (!record(choice) || choice["settings_translation"] !== true) return undefined;
  if (path === documents || path.startsWith(documents + "/")) return reading(req, path, call);
  // The page asks for blocks when it could not learn in time that there is a
  // translator. Its next document learns it. No second way translates.
  if (req.method === "POST" && path === "/api/doc-translation/cached")
    return Response.json({ provider_model, results: [] });
  if (req.method === "POST" && path === "/api/doc-translation/blocks") {
    const degraded_message = "The document translator could not be asked. Open the document again";
    return Response.json({
      provider_model,
      degraded_reason: "translator_unavailable",
      degraded_message,
      results: [],
    });
  }
  if (path === "/api/doc-translation/translator" && req.method === "GET")
    return Response.json({ plugin: null, connected: true });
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
  const signal = req.signal;
  const response = await call(page, { signal });
  if (!response.ok) return response;
  const v = decodeReaderView(await response.json());
  if (v instanceof Refusal) return invalid();
  if (save && record(raw)) {
    const changes = raw["changes"];
    if (
      !record(changes) ||
      Object.keys(changes).length === 0 ||
      Object.keys(changes).some((k) => !Object.hasOwn(prefs(v).values, k))
    )
      return unavailable();
    const { enabled, default_mode, ...rest } = { ...prefs(v).values, ...changes };
    const options:Record<string,unknown> = rest;
    if (Object.entries(fixed).some(([key, value]) => options[key] !== value))
      return unavailable();
    const edit = decodeReaderWrite({
      dataset: req.headers.get("x-cowboy-dataset"),
      operation: raw["operation"],
      expected_revision: raw["expected_revision"],
      values: { enabled, default_mode },
    });
    if (edit instanceof Refusal) return unavailable();
    const reply = await call(page, {
      signal,
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(edit),
    });
    if (reply.status === 428) {
      freshSignIn({ place: "translation" });
      return error("step_up_required", 428);
    }
    if (!reply.ok && reply.status !== 409) return reply.status === 422 ? unavailable() : invalid();
    const result = decodeReaderView(await reply.json().catch(() => undefined));
    if (result instanceof Refusal) return invalid();
    return reply.ok
      ? Response.json({ preferences: prefs(result) })
      : Response.json(
          { current: prefs(result), error: { code: "revision_conflict" } },
          { status: 409 },
        );
  }
  if (path.endsWith("/stats")) {
    // Where the text goes is known here, what it cost only at the translator.
    const said = await call("/v1/translation/usage", { signal }).catch(() => undefined);
    const usage = said?.ok === true ? decodeReaderUsage(await said.json().catch(() => undefined)) : undefined;
    if (said?.ok === false) await said.body?.cancel().catch(() => undefined);
    return Response.json({
      enabled: v.values.enabled,
      provider_model,
      route_hash: "",
      daily_tokens_used: 0,
      daily_token_budget: 0,
      stats: null,
      destination: v.destination,
      spending: usage === undefined || usage instanceof Refusal ? null : usage,
    });
  }
  return Response.json({
    preferences: prefs(v),
    dataset: { user_id: descriptor["user_id"], dataset_id: v.dataset },
  });
}
