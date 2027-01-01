import { isTruthy, nonEmpty } from "./truth.ts";
import { offer } from "./recovery.ts";
import type { T_Summary } from "../crates/service/contract.generated.ts";
import { acknowledged, type Service } from "./service.ts";

const marker = "worker:missing:confirm:";
export function missingEnd(row?: {provider:string; issue?:{state:string;input_id:string} | undefined}): string | undefined {
  if (row == null || !["grok","deepseek-harness", "claude-deepseek","codex-deepseek","matrix-pi-openai","matrix-pi-deepseek"].includes(row.provider) ||
      row.issue?.state !== "held" || !row.issue.input_id.startsWith(marker)) return;
  return nonEmpty(row.issue.input_id.slice(marker.length)) ?? undefined;
}

export function watchMissingWorker(
  service: Pick<Service,"command">,
  current: () => string | undefined,
  read: (session: string) => T_Summary | undefined,
  changed: (session: string) => Promise<unknown>,
  tell: (text: string) => void,
): () => void {
  let hide: (() => void) | undefined;
  let live = true;
  let shown: string | undefined;
  const timer = setInterval(() => {
    const session = current();
    const end = isTruthy(session) ? missingEnd(read(session)) : undefined;
    const key = JSON.stringify([session, end]);
    if (key === shown) return;
    shown = key;
    hide?.();
    if ((session == null || session === "") || (end == null || end === "")) return;
    let busy = false;
    const valid = () => live && shown === key && current() === session && missingEnd(read(session)) === end;
    hide = offer("missing", { key, valid, async end() {
      if (busy || !valid()) return;
      busy = true;
      const operation = "end-" + crypto.randomUUID();
      try {
        const answer = await service.command({ tag:"end_anyway", session, operation, end_id:end });
        if (valid()) tell(acknowledged(answer,"accepted",session,operation) ? "Worker place released." :
          answer.tag === "refused" ? answer.reason : "Check the worker and capacity before continuing.");
        await changed(session);
      } catch {
        if (valid()) tell("Check the worker and capacity before continuing.");
      } finally {
        busy = false;
      }
    }});
  }, 400);
  return () => { live = false; clearInterval(timer); hide?.(); };
}
