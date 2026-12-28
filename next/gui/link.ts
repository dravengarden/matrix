import {
  decodeLinkTable, record, Refusal, type T_LinkTable, type T_LinkStep,
} from "../crates/service/contract.generated.ts";

export function policy(offers: unknown): Link | undefined {
  if (!record(offers) || !("link_v2" in offers)) return undefined;
  const table = decodeLinkTable(offers["link_v2"]);
  return table instanceof Refusal || table.min > table.max ? undefined : new Link(table);
}

/** Passive only. Small replies estimate latency, large replies measure useful
 * bytes per second including the wait. Mid-size replies are poor at both. */
export class Link {
  readonly #table: T_LinkTable;
  #level: number;
  #streak = 0;

  constructor(table: T_LinkTable) {
    this.#table = table;
    this.#level = Math.max(table.min, Math.min(table.max, 1));
  }
  get step(): T_LinkStep {
    return this.#level === 0 ? this.#table.weak :
      this.#level === 1 ? this.#table.ordinary : this.#table.fast;
  }
  failed(): void {
    this.#level = Math.max(this.#table.min, this.#level - 1);
    this.#streak = 0;
  }
  observe(ms: number, bytes: number): void {
    if (ms <= 0 || (bytes > 2048 && bytes < 16384)) return;
    const t = this.#table;
    const rate = bytes * 1000 / ms;
    const weak = bytes <= 2048 ? ms >= t.weak_ms : rate < t.weak_bps;
    const fast = bytes <= 2048 ? ms < t.fast_ms : rate >= t.fast_bps;
    const target = weak ? 0 : fast ? 2 : 1;
    const direction = Math.sign(target - this.#level);
    this.#streak = Math.sign(this.#streak) === direction ? this.#streak + direction : direction;
    if (this.#streak <= -2) this.failed();
    if (this.#streak >= 4) {
      this.#level = Math.min(t.max, this.#level + 1);
      this.#streak = 0;
    }
  }
}
