// A command that certainly never started, in the words of Antigravity.
import { array, record } from "../crates/service/contract.generated.ts";

// Its own sandbox could not start, and the command would have run inside it.
// This must be the whole result: another failure may come from a command that
// ran, and a longer text may be the output of one.
const NEVER =
  /^(?:(?:Created|Completed) At: [^\n]*\n)*(?:Encountered error in step execution: )?Command failed to run: connecting to sandbox server\b[^\n]*\bsandbox setup: exec \/proc\/self\/exe: [^\n]*\s*$/u;

/** Every text of a result. Undefined when it holds anything else, such as an
 * exit code, a terminal or a field nobody here knows. */
function texts(value: unknown, depth = 0): string[] | undefined {
  if (value === undefined || value === null) return [];
  if (typeof value === "string") return [value];
  if (depth > 8) return undefined;
  if (array(value)) {
    const all = value.map((item) => texts(item, depth + 1));
    return all.includes(undefined) ? undefined : all.flatMap((item) => item ?? []);
  }
  if (!record(value)) return undefined;
  const { type, ...rest } = value;
  if (type !== undefined && type !== "content" && type !== "text") return undefined;
  const keys = Object.keys(rest);
  return keys.every((key) => key === "output" || key === "text" || key === "content")
    ? texts(Object.values(rest), depth + 1)
    : undefined;
}

/** Antigravity reports such a command as completed. In any doubt it stays as
 * reported: a command that ran, or may have run, is never changed here. */
export function neverRan(provider: string | undefined, update: Record<string, unknown>): boolean {
  if (provider !== "antigravity" || update["status"] !== "completed") return false;
  const kind = update["sessionUpdate"];
  if (kind !== "tool_call_update" && kind !== "tool_call") return false;
  if (update["kind"] !== undefined && update["kind"] !== "execute") return false;
  const all = texts([update["rawOutput"], update["content"]]);
  return all !== undefined && all.length > 0 && all.every((text) => NEVER.test(text));
}
