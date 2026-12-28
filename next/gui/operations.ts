import { decodeSettingsSnapshot, Refusal } from "../crates/service/account/contract.generated.ts";
import { upgrades } from "./upgrades.ts";
import type { Call } from "./service.ts";

export async function operationalRead(request: Request, call: Call): Promise<Response | undefined> {
  if (request.method !== "GET") return undefined;
  const url = new URL(request.url);
  const path = url.pathname;
  const read = async (name: string) => {
    const response = await call("/v1/settings/" + name, {
      signal: request.signal, redirect: "error", cache: "no-store",
    });
    if (!response.ok) throw new Error("Unavailable");
    const data = decodeSettingsSnapshot(await response.json());
    if (data instanceof Refusal) throw new Error("Invalid snapshot");
    return data;
  };
  if (path === "/api/upgrades/overview") return upgrades(await read("upgrades"), Date.now());
  return undefined;
}
