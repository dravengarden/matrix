import { DurableObject } from "cloudflare:workers";
import type { Receiver } from "./alarm";
import { readLimited } from "./body";
import { Outbox } from "./outbox";
import { type NodeView, Presence } from "./presence";
import type { Report, ReportAnswer } from "./report";
import {
  nodeKeys,
  type ReceiverName,
  receiver,
  receiverName,
  type SettingsSource,
  timing,
} from "./settings";
import { timerToSet } from "./timer";

const RECOVERY_MS = 60_000;

const SEND_TIMEOUT_MS = 15_000;
const MAX_ANSWER_BYTES = 4096;

/** Leaves nothing behind that keeps the object awake: no timer, no open connection. */
async function send(request: Request): Promise<{ status: number; text: string }> {
  const answered = new AbortController();
  const tooLate = new AbortController();
  const limit = scheduler.wait(SEND_TIMEOUT_MS, { signal: answered.signal }).then(
    () => tooLate.abort(),
    () => undefined,
  );
  try {
    const response = await fetch(request, { signal: tooLate.signal });
    const body = await readLimited(response.body, MAX_ANSWER_BYTES);
    if (body === "aborted") throw new Error("no complete answer");
    // An answer that is too long is not one of Hermes, so it accepts nothing.
    const text = body === "too long" ? "" : new TextDecoder().decode(body);
    return { status: response.status, text };
  } finally {
    answered.abort();
    await limit;
  }
}

/**
 * One object for the whole fleet. Today it knows which Homes report, and nothing else.
 *
 * It sleeps between two events, and costs nothing then. So all state is in SQLite, its only
 * timer is the stored alarm, and nothing may stay open after an event.
 */
export class Fleet extends DurableObject<SettingsSource> {
  readonly #nodes: ReadonlySet<string>;
  readonly #outbox: Outbox;
  readonly #presence: Presence;

  constructor(state: DurableObjectState, env: SettingsSource) {
    super(state, env);
    const times = timing(env);
    this.#nodes = new Set(nodeKeys(env).keys());
    this.#outbox = new Outbox(state.storage.sql, receiverName(env), times.retry_ms);
    this.#presence = new Presence(state.storage.sql, this.#outbox, times);
  }

  async report(report: Report): Promise<ReportAnswer> {
    const { result } = await this.#step((now) => this.#presence.receive(report, now));
    return result;
  }

  /**
   * Called by the cron trigger. It makes the object see new settings, and a Home that never
   * reports, when nobody else would wake it.
   */
  async look(): Promise<boolean> {
    const { drained } = await this.#step((now) => this.#presence.check(now));
    return drained;
  }

  /** For the tests, and later for other Workers through a service binding. */
  view(): { nodes: NodeView[]; owed: number } {
    return { nodes: this.#presence.view(), owed: this.#outbox.size() };
  }

  override async alarm(): Promise<void> {
    try {
      this.#change((now) => this.#presence.check(now));
      await this.#outbox.deliver((name) => this.#receiver(name), Date.now);
      await this.#schedule(await this.ctx.storage.getAlarm());
    } catch (error) {
      // The platform gives up after some retries. This timer must never stop.
      console.error(JSON.stringify({ event: "alarm_failed", error: String(error) }));
      await this.ctx.storage.setAlarm(Date.now() + RECOVERY_MS);
    }
  }

  /** Reads the timer first, so that the change and the new timer are stored together. */
  async #step<T>(action: (now: number) => T): Promise<{ result: T; drained: boolean }> {
    const timer = await this.ctx.storage.getAlarm();
    const result = this.#change(action);
    const drained = await this.#schedule(timer);
    return { result, drained };
  }

  /** An incident and its alarm are stored together or not at all. */
  #change<T>(action: (now: number) => T): T {
    return this.ctx.storage.transactionSync(() => {
      const now = Date.now();
      this.#presence.configure(this.#nodes, now);
      return action(now);
    });
  }

  #receiver(name: ReceiverName): Receiver {
    try {
      return receiver(this.env, name, send);
    } catch (error) {
      // Its settings are missing. The alarm stays owed and does not stop the others.
      console.error(JSON.stringify({ event: "no_receiver", name, error: String(error) }));
      return { deliver: () => Promise.resolve("retry") };
    }
  }

  /** The object has one timer: for the next silence or the next attempt to deliver. */
  async #schedule(stored: number | null): Promise<boolean> {
    // Every nonempty incident queue has a first row, even on a long retry.
    const next = this.#outbox.nextAt();
    const at = timerToSet(stored, [this.#presence.nextAt(), next]);
    if (at !== null) await this.ctx.storage.setAlarm(at);
    return next === null;
  }
}
