// The page owns the version selection. Only a target from its last catalog
// reading can be changed. Never retry a write, including after verification.
import { array, record } from "../crates/service/contract.generated.ts";
import { decodeExtensionAction, Refusal } from "../crates/service/account/contract.generated.ts";
import type { Call } from "./service.ts";

const root = "/v1/extension-management";
const denied = () => new Response("Refresh the extension catalog before trying again.", { status: 409 });

export function extensionTarget(raw: unknown, id: string): boolean {
  if (!record(raw) || !record(raw["extensionMachines"])) return false;
  const machine = raw["extensionMachines"][id];
  return record(machine) && record(machine["targets"]) && Object.keys(machine["targets"]).length > 0;
}

export function extensionInventory(raw: unknown, id: string): Record<string, unknown> {
  if (!record(raw) || !record(raw["extensionMachines"])) return {};
  const machine = raw["extensionMachines"][id];
  if (!record(machine) || !array(machine["plugins"]) || !record(machine["targets"])) return {};
  const targets = machine["targets"];
  const admitted = Object.keys(targets).length > 0;
  return {
    plugins: machine["plugins"],
    platform: machine["platform"], architecture: machine["architecture"],
    ...(admitted && record(machine["plugin_contracts"]) ? { plugin_contracts: machine["plugin_contracts"] } : {}),
  };
}

export class ExtensionManagement {
  #machines: Record<string, unknown> = {};
  #revision = 0;

  clear(): void {
    this.#revision++;
    this.#machines = {};
  }

  async answer(request: Request, call: Call, publish: (machines: unknown) => void, providers: readonly unknown[] = [], hosts: readonly unknown[] = []): Promise<Response | undefined> {
    const path = new URL(request.url).pathname;
    const init = { signal: request.signal, cache: "no-store", redirect: "error" } as const;
    if (request.method === "GET" && path === "/api/plugins") {
      const revision = ++this.#revision;
      this.#machines = {};
      const response = await call(root, init);
      if (!response.ok) return response;
      const data: unknown = await response.json();
      if (revision !== this.#revision || !record(data) || !array(data["plugins"]) || !record(data["machines"])) return denied();
      this.#machines = data["machines"];
      publish(this.#machines);
      return Response.json({ plugins: data["plugins"], providers, authentications: [],
        authentication_executors: [], platform: { hosts } });
    }
    const match = /^\/api\/machines\/([a-zA-Z0-9_-]+)\/plugins\/([a-zA-Z0-9_-]+)(?:\/(uninstall-plan|uninstall|lifecycle-history))?$/.exec(path);
    if (match === null) return undefined;
    const [, machine, plugin, action = "install"] = match;
    if (machine === undefined || plugin === undefined) return denied();
    const address = root + "/" + machine + "/" + plugin + "/";
    if (action === "lifecycle-history" && request.method === "GET") return call(address + "history", init);
    const revision = this.#revision;
    const meta = this.#machines[machine];
    if (!record(meta) || !record(meta["targets"]) || request.method !== "POST" || action === "lifecycle-history") return denied();
    const target = meta["targets"][plugin];
    if (typeof target !== "string") return denied();
    const body: unknown = request.body === null ? null : await request.json();
    if (revision !== this.#revision) return denied();
    if (action === "uninstall-plan" ? body !== null : !record(body)) return denied();
    const change = decodeExtensionAction({ target, ...(action === "install" ? { install: body } :
      action === "uninstall" ? { removal: body } : {}) });
    if (change instanceof Refusal) return denied();
    const result = await call(address + action, {
      ...init, method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(change),
    });
    if (result.status === 428 && await globalThis.matrixAsk?.({
      title: "Verify with Cardea", text: "Sign in again, then choose the extension action again.",
      confirm: "Continue to Cardea", cancel: "Cancel", signal: request.signal,
    }) === true) window.location.assign("/auth/sign-in");
    return result;
  }
}
