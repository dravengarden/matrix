// A command that the service holds back until a person repeats it. Its text
// is safe. Nothing sends it by itself, so the button is the only way on. The
// page keeps its open conversation to itself, so the bar names the one it means.
import type { T_Summary } from "../crates/service/contract.generated.ts";
import type { Service } from "./service.ts";


const PREFIX = "unsent:";
export interface Held {
  readonly session: string;
  readonly input: string;
  readonly reason: string;
  readonly title: string;
}

export function unsent(row: T_Summary): Held | undefined {
  const issue = row.issue;
  return row.provider === "claude-code" && issue?.state === "held" && issue.input_id.startsWith(PREFIX)
    ? { session: row.session, input: issue.input_id, reason: issue.reason, title: row.title }
    : undefined;
}

/** One operation for one press. An unclear answer never presses again. */
export async function retry(service: Pick<Service, "command">, held: Held): Promise<string> {
  const operation = "r-" + crypto.randomUUID();
  const answer = await service.command({
    tag: "reevaluate",
    session: held.session,
    operation,
    input_id: held.input,
  });
  if (answer.tag === "refused") return answer.reason;
  return answer.tag === "ok" && answer.response.tag === "accepted"
    ? ""
    : "Retry unconfirmed. Check the conversation before you press again.";
}
