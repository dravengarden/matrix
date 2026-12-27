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

export function openMain(path: string | undefined): void {
  if (path === undefined || path === "") throw new Error("Missing GUI entry.");
  const src = new URL(path, location.href);
  if (src.origin !== location.origin || !src.pathname.endsWith(".js"))
    throw new Error("Invalid GUI entry.");
  const script = document.createElement("script");
  script.type = "module";
  script.src = src.href;
  document.head.append(script);
}

// Same handshake as the joined GUI (web/src/authNavigation.ts, c8761111a4).
// An old shell may still intercept a navigation until its worker updates.
async function mayNavigate(): Promise<boolean> {
  const worker = navigator.serviceWorker?.controller;
  if (worker === null || worker === undefined) return true;
  const channel = new MessageChannel();
  try {
    return await new Promise<boolean>((resolve) => {
      const timeout = setTimeout(() => resolve(false), 2000);
      channel.port1.onmessage = (event: MessageEvent<unknown>) => {
        clearTimeout(timeout);
        resolve(
          worker === navigator.serviceWorker.controller &&
            record(event.data) &&
            event.data["ready"] === true,
        );
      };
      worker.postMessage({ type: "matrix.auth-navigation" }, [channel.port2]);
    });
  } finally {
    channel.port1.close();
  }
}

export function locked(signedOut: boolean): void {
  if (document.querySelector("dialog[data-service-lock]") !== null) return;
  const dialog = document.createElement("dialog");
  dialog.dataset["serviceLock"] = "";
  dialog.oncancel = (event) => event.preventDefault();
  const reason = document.createElement("p");
  reason.textContent = signedOut
    ? "Sign in to open your sessions."
    : "Sessions could not be opened. Your saved work is still on this device.";
  const button = document.createElement("button");
  button.textContent = signedOut ? "Sign in" : "Reload";
  button.onclick = () => {
    if (!signedOut) {
      location.reload();
      return;
    }
    button.disabled = true;
    mayNavigate()
      .then((ok) => {
        if (ok) location.assign("/auth/sign-in");
        else {
          reason.textContent = "The app needs an update. Reload and try signing in again.";
          button.disabled = false;
          navigator.serviceWorker
            .getRegistration()
            .then((reg) => reg?.update())
            .catch(() => undefined);
        }
      })
      .catch(() => {
        button.disabled = false;
      });
  };
  dialog.append(reason, button);
  document.body.append(dialog);
  dialog.showModal();
}

const valid = (id: unknown): id is string =>
  typeof id === "string" && !id.startsWith("n-") && /^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/.test(id);
export function deviceRows(saved: readonly Json[]): Json[] {
  const rows = new Map<string, Json>();
  for (const row of saved) if (valid(row["id"])) rows.set(row["id"], row);
  return [...rows].map(([id, row]) => ({
    ...row,
    status: "exited",
    title:
      "Device copy · " +
      (typeof row["title"] === "string" && row["title"] !== "" ? row["title"] : id),
    history_unavailable: "Device copy · read only",
  }));
}
