// What waits for a person, as far as it is seen outside of the page: the number
// on the app icon and the notices this device still shows.
import { array, record } from "../crates/service/contract.generated.ts";
import type { Json } from "./wire.ts";

/** Where the GUI remembers the conversation of its tab. */
const OPEN = "matrix:tab-session";
interface Device {
  readonly badge?: ((count: number) => Promise<void>) | undefined;
  readonly notices: () => Promise<readonly Pick<Notification,"data"|"close">[]>;
  /** The conversation a person is looking at. */
  readonly looking: () => string | undefined;
}
const device: Device = {
  badge:
    typeof navigator !== "undefined" && "setAppBadge" in navigator
      ? (count) => navigator.setAppBadge(count)
      : undefined,
  notices: async () =>
    typeof navigator !== "undefined" && "serviceWorker" in navigator
      ? ((await (await navigator.serviceWorker.getRegistration())?.getNotifications()) ?? [])
      : [],
  looking: () =>
    document.visibilityState === "visible"
      ? (sessionStorage.getItem(OPEN) ?? undefined)
      : undefined,
};

export class Waiting {
  readonly #device: Device;
  readonly #rows = new Map<string, boolean>();
  #told: number | undefined;
  constructor(on: Device = device) {
    this.#device = on;
  }

  /** Follows the live list. The rows of a shelf say nothing about now. */
  take(message: Json): void {
    const { type, sessions, session } = message;
    if (type === "sessions" && array(sessions) && message["partial"] !== true) {
      this.#rows.clear();
      for (const row of sessions) this.#row(row);
    } else if (type === "session_updated") this.#row(session);
    else return;
    this.show().catch(() => undefined);
  }
  #row(row: unknown): void {
    if (!record(row) || typeof row["id"] !== "string") return;
    const waits = record(row["attention"]) && row["trashed_at_ms"] === undefined;
    this.#rows.set(row["id"], waits);
  }

  /** Counts again and takes back the notices that are settled or being read. */
  async show(): Promise<void> {
    if (this.#rows.size === 0) return;
    const count = [...this.#rows.values()].filter(Boolean).length;
    // The worker writes the number too, so an open page repeats its own.
    this.#told = count;
    await this.#device.badge?.(count).catch(() => undefined);
    const looking = this.#device.looking();
    for (const notice of await this.#device.notices()) {
      if (this.#told !== count) return;
      const data: unknown = notice.data;
      if (!record(data) || typeof data["sessionId"] !== "string") continue;
      const id = data["sessionId"];
      const settled = data["waits"] === true ? this.#rows.get(id) === false : id === looking;
      if (settled) notice.close();
    }
  }

  /** Nobody is signed in: nothing is left to look at. */
  async clear(): Promise<void> {
    this.#rows.clear();
    await this.#device.badge?.(0).catch(() => undefined);
    for (const notice of await this.#device.notices()) notice.close();
  }
}
