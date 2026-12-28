import type { T_RecordPage } from "../crates/service/contract.generated.ts";
import type { Service } from "./service.ts";

const conflict = (reason: string): Response => new Response(reason, { status: 409 });

/** Only the initial gesture may stop a turn. Wait for terminal evidence
 * before asking for a reload. A lost answer never causes a second stop. */
export async function reload(
  service: Service,
  session: string,
  confirm: boolean,
  current: string | undefined,
  history: () => Promise<T_RecordPage>,
): Promise<Response> {
  const operation = "c-" + crypto.randomUUID();
  if (confirm) {
    if (!current) return conflict("Open the running conversation and check the turn before stopping.");
    const stopped = await service.command({ tag: "stop", session, operation: "s-" + operation, prompt: current });
    if (stopped.tag !== "ok" || stopped.response.tag !== "accepted")
      return conflict("Stop was not confirmed. Check the conversation before reloading.");
    let ended = false;
    for (let step = 0; step < 20; step++) {
      const latest = await history();
      if (latest.summary.queued > 0) return conflict("Check the waiting prompts before reloading.");
      if (latest.summary.activity === "idle") {
        ended = true;
        break;
      }
      await new Promise<void>((resolve) => setTimeout(resolve, 250));
    }
    if (!ended) return conflict("Still waiting for the turn to end. Check the conversation.");
  }
  const answer = await service.command({ tag: "hibernate", session, operation, reload: true });
  if (answer.tag === "refused") return conflict(answer.reason.replace(/^not accepted: /, ""));
  if (answer.tag === "ok" && answer.response.tag === "stored" &&
      answer.response.session === session && answer.response.operation === operation)
    return new Response(null, { status: 202 });
  return new Response("Reload unconfirmed. Check the session before trying again.", { status: 503 });
}
