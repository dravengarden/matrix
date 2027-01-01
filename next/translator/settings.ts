// The settings of the companion. They name files with secrets, never a secret.
import { constants, closeSync, fstatSync, openSync, readFileSync } from "node:fs";
import { record } from "../contract/contract.generated.ts";

const AMOUNTS = { price: ["input", "cachedInput", "cacheWrite", "output"], limits: ["dailyUsd", "monthlyUsd"] } as const;
const FIELDS = [
  "provider", "model", "price", "limits", "concurrency", "database", "spending", "max_database_mb", "api_key_file", "wiki",
];

export interface Settings {
  /** The API that gets the text, such as `https://api.openai.com/v1`. */
  readonly provider: string;
  readonly model: string;
  /** USD per million tokens. The limits are only as right as these. */
  readonly price: { readonly input: number; readonly cachedInput: number; readonly cacheWrite: number; readonly output: number };
  readonly limits: { readonly dailyUsd: number; readonly monthlyUsd: number };
  /** Requests to the provider at the same time. */
  readonly concurrency: number;
  readonly database: string;
  /** What was spent, apart from the texts. Without this file nothing is asked. */
  readonly spending: string;
  readonly max_database_mb: number;
  readonly api_key_file: string;
  /** Terms and style for every document, or null. */
  readonly wiki: string | null;
}

function text(value: unknown, name: string): string {
  if (typeof value !== "string" || value === "" || value.includes("\0")) throw new Error(`${name} must be a text`);
  return value;
}
function path(value: unknown, name: string): string {
  const found = text(value, name);
  if (!found.startsWith("/")) throw new Error(`${name} must be an absolute path`);
  return found;
}
function whole(value: unknown, name: string, most: number): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 1 || value > most)
    throw new Error(`${name} must be a whole number from 1 to ${String(most)}`);
  return value;
}
function amount(value: unknown, name: string): number {
  if (typeof value !== "number" || !Number.isFinite(value) || value <= 0) throw new Error(`${name} must be above 0`);
  return value;
}
function group(raw: Readonly<Record<string, unknown>>, name: keyof typeof AMOUNTS): Readonly<Record<string, unknown>> {
  const value = raw[name];
  const names: readonly string[] = AMOUNTS[name];
  if (!record(value) || Object.keys(value).some((key) => !names.includes(key)))
    throw new Error(`${name} must have only ${names.join(", ")}`);
  return value;
}

/** Text leaves only over TLS. Loopback is for a stand-in. */
function provider(value: unknown): string {
  const url = URL.parse(text(value, "provider"));
  if (url === null || url.username !== "" || url.password !== "" || url.search !== "" || url.hash !== "" ||
    !(url.protocol === "https:" || (url.protocol === "http:" && url.hostname === "127.0.0.1")))
    throw new Error("provider must be an https address");
  return url.href.replace(/\/$/, "");
}

/** What a person agreed to send text to. */
export function destination(settings: Settings): string {
  return new URL(settings.provider).host;
}

export function readSettings(file: string): Settings {
  let raw: unknown;
  try {
    raw = JSON.parse(readFileSync(file, "utf8"));
  } catch {
    throw new Error("the settings file cannot be read as JSON");
  }
  if (!record(raw)) throw new Error("the settings must be an object");
  const unknown = Object.keys(raw).find((name) => !FIELDS.includes(name));
  if (unknown !== undefined) throw new Error(`unknown setting ${unknown}`);
  const price = group(raw, "price");
  const limits = group(raw, "limits");
  return {
    provider: provider(raw["provider"]),
    model: text(raw["model"], "model"),
    price: {
      input: amount(price["input"], "price.input"),
      cachedInput: amount(price["cachedInput"], "price.cachedInput"),
      cacheWrite: amount(price["cacheWrite"], "price.cacheWrite"),
      output: amount(price["output"], "price.output"),
    },
    limits: {
      dailyUsd: amount(limits["dailyUsd"], "limits.dailyUsd"),
      monthlyUsd: amount(limits["monthlyUsd"], "limits.monthlyUsd"),
    },
    concurrency: whole(raw["concurrency"], "concurrency", 8),
    database: path(raw["database"], "database"),
    spending: path(raw["spending"], "spending"),
    max_database_mb: whole(raw["max_database_mb"], "max_database_mb", 4096),
    api_key_file: path(raw["api_key_file"], "api_key_file"),
    wiki: raw["wiki"] === null ? null : path(raw["wiki"], "wiki"),
  };
}

/** The key, or undefined with a reason that never quotes the file. Without one
 * nothing is translated, but what was deleted can still be erased. */
export function readKey(file: string): { readonly key: string } | { readonly why: string } {
  let handle: number;
  try {
    handle = openSync(file, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  } catch {
    return { why: "the key file cannot be opened" };
  }
  try {
    const { mode, size } = fstatSync(handle);
    // systemd gives its own copy to this user alone, with group bits for the access list.
    if ((mode & constants.S_IFMT) !== constants.S_IFREG || (mode & 0o037) !== 0 || size > 4096)
      return { why: "the key file is not a private regular file" };
    const key = readFileSync(handle, "utf8").trim();
    // The unit hands over this word when there is no file.
    return /^[\x21-\x7e]{20,}$/.test(key) ? { key } : { why: "the key file holds no key" };
  } finally {
    closeSync(handle);
  }
}
