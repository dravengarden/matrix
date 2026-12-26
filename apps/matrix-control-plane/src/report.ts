import { type HomeAlarms, readHomeAlarms, type StoredAlarm } from "./home-alarm";
import { hasExactly, isCount, isFields, isOneOf, parseJson } from "./values";

export const REPORT_PATH = "/v1/report";
export const SIGNATURE_HEADER = "x-matrix-signature";
export const MAX_REPORT_BYTES = 8 * 1024;

/** What the health check of Matrix said, separate from the Home being alive. */
export const MATRIX_ANSWERS = ["ok", "failing", "unreachable"] as const;
export type MatrixAnswer = (typeof MATRIX_ANSWERS)[number];

/** The closed list of health numbers. */
export const HEALTH_KEYS = ["uptime_s", "load1_milli", "mem_free_mib", "disk_free_mib"] as const;
export type Health = Readonly<Record<(typeof HEALTH_KEYS)[number], number>>;

export interface Report {
  readonly v: 1;
  /** An alias such as "home-1", never a host name. */
  readonly node: string;
  readonly seq: number;
  readonly sent_at_ms: number;
  /** Commit of the running Matrix release, or null if the host does not know it. */
  readonly release: string | null;
  readonly matrix: MatrixAnswer;
  readonly health: Health;
  /**
   * What Matrix still has to tell the owner. Missing: a reporter that knows no alarms, or
   * one that does not know yet whether this control plane takes them.
   */
  readonly alarms?: HomeAlarms;
}

export type ReportAnswer =
  | {
      readonly accepted: true;
      readonly state: NodeState;
      /** That it is here says that alarms are taken. An older control plane has none. */
      readonly alarms: { readonly v: 1; readonly stored: readonly StoredAlarm[] };
    }
  | { readonly accepted: false; readonly reason: "clock"; readonly now_ms: number }
  | { readonly accepted: false; readonly reason: "replay"; readonly last_seq: number };

/** "expected": in the settings, no report yet, and not long enough to be silent. */
export const NODE_STATES = ["expected", "healthy", "late", "silent", "back"] as const;
export type NodeState = (typeof NODE_STATES)[number];

const REPORT_KEYS = ["v", "node", "seq", "sent_at_ms", "release", "matrix", "health"];

export function isNodeId(value: unknown): value is string {
  return typeof value === "string" && /^[a-z][a-z0-9-]{0,31}$/.test(value);
}

function isHealth(value: unknown): value is Health {
  return isFields(value) && hasExactly(value, HEALTH_KEYS) && Object.values(value).every(isCount);
}

export function isRelease(value: unknown): value is string {
  return typeof value === "string" && /^[0-9a-f]{7,40}$/.test(value);
}

/**
 * An unknown field refuses the whole report, so nothing else can be sent. Only what is wrong
 * inside `alarms` does not: a Home with a broken list is still alive.
 */
export function parseReport(text: string): Report | null {
  const value = parseJson(text);
  if (!isFields(value)) return null;
  const listed = Object.hasOwn(value, "alarms");
  if (!hasExactly(value, listed ? [...REPORT_KEYS, "alarms"] : REPORT_KEYS)) return null;
  const { v, node, seq, sent_at_ms, release, matrix, health } = value;
  if (v !== 1 || !isNodeId(node) || !isCount(seq) || !isCount(sent_at_ms)) return null;
  if (release !== null && !isRelease(release)) return null;
  if (!isOneOf(matrix, MATRIX_ANSWERS) || !isHealth(health)) return null;
  const report: Report = { v, node, seq, sent_at_ms, release, matrix, health };
  return listed ? { ...report, alarms: readHomeAlarms(value["alarms"]) } : report;
}

/** The label keeps a signature from being valid for any other message of the same key. */
export function signedBytes(body: Uint8Array): Uint8Array<ArrayBuffer> {
  const label = new TextEncoder().encode(`matrix.control-plane.report.v1\n${REPORT_PATH}\n`);
  const joined = new Uint8Array(label.length + body.length);
  joined.set(label);
  joined.set(body, label.length);
  return joined;
}

/**
 * The number of a report is a time as well. Without an upper bound one wrong number would
 * lock the node out for ever; with it, time passes the number after `max_skew_ms`.
 */
export function clockAnswer(
  { sent_at_ms, seq }: Report,
  now: number,
  max_skew_ms: number,
): ReportAnswer | null {
  if (Math.abs(sent_at_ms - now) <= max_skew_ms && seq <= now + max_skew_ms) return null;
  return { accepted: false, reason: "clock", now_ms: now };
}
