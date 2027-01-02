// Retired sessions are a projection, never a replacement for the joined
// shelf. Only a binding witnessed during joined use can reopen a dataset.
import { array, record } from "../crates/service/contract.generated.ts";
import { Saved } from "./shelf.ts";
import type { Json } from "./wire.ts";

const schema = "dravengarden.cowboy.product-sync-dataset/v1";
export function validDataset(row: unknown, user: unknown): row is Json {
  if (
    !record(row) ||
    row["schema"] !== schema ||
    row["user_id"] !== user ||
    typeof row["user_id"] !== "string" ||
    !/^[A-Za-z0-9_-]{1,128}$/.test(row["user_id"]) ||
    typeof row["dataset_id"] !== "string" ||
    !/^dataset-[0-9a-f]{64}$/.test(row["dataset_id"]) ||
    row["database_version"] !== 2 ||
    row["outbox_contract"] !== "atomic-delta-v1"
  )
    return false;
  return true;
}
type Store = Pick<Storage, "getItem" | "setItem" | "length" | "key">;
export async function deviceDataset(storage: Store, person: string): Promise<Json> {
  let match: Json | undefined;
  for (let i = 0; i < storage.length; i++) {
    const key = storage.key(i);
    if (key === null || !key.startsWith("matrix.boot.")) continue;
    const pair: unknown = JSON.parse(key.slice("matrix.boot.".length));
    if (!array(pair) || pair[1] !== "/api/sync/dataset") continue;
    const row: unknown = JSON.parse(storage.getItem(key) ?? "null");
    if (!validDataset(row, pair[0])) continue;
    const shelf = new Saved(storage, JSON.stringify([row["user_id"], row["dataset_id"]]));
    if (shelf.load("person") !== person) continue;
    if (match !== undefined) throw new Error("More than one matching device dataset.");
    match = row;
  }
  if (match !== undefined) return match;
  // A new browser has no earlier dataset. Use a stable, person-specific
  // local namespace without putting a sign-in subject in the public GUI.
  const digest = await crypto.subtle.digest(
    "SHA-256",
    new TextEncoder().encode("matrix.gui.off:" + person),
  );
  const hex = Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
  return {
    schema,
    dataset_id: "dataset-" + hex,
    user_id: "local-" + hex,
    database_version: 2,
    outbox_contract: "atomic-delta-v1",
  };
}

// The old proof module is never installed in this build. Only the local
// socket facade consumes this marker. No server receives it.
export function localTransport(): void {
  Object.assign(globalThis, {
    CowboyDeviceProof: {
      proof: () => Promise.resolve("local"),
      install: () => undefined,
      resetChallenge: () => undefined,
      clearChallengeCooldown: () => undefined,
    },
  });
}

/** The installed app asks the browser not to clear its copies when space runs
 *  short. A page in a tab does not ask, because some browsers show a question. */
export function keepStorage(): void {
  if (globalThis.matchMedia?.("(display-mode: standalone)").matches)
    navigator.storage?.persist?.().catch(() => undefined);
}

/** Starts the unchanged bundle. The shell's own recovery sees a failed load. */
export function openMain(path: string | undefined, integrity?: string): void {
  if (path === undefined || path === "") throw new Error("Missing GUI entry.");
  const src = new URL(path, location.href);
  if (src.origin !== location.origin || !src.pathname.endsWith(".js"))
    throw new Error("Invalid GUI entry.");
  const script = document.createElement("script");
  script.type = "module";
  if ((integrity != null && integrity !== "")) {
    script.integrity = integrity;
    script.crossOrigin = "anonymous";
  }
  script.src = src.href;
  document.head.append(script);
}

const old = (id: unknown): id is string =>
  typeof id === "string" && !id.startsWith("n-") && /^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/.test(id);
export function deviceRows(saved: readonly Json[]): Json[] {
  return saved.flatMap((row) => {
    const { id, title } = row;
    if (!old(id)) return [];
    return [
      {
        ...row,
        status: "exited",
        title: "Device copy · " + (typeof title === "string" && title !== "" ? title : id),
        history_unavailable: "Device copy · read only",
      },
    ];
  });
}
