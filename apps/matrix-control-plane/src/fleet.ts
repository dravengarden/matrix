import { DurableObject } from "cloudflare:workers";
import { Outbox } from "./outbox";
import { type NodeView, Presence } from "./presence";
import type { Report, ReportAnswer } from "./report";
import { nodeKeys, receiver, type SettingsSource, timing } from "./settings";

const RECOVERY_MS = 60_000;

/** One object for the whole fleet. Today it knows which Homes report, and nothing else. */
export class Fleet extends DurableObject<SettingsSource> {
  readonly #outbox: Outbox;
  readonly #presence: Presence;

  constructor(state: DurableObjectState, env: SettingsSource) {
    super(state, env);
    const times = timing(env);
    this.#outbox = new Outbox(state.storage.sql, times.retry_ms);
    this.#presence = new Presence(state.storage.sql, this.#outbox, times);
  }

  async report(report: Report): Promise<ReportAnswer> {
    const now = Date.now();
    this.#presence.keepOnly(new Set(nodeKeys(this.env).keys()), now);
    const answer = this.#presence.receive(report, now);
    await this.#schedule();
    return answer;
  }

  /** For the tests, and later for other Workers through a service binding. */
  view(): { nodes: NodeView[]; owed: number } {
    return { nodes: this.#presence.view(), owed: this.#outbox.size() };
  }

  override async alarm(): Promise<void> {
    try {
      const now = Date.now();
      this.#presence.keepOnly(new Set(nodeKeys(this.env).keys()), now);
      this.#presence.check(now);
      await this.#outbox.deliver(
        receiver(this.env, (request) => fetch(request)),
        Date.now,
      );
      await this.#schedule();
    } catch (error) {
      // The platform gives up after some retries. This timer must never stop.
      console.error(JSON.stringify({ event: "alarm_failed", error: String(error) }));
      await this.ctx.storage.setAlarm(Date.now() + RECOVERY_MS);
    }
  }

  /** The object has one timer: for the next silence or the next attempt to deliver. */
  async #schedule(): Promise<void> {
    const times = [this.#presence.nextAt(), this.#outbox.nextAt()].filter((at) => at !== null);
    if (times.length === 0) await this.ctx.storage.deleteAlarm();
    else await this.ctx.storage.setAlarm(Math.min(...times));
  }
}
