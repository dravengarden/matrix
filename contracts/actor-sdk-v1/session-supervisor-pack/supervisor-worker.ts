import type { HostRequest, ActorSnapshot } from "../types.ts";
import { proposeSupervision, type SupervisorInput, type SupervisorState } from "./supervisor.ts";

type TransitionRequest = {
  readonly snapshot: ActorSnapshot<SupervisorState | null>;
  readonly op_id: string;
  readonly input: SupervisorInput;
};

export default {
  async fetch(request: HostRequest<TransitionRequest>): Promise<Response> {
    const { pathname } = new URL(request.url);
    if (pathname === "/healthz") return new Response("ok");
    if (request.method !== "POST" || pathname !== "/transition") {
      return new Response(null, { status: 400 });
    }
    try {
      const { snapshot, op_id, input } = await request.json();
      return new Response(JSON.stringify(proposeSupervision(snapshot, op_id, input)));
    } catch {
      return new Response(null, { status: 422 });
    }
  },
};
