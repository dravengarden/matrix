// The reader's side of the HTTP API, for browsers and Node. It has no UI: it
// keeps one row per unit, says which rows changed, and never blocks reading.
import type { ClientUnit, DegradedReason, ServiceEvent, Submission, UnitState } from "./api.ts";
import { sseJson } from "./sse.ts";

/** What to show for a unit. Only `current` is a checked translation of the
 * present source. `updating` is the checked text of the reader's last version,
 * and `provisional` is unchecked text to be shown as plain text. The others show
 * the source; `text` of an `unverified` row is offered only on request. */
export interface Row {
  view: "source" | "provisional" | "current" | "updating" | "unverified" | "failed";
  text?: string;
  reason?: string;
}

export interface ReaderStatus {
  /** `offline` retries by itself; `refused` does not. */
  connection: "connecting" | "live" | "offline" | "refused";
  degraded: DegradedReason | null;
  /** Every unit is final. */
  complete: boolean;
}

export interface ReaderOptions {
  /** Up to and including `/v1/translations`. */
  url: string;
  headers?: () => Record<string, string>;
  fetch?: typeof fetch;
  /** The units changed as a whole: a new document or version. */
  onUnits?: (units: readonly ClientUnit[]) => void;
  /** Changed rows, gathered over one `schedule`. */
  onRows?: (indexes: readonly number[]) => void;
  onStatus?: (status: ReaderStatus) => void;
  /** `requestAnimationFrame` in a browser. */
  schedule?: (run: () => void) => void;
  focusDelayMs?: number;
  retryDelayMs?: number;
  idleTimeoutMs?: number;
}

export interface FocusUnits {
  visible: readonly number[];
  nearby: readonly number[];
}

const MAX_FOCUS = 1_000;
const MAX_RETRY_MS = 15_000;

class HttpError extends Error {
  readonly status: number;
  constructor(status: number) {
    super(`HTTP ${status}`);
    this.status = status;
  }
  /** The same request cannot succeed later. */
  get permanent() {
    return this.status >= 400 && this.status < 500 && ![404, 408, 429].includes(this.status);
  }
}

export function rowOf(state: UnitState): Row {
  const { status, translation, previous, draft, reason } = state;
  if (status === "verified" && translation !== undefined)
    return { view: "current", text: translation };
  if (status === "unverified" || status === "failed")
    return {
      view: status,
      ...(translation === undefined ? {} : { text: translation }),
      ...(reason === undefined ? {} : { reason }),
    };
  // The old translation reads better than a new one that is still growing.
  if (previous !== undefined) return { view: "updating", text: previous };
  return draft ? { view: "provisional", text: draft } : { view: "source" };
}

const bounded = (focus: FocusUnits): FocusUnits => ({
  visible: focus.visible.slice(0, MAX_FOCUS),
  nearby: focus.nearby.slice(0, MAX_FOCUS),
});

export class TranslationReader {
  private readonly options: ReaderOptions;
  private readonly fetch: typeof fetch;
  /** New for every opening, so that leaving the last one cannot end this one. */
  private reader = crypto.randomUUID();
  private submission: Submission | undefined;
  private id: string | undefined;
  private plan: readonly ClientUnit[] = [];
  private states: UnitState[] = [];
  private wanted: FocusUnits = { visible: [], nearby: [] };
  private sent = "";
  private seq = 0;
  private focusTimer: ReturnType<typeof setTimeout> | undefined;
  private readonly changed = new Set<number>();
  private flushing = false;
  private current: ReaderStatus = { connection: "connecting", degraded: null, complete: false };
  /** Ends everything that belongs to the open document. */
  private session = new AbortController();

  constructor(options: ReaderOptions) {
    this.options = options;
    this.fetch = options.fetch ?? ((...args) => fetch(...args));
  }

  get units(): readonly ClientUnit[] {
    return this.plan;
  }

  get status(): ReaderStatus {
    return this.current;
  }

  row(index: number): Row {
    const state = this.states[index];
    return state ? rowOf(state) : { view: "source" };
  }

  /** Opens a document, or a new version of it. Rows whose text did not change
   * keep their translation without a gap. */
  open(submission: Submission, focus: FocusUnits = { visible: [], nearby: [] }) {
    this.abandon();
    this.reader = crypto.randomUUID();
    this.submission = submission;
    this.wanted = bounded(focus);
    this.sent = "";
    this.session = new AbortController();
    this.setStatus({ connection: "connecting", degraded: null, complete: false });
    void this.follow(this.session.signal);
  }

  /** Replaces what is on and near the screen. Cheap to call on every scroll. */
  focus(focus: FocusUnits) {
    this.wanted = bounded(focus);
    this.focusSoon(this.options.focusDelayMs ?? 80);
  }

  private focusSoon(delayMs: number) {
    this.focusTimer ??= setTimeout(() => {
      this.focusTimer = undefined;
      void this.sendFocus();
    }, delayMs);
  }

  /** Also resumes after a limit or a sign-in problem. False when it was not sent. */
  async retranslate(indexes: readonly number[]): Promise<boolean> {
    if (!this.id) return false;
    try {
      await this.call(`/${this.id}/retranslate`, "POST", { units: indexes });
      return true;
    } catch {
      return false;
    }
  }

  close() {
    this.abandon();
    this.submission = undefined;
    this.plan = [];
    this.states = [];
    this.changed.clear();
  }

  private abandon() {
    this.session.abort();
    clearTimeout(this.focusTimer);
    this.focusTimer = undefined;
    // Without this the service notices after 30 seconds.
    if (this.id) this.call(`/${this.id}?reader=${this.reader}`, "DELETE").catch(() => {});
    this.id = undefined;
  }

  private async call(path: string, method: string, body?: unknown, signal?: AbortSignal) {
    const response = await this.fetch(this.options.url + path, {
      method,
      headers: {
        ...this.options.headers?.(),
        ...(body === undefined ? {} : { "content-type": "application/json" }),
      },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      ...(signal ? { signal } : {}),
    });
    if (!response.ok) {
      void response.body?.cancel();
      throw new HttpError(response.status);
    }
    return response;
  }

  private async follow(signal: AbortSignal) {
    let failures = 0;
    while (!signal.aborted) {
      try {
        if (!this.id) await this.submit(signal);
        await this.listen(signal, () => (failures = 0));
      } catch (error) {
        if (signal.aborted) return;
        if (error instanceof HttpError) {
          // The service restarted or forgot the plan. Submitting again returns
          // the stored units and pays for nothing twice.
          if (error.status === 404 && this.id) this.id = undefined;
          else if (error.permanent) return this.setStatus({ connection: "refused" });
        }
      }
      if (signal.aborted) return;
      this.setStatus({ connection: "offline" });
      const base = Math.min(MAX_RETRY_MS, (this.options.retryDelayMs ?? 500) * 2 ** failures++);
      await new Promise<void>((resolve) => {
        const timer = setTimeout(done, base * (0.5 + Math.random() / 2));
        function done() {
          clearTimeout(timer);
          signal.removeEventListener("abort", done);
          resolve();
        }
        signal.addEventListener("abort", done);
      });
    }
  }

  private async submit(signal: AbortSignal) {
    const focus = this.wanted;
    const response = await this.call(
      "",
      "POST",
      { ...this.submission, focus: { reader: this.reader, seq: ++this.seq, ...focus } },
      signal,
    );
    const body = (await response.json()) as {
      id: string;
      units: ClientUnit[];
      states: UnitState[];
      degraded: DegradedReason | null;
    };
    if (signal.aborted) return;
    // The key names the text and its place, so equal keys share a translation.
    const known = new Map<string, string>();
    this.plan.forEach(({ key }, i) => {
      const state = this.states[i];
      if (state?.status === "verified" && state.translation !== undefined)
        known.set(key, state.translation);
    });
    this.id = body.id;
    this.sent = JSON.stringify(focus);
    this.plan = body.units;
    this.states = body.units.map(({ index, key }): UnitState => {
      const translation = known.get(key);
      return translation === undefined
        ? { index, generation: 0, status: "waiting" }
        : { index, generation: 0, status: "verified", translation };
    });
    this.changed.clear();
    for (const state of body.states) this.accept(state);
    this.options.onUnits?.(this.plan);
    this.setStatus({ degraded: body.degraded });
  }

  private async listen(signal: AbortSignal, onLive: () => void) {
    const connection = new AbortController();
    const stop = () => connection.abort();
    signal.addEventListener("abort", stop);
    // The service sends something every 15 seconds.
    const idleMs = this.options.idleTimeoutMs ?? 40_000;
    let timer = setTimeout(stop, idleMs);
    const alive = () => {
      clearTimeout(timer);
      timer = setTimeout(stop, idleMs);
    };
    try {
      const response = await this.call(
        `/${this.id}/events?reader=${this.reader}`,
        "GET",
        undefined,
        connection.signal,
      );
      const listed = new Set<number>();
      let ready = false;
      for await (const value of sseJson(chunks(response.body!, alive))) {
        if (signal.aborted) return;
        const event = value as
          | ServiceEvent
          | { units: UnitState[] }
          | { degraded: DegradedReason | null };
        if ("units" in event) {
          for (const state of event.units) {
            listed.add(state.index);
            this.accept(state);
          }
        } else if ("type" in event) this.apply(event);
        else if (!ready) {
          ready = true;
          // The snapshot leaves out units that merely wait.
          this.states.forEach(({ index, generation, status }) => {
            if (status === "translating" && !listed.has(index))
              this.accept({ index, generation, status: "waiting" });
          });
          onLive();
          this.setStatus({ connection: "live", degraded: event.degraded });
          void this.sendFocus();
        }
      }
    } finally {
      clearTimeout(timer);
      signal.removeEventListener("abort", stop);
      connection.abort();
    }
  }

  private apply(event: ServiceEvent) {
    if (event.type === "unit") {
      this.accept(event.unit);
      const { status } = event.unit;
      if (status === "waiting" || status === "translating") this.setStatus({ complete: false });
    } else if (event.type === "delta") {
      const state = this.states[event.index];
      if (state?.status !== "translating" || state.generation !== event.generation) return;
      state.draft = (state.draft ?? "") + event.text;
      this.touch(event.index);
    } else if (event.type === "degraded") this.setStatus({ degraded: event.reason });
    else this.setStatus({ complete: event.complete });
  }

  private accept(state: UnitState) {
    const present = this.states[state.index];
    if (!present || state.generation < present.generation) return;
    const waits = state.status !== "verified";
    // A service that lost its store has nothing better than what is shown.
    if (present.status === "verified" && waits && state.generation === present.generation) return;
    this.states[state.index] = { ...state };
    this.touch(state.index);
  }

  private touch(index: number) {
    this.changed.add(index);
    if (this.flushing) return;
    this.flushing = true;
    (this.options.schedule ?? queueMicrotask)(() => {
      this.flushing = false;
      const indexes = [...this.changed].toSorted((a, b) => a - b);
      this.changed.clear();
      if (indexes.length) this.options.onRows?.(indexes);
    });
  }

  private async sendFocus() {
    const { id, wanted } = this;
    const text = JSON.stringify(wanted);
    // While offline the next connection sends it.
    if (!id || text === this.sent || this.current.connection !== "live") return;
    this.sent = text;
    try {
      await this.call(`/${id}/focus`, "PUT", {
        reader: this.reader,
        seq: ++this.seq,
        ...wanted,
      });
    } catch {
      if (this.sent !== text || this.id !== id) return;
      this.sent = "";
      this.focusSoon((this.options.retryDelayMs ?? 500) * 2);
    }
  }

  private setStatus(next: Partial<ReaderStatus>) {
    const status = { ...this.current, ...next };
    const same =
      status.connection === this.current.connection &&
      status.degraded === this.current.degraded &&
      status.complete === this.current.complete;
    this.current = status;
    if (!same) this.options.onStatus?.(status);
  }
}

/** Not every browser can iterate a stream directly. */
async function* chunks(body: ReadableStream<Uint8Array>, onChunk: () => void) {
  const reader = body.getReader();
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) return;
      onChunk();
      yield value;
    }
  } finally {
    void reader.cancel().catch(() => {});
  }
}
