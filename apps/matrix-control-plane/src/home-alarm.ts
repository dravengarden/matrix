// The alarms of Matrix as they stand in a report. The reporter uses the same checks before it
// sends them, so no other text can leave the Home.

import { ALARM_STATES, type AlarmState, PRIORITIES, type Priority } from "./alarm";
import { type Fields, hasExactly, isCount, isFields, isOneOf, isTime } from "./values";

// The last word of each list stands for one that a newer Matrix has and this program not.
const KINDS = ["work_held", "writer_stuck", "domain_unavailable", "unknown"] as const;
export type HomeAlarmKind = (typeof KINDS)[number];

const REASONS = [
  "lane",
  "new_actors",
  "home",
  "prompts",
  "attempts",
  "failed_turns",
  "starts",
  "slow",
  "writer_stuck",
  "holds_unavailable",
  "machines_unavailable",
  "other",
] as const;
export type HomeAlarmReason = (typeof REASONS)[number];

const WORK = ["waits", "slowed", "counted", "unknown"] as const;
export type HomeAlarmWork = (typeof WORK)[number];

const TARGETS = ["home", "session", "lane"] as const;

/** One state of an incident counts once, however often it comes. */
export interface StoredAlarm {
  readonly incident: string;
  readonly state: AlarmState;
}

export interface HomeAlarm extends StoredAlarm {
  readonly priority: Priority;
  /** These three are plain words here, and get their meaning only in the cloud. */
  readonly kind: string;
  readonly reason: string;
  readonly work: string;
  readonly target: { readonly type: (typeof TARGETS)[number]; readonly alias: string };
  readonly pending: number;
  readonly opened_at: string;
  readonly at: string;
}

/** null: the reporter could not read them, which is never the same as none. */
export type HomeAlarms = {
  /** False: Matrix cannot read its ledger, so some may be missing. */
  readonly complete: boolean;
  /**
   * The running Matrix has written to its ledger, and has no alarm of its own about that. So
   * a `writer_stuck` of an earlier one is over.
   */
  readonly writer_works: boolean;
  /** Time on the Home, unchanged by a retry or correction of the reporter clock. */
  readonly written_at_ms?: number;
  /** How many the list leaves out. */
  readonly more: number;
  /** How many were left out because they have a wrong form. */
  readonly broken: number;
  readonly entries: readonly HomeAlarm[];
} | null;

const ENTRY_KEYS = [
  "incident",
  "state",
  "priority",
  "kind",
  "reason",
  "work",
  "target",
  "pending",
  "opened_at",
  "at",
];

function isWord(value: unknown): value is string {
  return typeof value === "string" && /^[a-z][a-z_]{0,31}$/.test(value);
}

function isIncident(value: unknown): value is string {
  return typeof value === "string" && /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(value);
}

function isTarget(value: unknown): value is HomeAlarm["target"] {
  if (!isFields(value) || !hasExactly(value, ["type", "alias"])) return false;
  const { type, alias } = value;
  return isOneOf(type, TARGETS) && typeof alias === "string" && /^\d{1,19}$/.test(alias);
}

export function readStored(value: unknown): StoredAlarm | null {
  if (!isFields(value)) return null;
  const { incident, state } = value;
  return isIncident(incident) && isOneOf(state, ALARM_STATES) ? { incident, state } : null;
}

export function readEntry(value: unknown): HomeAlarm | null {
  const stored = readStored(value);
  if (stored === null || !isFields(value) || !hasExactly(value, ENTRY_KEYS)) return null;
  const { priority, kind, reason, work, target, pending, opened_at, at } = value;
  if (!isOneOf(priority, PRIORITIES) || !isWord(kind) || !isWord(reason) || !isWord(work)) {
    return null;
  }
  if (!isTarget(target) || !isCount(pending) || !isTime(opened_at) || !isTime(at)) return null;
  return { ...stored, priority, kind, reason, work, target, pending, opened_at, at };
}

const UNREADABLE = {
  complete: true,
  writer_works: false,
  more: 0,
  broken: 1,
  entries: [],
} as const;
const LIST_KEYS = ["complete", "writer_works", "more", "broken", "entries"];

/** What is wrong is counted in `broken`, and the rest still counts. */
export function readHomeAlarms(value: unknown): HomeAlarms {
  if (value === null) return null;
  if (!isFields(value)) return UNREADABLE;
  const stamped = Object.hasOwn(value, "written_at_ms");
  if (!hasExactly(value, stamped ? [...LIST_KEYS, "written_at_ms"] : LIST_KEYS)) {
    return UNREADABLE;
  }
  const { complete, writer_works, written_at_ms, more, broken, entries } = value;
  if (stamped && !isCount(written_at_ms)) return UNREADABLE;
  if (typeof complete !== "boolean" || typeof writer_works !== "boolean") return UNREADABLE;
  if (!isCount(more) || !isCount(broken)) return UNREADABLE;
  if (!Array.isArray(entries)) return UNREADABLE;
  const good = entries.map(readEntry).filter((entry) => entry !== null);
  const wrong = broken + entries.length - good.length;
  const list = { complete, writer_works, more, broken: wrong, entries: good };
  return isCount(written_at_ms) ? { ...list, written_at_ms } : list;
}

/** The meaning of the plain words. */
export function causeOf({ kind, reason, work }: HomeAlarm) {
  return {
    kind: isOneOf(kind, KINDS) ? kind : "unknown",
    reason: isOneOf(reason, REASONS) ? reason : "other",
    work: isOneOf(work, WORK) ? work : "unknown",
  } as const;
}

/** An entry of the file that Matrix writes, without what the cloud knows itself. */
export function entryOfFile(alarm: Fields): HomeAlarm | null {
  const { incident, state, priority, kind, reason, work, target, counts, opened_at, at } = alarm;
  const pending = isFields(counts) ? counts["pending"] : undefined;
  return readEntry({
    incident,
    state,
    priority,
    kind,
    reason,
    work,
    target,
    pending,
    opened_at,
    at,
  });
}
