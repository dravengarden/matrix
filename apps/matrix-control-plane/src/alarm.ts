// The alarm interface of Matrix, version 1. Producers fill it with closed words and
// numbers only. A receiver turns it into sentences and decides how the owner hears it.

import type { HomeAlarmKind, HomeAlarmReason, HomeAlarmWork } from "./home-alarm";

export const PRIORITIES = ["P1", "P2", "P3"] as const;
export type Priority = (typeof PRIORITIES)[number];

export const ALARM_STATES = ["opened", "resolved"] as const;
export type AlarmState = (typeof ALARM_STATES)[number];

/** What this program finds out itself. */
export type OwnCause =
  | { readonly kind: "home_silent"; readonly reason: "no_report" | "never_reported" }
  | { readonly kind: "matrix_not_answering"; readonly reason: "failing" | "unreachable" }
  | { readonly kind: "alarms_unreadable"; readonly reason: "no_list" | "broken_list" };

/** What Matrix says about itself, see `home-alarm.ts`. */
export type AlarmCause =
  | OwnCause
  | {
      readonly kind: HomeAlarmKind;
      readonly reason: HomeAlarmReason;
      readonly work: HomeAlarmWork;
    };

export type Alarm = AlarmCause & {
  readonly v: 1;
  /** One for each change of state. A receiver drops an ID that it has already accepted. */
  readonly id: string;
  /** The same for "opened" and "resolved". */
  readonly incident: string;
  readonly home: string;
  readonly priority: Priority;
  readonly state: AlarmState;
  /** Of a session or a lane, the alias is a number that says nothing outside its Home. */
  readonly target: { readonly type: "home" | "session" | "lane"; readonly alias: string };
  readonly counts: Readonly<Record<string, number>>;
  readonly opened_at: string;
  readonly at: string;
};

/**
 * "accepted": the receiver has stored the alarm and it is no longer owed.
 * "retry": not reached or busy. "refused": it does not want this alarm, which is a
 * mistake in code or settings. Both stay owed; a refused one is tried less often.
 */
export type Delivery = "accepted" | "retry" | "refused";

export interface Receiver {
  deliver(alarm: Alarm): Promise<Delivery>;
}
