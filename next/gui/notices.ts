// What the service itself sends to a session: another session finished, or a
// call ended. The service keeps the operation prefix for itself, but the words
// must fit too. The old page already has a view for each of the two.
import type { T_Entry, T_Id } from "../crates/service/contract.generated.ts";

const PREFIX = "notice:";
const CALL = /^Call (\S+)(?: \((.*)\))? ended: (.+?)\. Read it with /s;
const WATCH = /^\[Matrix\] (?:Session |Your message |Reminder: session |\d+ watched sessions finished:)/;

type Recorded = Pick<T_Entry, "prompt" | "text" | "origin">;

/** No person wrote this entry. An older service names the origin of a call only,
 *  and leaves out the text of a delivered one. Its echo then decides. */
export const isNotice = (item: Recorded): boolean =>
  item.origin !== undefined || source(item.prompt, item.text) !== undefined ||
  (item.text === "" && item.prompt.startsWith(PREFIX));

/** The name the old page knows the origin of a notice by. */
export function source(prompt: T_Id | undefined, text: string): "managed_call" | "session_notice" | undefined {
  if (prompt?.startsWith(PREFIX) !== true) return;
  if (WATCH.test(text)) return "session_notice";
  return CALL.exec(text)?.[1] === prompt.slice(PREFIX.length) ? "managed_call" : undefined;
}

const STATES: ReadonlyMap<string, string> = new Map([
  ["finished", "completed"],
  ["stopped", "cancelled"],
  ["unclear, a person must look", "unclear"],
  ["a person must look", "needs_person"],
]);

/** The end of a call in the words the old page reads its one line from. */
export function callLine(text: string, title: string | undefined): string {
  return text.replace(CALL, (_all, id: string, own: string | undefined, state: string) => {
    const name = (own ?? title ?? "").trim();
    return "[Matrix] Managed call " + id + (name === "" ? "" : " (" + name + ")") + " finished: " + (STATES.get(state) ?? state) + ". Read it with ";
  });
}
