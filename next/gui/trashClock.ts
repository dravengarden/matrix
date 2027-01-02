import { isTruthy } from "./truth.ts";
// The legacy page uses the same number for the countdown and the move
// identity. Translate only at its boundary. All plan checks see the real move.
import { array, record } from "../crates/service/contract.generated.ts";
import type { Call } from "./service.ts";
import type { Json } from "./wire.ts";

interface Stamp {
  at: number;
  shown: number;
  revision: unknown;
}

export class TrashClock {
  #moves = new Map<string, Stamp>();
  // Reads of either store refresh both clocks, but only a new patch changes
  // what the page holds. Remember times actually issued, including open dialogs.
  readonly #issued = new Map<string, Map<number, number>>();
  readonly #inside = new Map<string, string>();
  #generation = 0;

  clear(): void {
    this.#generation++;
    this.#moves.clear();
    this.#inside.clear();
    this.#issued.clear();
  }

  async read(call: Call): Promise<void> {
    const generation = ++this.#generation;
    try {
      const response = await call("/v1/trash/clocks", { signal: AbortSignal.timeout(3000) });
      if (response.ok) {
        const list: unknown = await response.json();
        if (generation === this.#generation && array(list)) this.learn(list, Date.now());
      }
    } catch {
      // Keep the last display on a cut. Never guess an identity.
    }
  }

  #trashed = true;
  /** Starts the read unless the last stores had nothing in the Trash. What is
   *  returned waits for it once a store says whether it has something there. */
  beside(call: Call): (trashed: boolean) => Promise<void> {
    const reading = this.#trashed ? this.read(call) : undefined;
    return async trashed => {
      this.#trashed = trashed;
      if (trashed) await (reading ?? this.read(call));
    };
  }

  learn(list: readonly unknown[], now: number): void {
    const moves = new Map<string, Stamp>();
    for (const row of list) {
      if (!record(row)) continue;
      const { folder, draft, revision, at, waited } = row;
      const id = typeof folder === "string" ? "f:"+folder : typeof draft === "string" ? "d:"+draft : undefined;
      if ((id == null || id === "") || typeof at !== "number" || typeof waited !== "number" || waited < 0) continue;
      const before = this.#moves.get(id);
      const shown = now - waited;
      // Small differences are the interval between two service observations.
      moves.set(id, before != null && before.at === at && before.revision === revision && Math.abs(before.shown-shown)<65000
        ? before : { at, shown, revision });
    }
    this.#moves = moves;
  }

  display(row: unknown, folder = false): unknown {
    if (!record(row) || typeof row["id"] !== "string") return row;
    const id = row["id"];
    if (!folder) {
      if (!isTruthy(row["deleted"]) && typeof row["parent_id"] === "string") this.#inside.set(id,row["parent_id"]);
      else this.#inside.delete(id);
    }
    const key = (folder ? "f:" : "d:") + id;
    const at = row["trashed_at_ms"];
    if (typeof at !== "number" || !Number.isSafeInteger(at)) return row;
    const stamp = this.#moves.get(key);
    const issued = this.#issued.get(key) ?? new Map<number, number>();
    let shown = stamp != null && stamp.at === at && (folder || stamp.revision === row["revision"])
      ? stamp.shown : at;
    // Even a clock rollback must not make an old confirmation name a new move.
    while (issued.has(shown) && issued.get(shown) !== at) {
      if (!Number.isSafeInteger(shown)) return row;
      shown++;
    }
    issued.set(shown, at);
    this.#issued.set(key, issued);
    return { ...row, trashed_at_ms: shown };
  }

  patch(message: Json): Json {
    if (message["type"] !== "sync_patch") return message;
    const value = message["value"];
    if (message["state"] === "folders" && record(value) && array(value["folders"]))
      return { ...message, value: { ...value, folders: value["folders"].map(row => this.display(row,true)) } };
    if (message["state"] === "drafts" && array(value))
      return { ...message, value: value.map(row => this.display(row)) };
    return message;
  }

  async purgeRequest(req: Request): Promise<Request> {
    const raw: unknown = await req.clone().json().catch(() => undefined);
    if (raw === undefined) return req; // The library rejects malformed requests.
    const body = this.original(raw);
    return new Request(req, { body: JSON.stringify(body) });
  }

  original(body: unknown): unknown {
    if (!record(body)) return body;
    const original: Record<string,unknown> = {...body};
    for (const key of ["folders","drafts","targets"]) {
      const items = body[key];
      if (!array(items)) continue;
      original[key] = items.map(item => {
        if (!record(item) || typeof item["id"] !== "string") return item;
        const id = item["id"];
        const folder = key === "folders" ? id : this.#inside.get(id);
        const shown = item["expected_trashed_at_ms"];
        const issued = this.#issued.get(folder === undefined ? "d:"+id : "f:"+folder);
        const at = typeof shown === "number" ? issued?.get(shown) : undefined;
        if (at !== undefined) return {...item, expected_trashed_at_ms: at};
        return item;
      });
    }
    return original;
  }
}
