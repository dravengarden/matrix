import type { ActorSnapshot } from "../types.ts";
import { proposeSupervision, type SupervisorInput, type SupervisorState } from "./supervisor.ts";

export default {
  async fetch(request: Request): Promise<Response> {
    const { pathname } = new URL(request.url);
    if (pathname === "/healthz") return new Response("ok");
    if (request.method !== "POST" || pathname !== "/transition") {
      return new Response(null, { status: 400 });
    }
    try {
      const { snapshot, op_id, input } = (await request.json()) as {
        snapshot: ActorSnapshot<SupervisorState | null>;
        op_id: string;
        input: SupervisorInput;
      };
      return new Response(JSON.stringify(proposeSupervision(snapshot, op_id, input)));
    } catch {
      return new Response(null, { status: 422 });
    }
  },
};
