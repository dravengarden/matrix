// Open documents. Each is one job of the SDK, and what its reader has not seen
// yet is worked out from the state, never queued: a slow line gets fewer and
// larger steps instead of a backlog.
import { randomBytes } from "node:crypto";
import { type FileInput, type Job, type JobEvent, type Stream, TorresError } from "torres";
import type { ClientUnit, DegradedReason, UnitState } from "torres/api";
import type { T_ReaderDocument } from "../crates/service/preferences/contract.generated.ts";

/** Where the events go. `write` says whether more may follow at once. */
export interface Line {
  write(text: string): boolean;
  end(): void;
}
export interface View {
  readonly visible: readonly number[];
  readonly nearby: readonly number[];
}
export interface Times {
  /** Changes of this long go together. */
  readonly gather: number;
  /** A reader without a line has left. */
  readonly leave: number;
  /** A pause of the provider or the budget is looked at again. */
  readonly look: number;
  readonly beat: number;
}
export const TIMES: Times = { gather: 150, leave: 30_000, look: 60_000, beat: 15_000 };
/** A step that a line of 10 KB/s takes in about a second. */
const STEP = 12_000;
const MOST = 32;

const final = ({ status }: UnitState): boolean => status !== "waiting" && status !== "translating";
const event = (name: string, data: unknown): string => `event: ${name}\ndata: ${JSON.stringify(data)}\n\n`;
/** Equal keys share a translation. The reader only compares them. */
const shorter = ({ index, kind, from, to, linePrefix, key }: ClientUnit, shift: number): ClientUnit => ({
  index, kind, from: from - shift, to: to - shift, linePrefix, key: key.slice(0, 16),
});

/** The SDK takes no other field. */
const seen = ({ visible, nearby }: View): View => ({ visible, nearby });

/** About the bytes that the SDK keeps for a text: its characters, and for each
 * block some 500 bytes more. A line or a cell of a table has at most one. */
export function weight(source: string): number {
  let blocks = 1;
  for (const character of source) if (character === "\n" || character === "|") blocks++;
  return source.length + blocks * 512;
}

export class Full extends Error {}
/** It never fits, also when nothing else is open. */
export class Large extends Error {}

class Document {
  readonly id: string = randomBytes(16).toString("hex");
  readonly reader: string;
  readonly owner: string;
  readonly library: string;
  readonly path: string;
  /** See `weight`. */
  readonly size: number;
  /** The first state, or why there is none. */
  readonly opened: PromiseWithResolvers<void> = Promise.withResolvers<void>();
  readonly #stream: Stream;
  readonly #file: FileInput;
  readonly #shift: number;
  readonly #times: Times;
  readonly #gone: () => void;
  #job: Job;
  #following = false;
  #again = false;
  #ended = false;
  #plan: readonly ClientUnit[] = [];
  #units: UnitState[] = [];
  #revision = 0;
  #degraded: DegradedReason | null = null;
  #complete = false;
  #view: View;
  #seq: number;
  #line: Line | undefined;
  #full = false;
  readonly #changed = new Set<number>();
  /** What the reader has of each block. */
  readonly #shown = new Map<number, { readonly unit: UnitState; readonly blank: boolean; draft: number }>();
  /** A later line cannot know what an earlier one delivered. */
  #met = false;
  #said = "";
  #soon: ReturnType<typeof setTimeout> | undefined;
  #leaving: ReturnType<typeof setTimeout> | undefined;
  readonly #ticks: readonly ReturnType<typeof setInterval>[];

  constructor(owner: string, asked: T_ReaderDocument, stream: Stream, times: Times, gone: () => void) {
    this.owner = owner;
    this.library = asked.library;
    this.path = asked.path;
    this.size = weight(asked.source);
    this.reader = asked.focus.reader;
    this.#view = seen(asked.focus);
    this.#seq = asked.focus.seq;
    this.#stream = stream;
    this.#times = times;
    this.#gone = gone;
    // The SDK always takes a first block between dashes for metadata. Behind an
    // empty line it is text, as the reader says.
    this.#shift = asked.frontmatter === false && /^\uFEFF?---/.test(asked.source) ? 1 : 0;
    this.#file = {
      path: asked.path,
      lineage: asked.lineage,
      revision: asked.revision,
      source: "\n".repeat(this.#shift) + asked.source,
      mode: asked.mode === "lazy" ? "lazy" : "progressive",
    };
    void this.opened.promise.catch(() => undefined);
    this.#job = this.#start();
    this.#leave();
    this.#ticks = [setInterval(() => { this.#look(); }, times.look), setInterval(() => { this.#beat(); }, times.beat)];
  }

  #start(): Job {
    const job = this.#stream.translate(this.#file);
    job.focus(this.#view);
    this.#job = job;
    this.#follow();
    return job;
  }

  #follow(): void {
    this.#again = true;
    if (!this.#following) this.#pump().catch((error: unknown) => { this.close(error); });
  }
  async #pump(): Promise<void> {
    this.#following = true;
    // A job that was asked to go on can have a new run to follow.
    while (this.#again) {
      this.#again = false;
      for await (const one of this.#job) this.#take(one);
    }
    this.#following = false;
    this.#complete = this.#units.every(final);
    this.#gather();
  }

  #take(one: JobEvent): void {
    this.#revision = one.revision;
    switch (one.type) {
      case "snapshot": {
        const before = this.#units;
        // The job knows less than this reader was told. Opening again repairs it.
        if (one.units.some(({ index, generation }) => generation < (before[index]?.generation ?? 0)))
          throw new TorresError("storage");
        if (this.#plan.length === 0) this.#plan = one.plan;
        // A second job repeats what is known. Only the rest is news.
        this.#units = one.units.map((unit, index) => {
          const old = before[index];
          if (old !== undefined && JSON.stringify(old) === JSON.stringify(unit)) return old;
          this.#changed.add(unit.index);
          return unit;
        });
        this.#degraded = one.degraded;
        this.opened.resolve();
        break;
      }
      case "unit":
        this.#units[one.unit.index] = { ...one.unit };
        this.#changed.add(one.unit.index);
        if (!final(one.unit)) this.#complete = false;
        break;
      case "delta": {
        const unit = this.#units[one.index];
        if (unit?.status !== "translating" || unit.generation !== one.generation) return;
        unit.draft = (unit.draft ?? "") + one.text;
        this.#changed.add(one.index);
        break;
      }
      case "degraded":
        this.#degraded = one.reason;
        break;
      case "idle":
        this.#complete = one.complete;
        break;
    }
    this.#gather();
  }

  first(): unknown {
    const states = this.#ranked().slice(0, this.#view.visible.length + this.#view.nearby.length)
      .flatMap((index) => this.#units[index] ?? []).filter((unit) => final(unit) || unit.previous !== undefined);
    for (const unit of states) this.#shown.set(unit.index, { unit, blank: false, draft: 0 });
    return { id: this.id, units: this.#plan.map((unit) => shorter(unit, this.#shift)), states, degraded: this.#degraded };
  }

  /** What is on the screen first, then what is near it. */
  #ranked(): number[] {
    return [...new Set([...this.#view.visible, ...this.#view.nearby, ...this.#units.keys()])].filter((i) => i < this.#units.length);
  }

  connect(line: Line): void {
    this.#line?.end();
    this.#line = line;
    this.#full = false;
    this.#said = "";
    clearTimeout(this.#leaving);
    if (this.#met) this.#shown.clear();
    this.#met = true;
    for (const index of this.#units.keys()) this.#changed.add(index);
    line.write(event("ready", { revision: this.#revision, degraded: this.#degraded }));
    this.#send();
  }
  disconnect(line: Line): void {
    if (this.#line !== line) return;
    this.#line = undefined;
    this.#leave();
  }
  /** The line took what it got. */
  drained(line: Line): void {
    if (this.#line !== line) return;
    this.#full = false;
    this.#send();
  }

  focus(view: View, seq: number): void {
    if (seq <= this.#seq) return;
    this.#seq = seq;
    this.#view = seen(view);
    this.#job.focus(this.#view);
    // A draft that was held back can be wanted now.
    for (const unit of this.#units) if (unit.status === "translating") this.#changed.add(unit.index);
    this.#gather();
  }
  retranslate(units: readonly number[]): void {
    const known = units.filter((index) => index < this.#units.length);
    if (known.length === 0 && this.#degraded === null) return;
    this.#complete = false;
    this.#job.retranslate(known);
    this.#job.focus({ visible: [...new Set([...known, ...this.#view.visible])], nearby: this.#view.nearby });
    this.#follow();
  }

  #leave(): void {
    clearTimeout(this.#leaving);
    this.#leaving = setTimeout(() => { this.close(new TorresError("cancelled")); }, this.#times.leave);
  }
  #beat(): void {
    if (!this.#full) this.#line?.write(": keep-alive\n\n");
  }
  /** The job ends at a pause. A new one goes on once the pause is over, and
   * asks nothing of the provider before. */
  #look(): void {
    const passes = this.#degraded === "unavailable" || this.#degraded === "budget";
    if (passes && !this.#following && this.#line !== undefined) this.#start();
  }
  #gather(): void {
    this.#soon ??= setTimeout(() => { this.#send(); }, this.#times.gather);
  }

  #send(): void {
    clearTimeout(this.#soon);
    this.#soon = undefined;
    const line = this.#line;
    if (line === undefined || this.#full) return;
    const wanted = new Set([...this.#view.visible, ...this.#view.nearby]);
    let step = "";
    for (const index of this.#ranked()) {
      if (!this.#changed.has(index)) continue;
      if (step.length >= STEP) break;
      this.#changed.delete(index);
      step += this.#news(index, wanted.has(index));
    }
    const rest = this.#changed.size > 0;
    if (!rest) step += this.#status();
    if (step === "") return;
    this.#full = !line.write(step);
    if (rest && !this.#full) this.#gather();
  }

  /** What the reader does not know yet of a block. */
  #news(index: number, wanted: boolean): string {
    const unit = this.#units[index];
    if (unit === undefined) return "";
    const shown = this.#shown.get(index);
    const waiting = !final(unit);
    const draft = unit.status === "translating" && wanted ? unit.draft ?? "" : "";
    if (shown?.unit === unit) {
      if (!waiting || draft.length <= shown.draft) return "";
      const text = draft.slice(shown.draft);
      shown.draft = draft.length;
      return event("delta", { type: "delta", revision: this.#revision, index, generation: unit.generation, text });
    }
    const blank = waiting && draft === "" && unit.previous === undefined;
    // The reader takes a block that it heard nothing of for a waiting one.
    if (blank && (shown === undefined ? unit.generation === 0 : shown.blank && shown.unit.generation === unit.generation))
      return "";
    this.#shown.set(index, { unit, blank, draft: draft.length });
    const { draft: _, ...rest } = unit;
    return event("unit", { type: "unit", revision: this.#revision, unit: draft === "" ? rest : { ...rest, draft } });
  }
  #status(): string {
    const said = JSON.stringify([this.#degraded, this.#complete]);
    if (said === this.#said) return "";
    this.#said = said;
    return event("degraded", { type: "degraded", revision: this.#revision, reason: this.#degraded }) +
      event("idle", { type: "idle", revision: this.#revision, complete: this.#complete });
  }

  get idle(): boolean {
    return this.#line === undefined;
  }
  close(why: unknown): void {
    if (this.#ended) return;
    this.#ended = true;
    clearTimeout(this.#leaving);
    clearTimeout(this.#soon);
    for (const tick of this.#ticks) clearInterval(tick);
    this.#gone();
    this.#job.cancel();
    this.opened.reject(why);
    this.#line?.end();
    this.#line = undefined;
  }
}
export type { Document };

export class Documents {
  readonly #open = new Map<string, Document>();
  readonly #stream: (owner: string, library: string) => Stream;
  readonly #times: Times;

  constructor(stream: (owner: string, library: string) => Stream, times: Times) {
    this.#stream = stream;
    this.#times = times;
  }

  async open(owner: string, asked: T_ReaderDocument): Promise<unknown> {
    if (this.#open.size >= MOST) {
      // One that nobody follows makes room. The oldest comes first.
      const left = [...this.#open.values()].find((one) => one.idle);
      if (left === undefined) throw new Full();
      left.close(new TorresError("cancelled"));
    }
    const document: Document = new Document(owner, asked, this.#stream(owner, asked.library), this.#times, () =>
      this.#open.delete(document.id));
    this.#open.set(document.id, document);
    await document.opened.promise;
    return document.first();
  }
  find(owner: string, id: string): Document | undefined {
    const found = this.#open.get(id);
    return found?.owner === owner ? found : undefined;
  }
  /** The SDK ends running jobs only. A finished document is still open here. */
  forget(owner: string, library: string): void {
    for (const document of [...this.#open.values()])
      if (document.owner === owner && document.library === library) document.close(new TorresError("erased"));
  }
  /** Their text stays when room is made in the database. */
  busy(): Set<string> {
    return new Set([...this.#open.values()].map(({ library, path }) => `${library}\0${path}`));
  }
  get size(): number {
    return [...this.#open.values()].reduce((sum, document) => sum + document.size, 0);
  }
  close(): void {
    for (const document of [...this.#open.values()]) document.close(new TorresError("closed"));
  }
}
