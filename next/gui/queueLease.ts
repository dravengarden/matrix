import type { T_Editing } from "../crates/service/contract.generated.ts";
import type { Service } from "./service.ts";
import type { Json } from "./wire.ts";

type Claim = { session: string; editing: { id: string; token: string }; owner: string };

// The old socket announces acquisition and release only. Renew while this
// page owns the row. A displaced page must never reacquire on a timer.
export class QueueLeases {
  readonly #claims = new Map<string, Claim>();
  readonly #timers = new Map<string, ReturnType<typeof setTimeout>>();
  readonly #service: Service;
  readonly #interval: number;
  constructor(service: Service, interval = 4000) {
    this.#service = service;
    this.#interval = interval;
  }

  #forget(session: string): void {
    clearTimeout(this.#timers.get(session));
    this.#timers.delete(session);
    this.#claims.delete(session);
  }

  close(): void {
    // Reload may immediately replace the socket. Let the bounded server
    // lease bridge that gap instead of releasing before the new page opens.
    for (const session of this.#claims.keys()) this.#forget(session);
  }

  async set(session: string, message: Json): Promise<void> {
    const previous = this.#claims.get(session);
    this.#forget(session);
    const { id, token } = message;
    if (id === null) {
      if (previous != null) await this.#service.lease({ ...previous, action: "release" });
      return;
    }
    if (typeof id !== "string" || typeof token !== "string") return;
    const claim = { session, editing: { id, token }, owner: crypto.randomUUID() };
    this.#claims.set(session, claim);
    await this.#request(claim, "acquire");
  }

  async #request(claim: Claim, action: "acquire" | "renew"): Promise<void> {
    const { session } = claim;
    const ok = await this.#service.lease({ ...claim, action }).catch(() => false);
    if (this.#claims.get(session) !== claim) return;
    if (!ok) return this.#forget(session);
    this.#timers.set(session, setTimeout(() => {
      void this.#request(claim, "renew").catch(error => globalThis.reportError(error));
    }, this.#interval));
  }
}

export function editFields(editing: T_Editing | undefined): Json {
  return { editing: editing?.id ?? null, editing_token: editing?.token ?? null };
}
