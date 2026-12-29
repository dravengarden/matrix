// A command that never started, in the words of its result.
import { array, record } from "../crates/service/contract.generated.ts";

const HEAD =
  /^(?:(?:Created|Completed) At: [^\n]*\n)*\s*(?:Encountered error in step execution: )?Command failed to run: /u;

function firstText(value: unknown, depth = 0): string | undefined {
  if (typeof value === "string") return value;
  if (depth > 4) return undefined;
  if (array(value)) return firstText(value[0], depth + 1);
  if (!record(value)) return undefined;
  return firstText(value["output"] ?? value["text"] ?? value["content"], depth + 1);
}

/** Antigravity reports a command that never started as completed, with the
 * reason as its whole result. After a command that ran, its exit code comes
 * first, so its own output cannot be taken for this. */
export function neverRan(update: Record<string, unknown>): boolean {
  const kind = update["sessionUpdate"];
  if ((kind !== "tool_call_update" && kind !== "tool_call") || update["status"] !== "completed") return false;
  if (typeof update["kind"] === "string" && update["kind"] !== "execute") return false;
  return [update["rawOutput"], update["content"]].some((value) => HEAD.test(firstText(value) ?? ""));
}
