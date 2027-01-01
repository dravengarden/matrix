import { apiFetch, apiFetchJson } from "./httpClient";
import { expectRecoveryHttpOk } from "../networkRecovery";

export interface TranslationBlock {
  id: string;
  block_hash: string;
  en_markdown: string;
}

export interface TranslationResult {
  id: string;
  block_hash: string;
  /** The Controller sends the first three. From a streaming translator, `draft`
   * is unchecked text that still grows, to be shown as plain text, and
   * `updating` is the checked translation of the document's last version. */
  status: "verified" | "unverified" | "failed" | "draft" | "updating";
  translated_md?: string;
  unverified_reason?: string;
  /** A failed block's closed reason: a degraded code or `upstream`. */
  failure_code?: string;
}

export interface TranslationResponse {
  provider_model: string;
  degraded_reason?: string;
  /** The degraded reason's message; names the account where it applies. */
  degraded_message?: string;
  account_label?: string;
  results: TranslationResult[];
}

/** No AbortSignal: dispatched batches finish and populate the Controller cache,
 * even if the reader scrolls away or switches documents. */
export async function translateDocBlocks(
  blocks: readonly TranslationBlock[],
  target_lang = "zh-CN",
  retry?: string,
): Promise<TranslationResponse> {
  const response = await apiFetch("/api/doc-translation/blocks", {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      ...(retry ? { "X-Matrix-Translation-Retry": retry } : {}),
    },
    body: JSON.stringify({ target_lang, blocks }),
  });
  if (!response.ok) throw new Error(`Translation unavailable (HTTP ${response.status})`);
  return apiFetchJson(response) as Promise<TranslationResponse>;
}

/** The verified cache hits among the blocks. The Controller calls no provider
 * for it, so a reader may ask for a whole document. */
export async function lookupDocTranslations(
  blocks: readonly TranslationBlock[],
  target_lang = "zh-CN",
): Promise<TranslationResponse> {
  const response = await apiFetch("/api/doc-translation/cached", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ target_lang, blocks }),
  });
  await expectRecoveryHttpOk(response, "Read cached translations");
  return apiFetchJson(response) as Promise<TranslationResponse>;
}

export interface TranslatorStatus {
  /** The selected `document_translator` Plugin. */
  plugin: { id: string; version: string } | null;
  /** The Controller can reach its service. */
  connected: boolean;
}

export async function readTranslatorStatus(signal?: AbortSignal): Promise<TranslatorStatus> {
  const response = await apiFetch("/api/doc-translation/translator", {
    cache: "no-store",
    // A Controller without this route refuses it, which is no fault.
    expectedStatuses: [401, 403, 404],
    ...(signal ? { signal } : {}),
  });
  await expectRecoveryHttpOk(response, "Read the document translator");
  return apiFetchJson(response) as Promise<TranslatorStatus>;
}

export interface TranslationCacheClearResult {
  deleted_rows: number;
  stats: { total_rows: number; total_bytes: number } | null;
}

export type DocTranslationProvider =
  | "codex"
  | "openai"
  | "deepseek"
  | "gemini"
  | "openai-compatible";

export type DocTranslationEffort = "none" | "low" | "medium";
export type DocTranslationMode = "en" | "bilingual" | "zh";

export interface DocTranslationPreferences {
  enabled: boolean;
  default_mode: DocTranslationMode;
  target_lang: string;
  provider: DocTranslationProvider;
  model: string;
  reasoning_effort: DocTranslationEffort;
  base_url: string | null;
  /** Codex: a named account; null follows the Codex default account. */
  account_id: string | null;
  /** Codex: a pinned Machine; null places automatically. */
  machine_id: string | null;
}

export interface DocTranslationPreferencesRecord {
  preferences: {
    scope: "doc_translation";
    revision: number;
    values: DocTranslationPreferences;
  };
  dataset: {
    dataset_id: string;
    user_id: string;
  };
}

export interface DocTranslationStats {
  enabled: boolean;
  provider_model: string;
  route_hash: string;
  daily_tokens_used: number;
  daily_token_budget: number;
  stats: { total_rows: number; total_bytes: number } | null;
  account_id?: string | null;
  account_label?: string | null;
  account_degraded_reason?: string | null;
  last_machine_id?: string | null;
  choices?: DocTranslationChoices;
  /** The new service: the host that gets the text, and what that cost. */
  destination?: string;
  spending?: DocTranslationSpending | null;
}

/** In millionths of a dollar. */
export interface DocTranslationSpending {
  destination: string;
  model_name: string;
  /** Why nothing new is translated now. */
  stopped?: string;
  day_micros: number;
  day_limit_micros: number;
  month_micros: number;
  month_limit_micros: number;
}

export interface DocTranslationAccountChoice {
  id: string;
  label: string;
  available: boolean;
  default: boolean;
}

export interface DocTranslationMachineChoice {
  id: string;
  name: string;
  connected: boolean;
}

export interface DocTranslationChoices {
  accounts: DocTranslationAccountChoice[];
  default_account_label: string | null;
  machines: DocTranslationMachineChoice[];
}

export async function readDocTranslationPreferences(
  signal?: AbortSignal,
): Promise<DocTranslationPreferencesRecord> {
  const response = await apiFetch("/api/preferences/doc_translation", {
    cache: "no-store",
    ...(signal ? { signal } : {}),
  });
  if (!response.ok) throw new Error(`Could not load translation settings (${response.status})`);
  return apiFetchJson(response) as Promise<DocTranslationPreferencesRecord>;
}

export async function updateDocTranslationPreferences(input: {
  datasetId: string;
  expectedRevision: number;
  changes: Partial<DocTranslationPreferences>;
}): Promise<{
  preferences?: DocTranslationPreferencesRecord["preferences"];
  current?: DocTranslationPreferencesRecord["preferences"];
  error?: { code: string };
}> {
  const response = await apiFetch("/api/preferences", {
    expectedStatuses: [409, 428],
    method: "PUT",
    headers: {
      "Content-Type": "application/json",
      "x-cowboy-dataset": input.datasetId,
    },
    body: JSON.stringify({
      operation: crypto.randomUUID(),
      scope: "doc_translation",
      expected_revision: input.expectedRevision,
      changes: input.changes,
    }),
  });
  const body = (await apiFetchJson(response)) as {
    preferences?: DocTranslationPreferencesRecord["preferences"];
    current?: DocTranslationPreferencesRecord["preferences"];
    error?: { code: string };
  };
  if (response.status === 409 && body.current) return body;
  if (!response.ok) {
    throw new Error(body.error?.code ?? `Could not save translation settings (${response.status})`);
  }
  return body;
}

export async function readDocTranslationStats(signal?: AbortSignal): Promise<DocTranslationStats> {
  const response = await apiFetch("/api/doc-translation/stats", {
    cache: "no-store",
    ...(signal ? { signal } : {}),
  });
  if (!response.ok) throw new Error(`Could not load translation stats (${response.status})`);
  return apiFetchJson(response) as Promise<DocTranslationStats>;
}

export async function clearDocTranslationCache(
  routeHash?: string,
): Promise<TranslationCacheClearResult> {
  const suffix =
    routeHash === undefined ? "" : `?${new URLSearchParams({ route_hash: routeHash })}`;
  const response = await apiFetch(`/api/doc-translation/cache${suffix}`, { method: "DELETE" });
  if (!response.ok) throw new Error(`Translation cache unavailable (${response.status})`);
  return apiFetchJson(response) as Promise<TranslationCacheClearResult>;
}
