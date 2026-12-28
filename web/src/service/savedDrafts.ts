import { joinedSession } from "../joinedSession";
import { heldReason } from "./serviceFunctions";

/** The new Matrix puts texts it kept without sending beside the drafts. Those
 * carry the reason and are no drafts: sending one again is a decision. */
interface Row {
  readonly retainedReason?: string;
}
const saved = (session: string) => heldReason("composer.drafts", session) === undefined;

export function savedDrafts<R extends Row>(session: string, rows: readonly R[]): readonly R[] {
  if (!joinedSession(session)) return rows;
  return saved(session) ? rows.filter((row) => row.retainedReason === undefined) : [];
}
export function keptRows<R extends Row>(session: string, rows: readonly R[]): readonly R[] {
  return saved(session) ? rows.filter((row) => row.retainedReason !== undefined) : rows;
}
