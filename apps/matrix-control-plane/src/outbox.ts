import type { Alarm, Delivery, Receiver } from "./alarm";
import { RECEIVERS, type ReceiverName } from "./settings";
import { rows, type Sql } from "./sql";
import { isOneOf } from "./values";

const LONGEST_WAIT_MS = 10 * 60_000;
const REFUSED_WAIT_MS = 60 * 60_000;
const BATCH = 10;

/** Alarms that no receiver has accepted yet. A row goes away only by acceptance. */
export class Outbox {
  readonly #sql: Sql;
  readonly #receiver: ReceiverName;
  readonly #retryMs: number;

  /** Each alarm keeps the receiver of its time. Another setting is for new alarms only. */
  constructor(sql: Sql, receiver: ReceiverName, retryMs: number) {
    this.#sql = sql;
    this.#receiver = receiver;
    this.#retryMs = retryMs;
    sql.exec(`CREATE TABLE IF NOT EXISTS outbox (
      position INTEGER PRIMARY KEY AUTOINCREMENT,
      incident TEXT NOT NULL,
      alarm TEXT NOT NULL,
      receiver TEXT NOT NULL,
      attempts INTEGER NOT NULL,
      next_ms INTEGER NOT NULL
    ) STRICT`);
  }

  add(alarm: Alarm, now: number): void {
    this.#sql.exec(
      "INSERT INTO outbox (incident, alarm, receiver, attempts, next_ms) VALUES (?, ?, ?, 0, ?)",
      alarm.incident,
      JSON.stringify(alarm),
      this.#receiver,
      now,
    );
  }

  /** "resolved" waits until "opened" of the same incident is accepted. */
  #waiting(): string {
    return `FROM outbox AS o WHERE NOT EXISTS
      (SELECT 1 FROM outbox AS e WHERE e.incident = o.incident AND e.position < o.position)`;
  }

  /**
   * P1 first, because Hermes takes only some an hour. Then the longest due: a failed
   * attempt goes behind all others that are due.
   */
  async deliver(receiverOf: (name: ReceiverName) => Receiver, clock: () => number): Promise<void> {
    const due = rows(
      this.#sql,
      `SELECT position, alarm, receiver, attempts ${this.#waiting()} AND next_ms <= ?
       ORDER BY json_extract(alarm, '$.priority') = 'P1' DESC, next_ms, position LIMIT ${BATCH}`,
      clock(),
    );
    for (const row of due) {
      const position = row.int("position");
      const attempts = row.int("attempts") + 1;
      const name = row.text("receiver");
      if (!isOneOf(name, RECEIVERS)) throw new Error("an alarm has an unknown receiver");
      // Written by add() above, so it has the type.
      const outcome = await receiverOf(name).deliver(JSON.parse(row.text("alarm")) as Alarm);
      if (outcome === "accepted") {
        this.#sql.exec("DELETE FROM outbox WHERE position = ?", position);
        continue;
      }
      console.warn(JSON.stringify({ event: "alarm_owed", outcome, attempts }));
      this.#sql.exec(
        "UPDATE outbox SET attempts = ?, next_ms = ? WHERE position = ?",
        attempts,
        clock() + this.#wait(outcome, attempts),
        position,
      );
    }
  }

  #wait(outcome: Exclude<Delivery, "accepted">, attempts: number): number {
    if (outcome === "refused") return REFUSED_WAIT_MS;
    return Math.min(this.#retryMs * 2 ** Math.min(attempts - 1, 20), LONGEST_WAIT_MS);
  }

  nextAt(): number | null {
    return rows(this.#sql, `SELECT MIN(next_ms) AS next_ms ${this.#waiting()}`)
      .map((row) => row.intOrNull("next_ms"))
      .reduce((_, next) => next, null);
  }

  size(): number {
    return rows(this.#sql, "SELECT position FROM outbox").length;
  }
}
