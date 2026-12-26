import type { Receiver } from "./alarm";
import { hermesReceiver, logReceiver, type Send } from "./receivers";
import { isNodeId } from "./report";
import { hasExactly, isCount, isFields, isOneOf, parseJson } from "./values";

/** Settings of a deployment. All values are strings or missing until they are checked. */
export interface SettingsSource {
  /** JSON: node ID to its public key (P-256, uncompressed point, base64url). */
  readonly NODES?: unknown;
  /** "hermes" or "log". There is no default: silence must never be a surprise. */
  readonly RECEIVER?: unknown;
  readonly HERMES_URL?: unknown;
  readonly HERMES_TOKEN?: unknown;
  /** JSON, only for tests with the real runtime. */
  readonly TIMING?: unknown;
}

export interface Timing {
  readonly late_ms: number;
  readonly silent_ms: number;
  /** How long Matrix has to fail its health check before the alarm. */
  readonly matrix_ms: number;
  /** How long the alarms of Matrix have to be unreadable before that is an alarm. */
  readonly list_ms: number;
  /** How long all has to be good before an alarm ends. */
  readonly steady_ms: number;
  readonly max_skew_ms: number;
  readonly retry_ms: number;
}

const MINUTE = 60_000;
export const TIMING: Timing = {
  late_ms: 3 * MINUTE,
  silent_ms: 15 * MINUTE,
  matrix_ms: 3 * MINUTE,
  list_ms: 10 * MINUTE,
  steady_ms: 5 * MINUTE,
  max_skew_ms: 5 * MINUTE,
  retry_ms: MINUTE / 2,
};

export const RECEIVERS = ["hermes", "log"] as const;
export type ReceiverName = (typeof RECEIVERS)[number];

export function receiverName(source: SettingsSource): ReceiverName {
  if (!isOneOf(source.RECEIVER, RECEIVERS)) throw new Error("RECEIVER is not hermes or log");
  return source.RECEIVER;
}

export type NodeKeys = ReadonlyMap<string, string>;

export function nodeKeys(source: SettingsSource): NodeKeys {
  const value = typeof source.NODES === "string" ? parseJson(source.NODES) : undefined;
  if (!isFields(value)) throw new Error("NODES is not a JSON object");
  const keys = new Map<string, string>();
  for (const [node, key] of Object.entries(value)) {
    if (!isNodeId(node) || typeof key !== "string" || !/^B[\w-]{86}$/.test(key)) {
      throw new Error("NODES has a wrong entry");
    }
    keys.set(node, key);
  }
  if (keys.size === 0 || new Set(keys.values()).size !== keys.size) {
    throw new Error("NODES needs at least one node, and a different key for each");
  }
  return keys;
}

export function timing(source: SettingsSource): Timing {
  if (source.TIMING === undefined) return TIMING;
  const value = typeof source.TIMING === "string" ? parseJson(source.TIMING) : undefined;
  if (!isFields(value) || !hasExactly(value, Object.keys(TIMING))) throw new Error("bad TIMING");
  const { late_ms, silent_ms, matrix_ms, list_ms, steady_ms, max_skew_ms, retry_ms } = value;
  if (
    !isCount(late_ms) ||
    !isCount(silent_ms) ||
    !isCount(matrix_ms) ||
    !isCount(list_ms) ||
    !isCount(steady_ms) ||
    !isCount(max_skew_ms) ||
    !isCount(retry_ms)
  ) {
    throw new Error("bad TIMING");
  }
  return { late_ms, silent_ms, matrix_ms, list_ms, steady_ms, max_skew_ms, retry_ms };
}

/** A complete https URL without a user in it, or null. */
export function httpsUrl(value: unknown): string | null {
  const url = typeof value === "string" ? URL.parse(value) : null;
  if (url === null || url.protocol !== "https:") return null;
  return url.username === "" && url.password === "" ? url.href : null;
}

export function receiver(source: SettingsSource, name: ReceiverName, send: Send): Receiver {
  if (name === "log") return logReceiver;
  const url = httpsUrl(source.HERMES_URL);
  const token = source.HERMES_TOKEN;
  if (url === null) throw new Error("bad HERMES_URL");
  if (typeof token !== "string" || token === "") throw new Error("HERMES_TOKEN is missing");
  return hermesReceiver(url, token, send);
}
