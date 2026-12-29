import type { T_Summary } from "../crates/service/contract.generated.ts";
import { acknowledged, type Service } from "./service.ts";

const marker = "worker:missing:confirm:";
export function missingEnd(row?: {provider:string; issue?:{state:string;input_id:string} | undefined}): string | undefined {
  if (!row || !["grok","deepseek-harness","codex-deepseek","matrix-pi-openai"].includes(row.provider) ||
      row.issue?.state !== "held" || !row.issue.input_id.startsWith(marker)) return;
  return row.issue.input_id.slice(marker.length) || undefined;
}

export function watchMissingWorker(
  service: Pick<Service,"command">,
  current: () => string | undefined,
  read: (session: string) => T_Summary | undefined,
  changed: (session: string) => Promise<unknown>,
  tell: (text: string) => void,
): () => void {
  let button: HTMLButtonElement | undefined;
  let live = true;
  let shown: string | undefined;
  const timer = setInterval(() => {
    const session = current();
    const end = session && missingEnd(read(session));
    const key = end && JSON.stringify([session,end]);
    if (key === shown) return;
    shown = key;
    button?.remove();
    if (!session || !end) return;
    const valid = () => live && current() === session && missingEnd(read(session)) === end;
    const control = document.createElement("button");
    button = control;
    control.type = "button";
    control.textContent = "End anyway";
    control.style.cssText = "position:fixed;bottom:15%;right:5%;z-index:1200;padding:10px";
    control.onclick = async () => {
      if (control.disabled || !valid() ||
          !window.confirm("Has the operator verified that this worker has stopped? End anyway frees its place. Last output may be missing. Unknown prompts stay unknown. Do not resend them.") ||
          !valid()) return;
      control.disabled = true;
      const operation = "end-" + crypto.randomUUID();
      try {
        const answer = await service.command({ tag:"end_anyway", session, operation, end_id:end });
        if (valid()) tell(acknowledged(answer,"accepted",session,operation) ? "Worker place released." :
          answer.tag === "refused" ? answer.reason : "Check the worker and capacity before continuing.");
        await changed(session);
      } catch {
        if (valid()) tell("Check the worker and capacity before continuing.");
      } finally {
        control.disabled = false;
      }
    };
    document.body.append(control);
  }, 400);
  return () => { live = false; clearInterval(timer); button?.remove(); };
}
