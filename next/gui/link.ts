import { heard } from "./heard.ts";
import { bodies } from "./timings.ts";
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
  get weak(): boolean { return this.#level === 0; }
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

// Same budget as host/transfers.rs. Allow startup time, then 25,000 B/s.
// A large Content-Length never extends a stalled download.
export function transferMs(bytes: number): number {
  return Math.min(360_000, 30_000 + Math.ceil(bytes / 25));
}

/** A read on which nothing came within its time is asked once more, alone.
 *  The other reads of the line go on. Never for a command. */
export async function askedAgain<T>(read: () => Promise<T>, wanted: () => boolean): Promise<T> {
  try {
    return await read();
  } catch (error) {
    const silent = error instanceof DOMException && (error.message === "silent" || error.message === "no_answer");
    if (!silent || !wanted()) throw error;
    return read();
  }
}

export async function download(
  fetchReply: (signal: AbortSignal) => Promise<Response>,
  headerMs: number,
  limit: number,
  progress?: () => void,
  silenceOnly = false,
): Promise<{ reply: Response; data: ArrayBuffer }> {
  const start = performance.now();
  const controller = new AbortController();
  // Still an AbortError, as without a reason. Its text is for the timings.
  const abort = (reason: string) => controller.abort(new DOMException(reason, "AbortError"));
  let timer = setTimeout(() => abort("no_answer"), headerMs);
  let ended: ReturnType<typeof bodies.get>;
  let received = 0;
  try {
    const reply = await fetchReply(controller.signal);
    ended = bodies.get(reply);
    if (reply.status === 304 || reply.body === null) return { reply, data: new ArrayBuffer(0) };
    const arm = () => {
      clearTimeout(timer);
      const left = silenceOnly ? 15_000 : transferMs(received) - (performance.now() - start);
      if (left <= 0) throw new Error("Transfer timed out");
      timer = setTimeout(() => abort(left < 15_000 ? "too_slow" : "silent"), Math.min(15_000, left));
    };
    arm();
    const stream = reply.body.pipeThrough(new TransformStream<Uint8Array, Uint8Array>({
      transform(chunk, output) {
        if (chunk.length === 0) return;
        received += chunk.length;
        if (received > limit) throw new Error("Transfer too large");
        arm();
        heard();
        progress?.();
        output.enqueue(chunk);
      },
    }), { signal: controller.signal });
    const data = await new Response(stream).arrayBuffer();
    controller.signal.throwIfAborted();
    ended?.(received);
    return { reply, data };
  } catch (error) {
    const reason: unknown = controller.signal.reason;
    ended?.(received, reason instanceof Error ? reason.message : "cut");
    throw error;
  } finally {
    clearTimeout(timer);
  }
}
