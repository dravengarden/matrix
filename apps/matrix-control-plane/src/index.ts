import type { Fleet } from "./fleet";
import { type GateSettings, handle } from "./gate";

export { Fleet } from "./fleet";

interface Env extends GateSettings {
  readonly FLEET: DurableObjectNamespace<Fleet>;
}

export default {
  fetch(request, env): Promise<Response> {
    return handle(request, env, (report) => env.FLEET.getByName("fleet").report(report));
  },

  async scheduled(_controller, env): Promise<void> {
    await env.FLEET.getByName("fleet").look();
  },
} satisfies ExportedHandler<Env>;
