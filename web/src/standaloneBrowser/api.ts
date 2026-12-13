// `/api/browsers`: standalone Machine browsers (chg-9c8gx3), owner-created
// and tied to no Provider account. Instances are named by `brw-` id; the
// state events use the shared Machine browser shape (`machineBrowser/api`).
import { apiFetch, apiFetchJson } from "../api/httpClient";
import {
  type BrowserStateEvent,
  type BrowserTarget,
  type BrowserViewport,
  validBrowserState,
} from "../machineBrowser/api";

export interface StandaloneBrowser {
  readonly browser_id: string;
  readonly revision: number;
  readonly label: string;
  readonly machine_id: string;
  readonly folder_id: string | null;
  readonly position: number;
  readonly start_url: string | null;
  readonly start_navigated: boolean;
  readonly deleting: boolean;
  readonly pending_reset: boolean;
  readonly profile_revision: number;
  readonly created_ms: number;
  readonly state: BrowserStateEvent | null;
}

export interface StandaloneBrowserList {
  readonly gate: "enabled" | "not_enabled";
  readonly limit: number;
  readonly default_machine?: string | null;
  readonly capable_machines: readonly { machine_id: string; guarded?: boolean }[];
  readonly browsers: readonly StandaloneBrowser[];
}

export interface StandaloneOpen {
  readonly machine_id: string;
  readonly state: BrowserStateEvent;
  readonly start_page?: "navigated" | "failed" | "uncertain";
}

export class StandaloneBrowserError extends Error {
  readonly code: string;
  readonly status: number;
  constructor(code: string, status: number) {
    super(standaloneErrorText(code));
    this.name = "StandaloneBrowserError";
    this.code = code;
    this.status = status;
  }
}

const ERRORS: Record<string, string> = {
  standalone_browser_disabled: "Standalone browsers are turned off on this Service.",
  browser_destination_guard_unavailable: "This Machine cannot enforce the required browser policy.",
  browser_machine_unavailable: "The browser's Machine is not available.",
  browser_limit: "You have reached the browser limit.",
  browser_deleting: "This browser is being deleted.",
  browser_not_found: "This browser no longer exists.",
  invalid_start_url: "Use an https:// start page.",
  invalid_label: "Use a name of 1 to 80 characters.",
  human_required: "Only a person can drive this browser.",
  browser_open_failed: "The browser could not start.",
  capacity: "The Machine is already running its maximum number of browsers.",
  revision_conflict: "This browser changed elsewhere. Try again.",
};

export function standaloneErrorText(code: string): string {
  return ERRORS[code] ?? `The browser request failed (${code}).`;
}

function operationId(): string {
  return (
    globalThis.crypto?.randomUUID?.() ?? `op-${Date.now()}-${Math.random().toString(36).slice(2)}`
  );
}

async function call<T>(path: string, init: RequestInit = {}): Promise<T> {
  const response = await apiFetch(path, {
    ...init,
    cache: "no-store",
    ...(init.body ? { headers: { "content-type": "application/json" } } : {}),
  });
  let body: unknown = null;
  try {
    body = await apiFetchJson(response);
  } catch {
    body = null;
  }
  if (!response.ok && response.status !== 202) {
    const code = (body as { error?: { code?: unknown } } | null)?.error?.code;
    throw new StandaloneBrowserError(
      typeof code === "string" ? code : `http_${response.status}`,
      response.status,
    );
  }
  return body as T;
}

const base = (id: string) => `/api/browsers/${encodeURIComponent(id)}`;

/** Normalize a state the Controller names by `browser_id` (or `null`). */
function state(value: unknown): BrowserStateEvent | null {
  return validBrowserState(value) ? value : null;
}

export async function listBrowsers(): Promise<StandaloneBrowserList> {
  const list = await call<StandaloneBrowserList>("/api/browsers");
  return { ...list, browsers: list.browsers.map((row) => ({ ...row, state: state(row.state) })) };
}

export function createBrowser(input: {
  label?: string;
  machine_id: string;
  start_url?: string;
  folder_id?: string | null;
}): Promise<StandaloneBrowser> {
  return call(`/api/browsers`, {
    method: "POST",
    body: JSON.stringify({
      operation_id: operationId(),
      ...input,
      folder_id: input.folder_id || undefined,
    }),
  });
}

export function renameBrowser(row: StandaloneBrowser, label: string): Promise<StandaloneBrowser> {
  return call(base(row.browser_id), {
    method: "PATCH",
    body: JSON.stringify({ operation_id: operationId(), expected_revision: row.revision, label }),
  });
}

export function deleteBrowser(row: StandaloneBrowser): Promise<{ deleted: boolean }> {
  return call(base(row.browser_id), {
    method: "DELETE",
    body: JSON.stringify({ operation_id: operationId(), expected_revision: row.revision }),
  });
}

/** A return from hidden needs this Machine's state, not the list cache. */
export async function readBrowserState(
  id: string,
  machine: string,
  signal: AbortSignal,
): Promise<BrowserStateEvent | null> {
  const row = await call<StandaloneBrowser & { gate: string; machine_available: boolean }>(
    `${base(id)}/state`,
    { signal },
  );
  if (
    row.browser_id !== id ||
    row.machine_id !== machine ||
    row.deleting ||
    row.pending_reset ||
    row.gate !== "enabled" ||
    !row.machine_available
  )
    return null;
  return state(row.state);
}

export async function openBrowser(id: string, viewport: BrowserViewport): Promise<StandaloneOpen> {
  const opened = await call<StandaloneOpen>(`${base(id)}/open`, {
    method: "POST",
    body: JSON.stringify(viewport),
  });
  const parsed = state(opened.state);
  if (!parsed) throw new StandaloneBrowserError("browser_open_failed", 500);
  return { ...opened, state: parsed };
}

function instanceBody(id: string, target: BrowserTarget) {
  return {
    machine_id: target.machine_id,
    instance: {
      browser_id: id,
      instance_id: target.instance.instance_id,
      incarnation: target.instance.incarnation,
    },
  };
}

export function hibernateBrowser(id: string, target: BrowserTarget): Promise<unknown> {
  return call(`${base(id)}/hibernate`, {
    method: "POST",
    body: JSON.stringify(instanceBody(id, target)),
  });
}

export function navigateBrowser(id: string, target: BrowserTarget, url: string): Promise<unknown> {
  return call(`${base(id)}/navigate`, {
    method: "POST",
    body: JSON.stringify({ ...instanceBody(id, target), url }),
  });
}

export function clearBrowserData(row: StandaloneBrowser): Promise<unknown> {
  return call(`${base(row.browser_id)}/reset`, {
    method: "POST",
    body: JSON.stringify({ expected_profile_revision: row.profile_revision }),
  });
}

/** A start page both the Machine (https only) and the launcher accept;
 * a bare host gets `https://`. `null` when it cannot be one. */
export function normalizeStartUrl(input: string): string | null {
  const value = input.trim();
  if (!value) return null;
  const url = /^[a-z][a-z0-9+.-]*:/i.test(value) ? value : `https://${value}`;
  if (!url.startsWith("https://") || url.length > 2048) return null;
  if (!/^[\x21-\x7e]+$/.test(url) || /["'\\]/.test(url)) return null;
  const host = url.slice("https://".length).split(/[/?#]/)[0] ?? "";
  return host && !host.startsWith(":") && !host.includes("@") ? url : null;
}

export interface BrowserIndexRow {
  origin: "account" | "shared" | "general";
  id: string;
  label: string;
  revision?: number;
  machines: { machine_id: string; guarded: boolean }[];
  pinned: boolean;
  pinned_machine: string | null;
  pinned_guarded?: boolean;
  accounts: { id: string; label: string; provider: string; browser_enabled: boolean }[];
  state: string | null;
  deleting: boolean;
  folder_id?: string | null;
}

export async function browserIndex(): Promise<BrowserIndexRow[]> {
  const result = await call<{ browsers: BrowserIndexRow[] }>("/api/browser-index");
  if (!Array.isArray(result.browsers)) throw new Error("Browser index unavailable");
  return result.browsers;
}
