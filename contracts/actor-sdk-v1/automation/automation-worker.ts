import type { HostRequest, ActorSnapshot } from "../types.ts";
import { proposeAutomation } from "./automation.ts";
import type { AutomationInput } from "./input.ts";
import type { AutomationState, BodyState, IndexState } from "./state.ts";

type TransitionRequest = {
  readonly now_ms: number;
  readonly snapshot: ActorSnapshot<AutomationState | IndexState | BodyState | null>;
  readonly op_id: string;
  readonly input: AutomationInput;
};

export default {
  async fetch(request: HostRequest<TransitionRequest>): Promise<Response> {
    const { pathname } = new URL(request.url);
    if (pathname === "/healthz") return new Response("ok");
    if (request.method !== "POST" || pathname !== "/transition")
      return new Response(null, { status: 400 });
    try {
      const { now_ms, snapshot, op_id, input } = await request.json();
      return new Response(JSON.stringify(proposeAutomation(snapshot, op_id, input, now_ms)));
    } catch {
      return new Response(null, { status: 422 });
    }
  },
};
