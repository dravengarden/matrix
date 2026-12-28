import { SERVICE_LATER } from "./serviceFunctions";

export type Notices = "later" | "unable" | "away" | "other" | "off" | "on";
export interface NoticeChoices {
  readonly input: boolean;
  readonly error: boolean;
  readonly completed: boolean;
}
interface ServiceNotices {
  read(): Promise<Notices>;
  /** Has to be called from the press, or the browser asks for nothing. */
  change(tag: "subscribe" | "remove"): Promise<"done" | "unclear" | "failed">;
  /** What this browser gets while its notices are on. Undefined without a choice. */
  choices(): Promise<NoticeChoices | undefined>;
  /** False when the service did not confirm it. */
  choose(wish: NoticeChoices): Promise<boolean>;
}
/** Set by the adapter of the new Matrix. */
export const serviceNotices = (): ServiceNotices | undefined =>
  (globalThis as { matrixNotices?: ServiceNotices }).matrixNotices;

/** Why the switch cannot be used now. */
export const NOTICES_HELD: Partial<Record<Notices, string>> = {
  later: SERVICE_LATER,
  unable: "This browser cannot receive notifications",
  away: "Connection problem: the new Matrix did not answer. Open this page again when it is back.",
  other:
    "This browser already receives notifications from another sender. Its subscription has been kept.",
};
