import { SERVICE_LATER } from "./serviceFunctions";

export type Notices = "later" | "unable" | "install" | "denied" | "away" | "other" | "off" | "on";
export type NoticeChoices = Record<"input" | "error" | "completed", boolean>;
interface ServiceNotices {
  preferences(): Promise<NoticeChoices | undefined>;
  select(wish: NoticeChoices): Promise<boolean>;
  read(): Promise<Notices>;
  /** Has to be called from the press, or the browser asks for nothing. */
  change(tag: "subscribe" | "remove"): Promise<"done" | "unclear" | "failed">;
}
/** Set by the adapter of the new Matrix. */
export const serviceNotices = (): ServiceNotices | undefined =>
  (globalThis as { matrixNotices?: ServiceNotices }).matrixNotices;

/** Why the switch cannot be used now. */
export const NOTICES_HELD: Partial<Record<Notices, string>> = {
  later: SERVICE_LATER,
  unable: "This browser cannot receive notifications",
  install:
    "On iPhone and iPad only the installed app receives notifications. Use Share, then Add to Home Screen, and turn them on there.",
  denied:
    "Notifications of Matrix are blocked on this device. Allow them in the settings of the device or browser, then come back.",
  away: "Connection problem: the new Matrix did not answer. Open this page again when it is back.",
  other:
    "This browser already receives notifications from another sender. Its subscription has been kept.",
};
