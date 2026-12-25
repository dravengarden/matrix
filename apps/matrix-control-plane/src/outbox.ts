import type { Alarm, Delivery, Receiver } from "./alarm";
import { rows, type Sql } from "./sql";

const LONGEST_WAIT_MS = 10 * 60_000;
const REFUSED_WAIT_MS = 60 * 60_000;
const BATCH = 10;

/** Alarms that no receiver has accepted yet. A row goes away only by acceptance. */
export class Outbox {
  readonly #sql: Sql;
  readonly #retryMs: number;

  constructor(sql: Sql, retryMs: number) {
    this.#sql = sql;
    this.#retryMs = retryMs;
    sql.exec(`CREATE TABLE IF NOT EXISTS outbox (
      position INTEGER PRIMARY KEY AUTOINCREMENT,
      incident TEXT NOT NULL,
      alarm TEXT NOT NULL,
      attempts INTEGER NOT NULL,
      next_ms INTEGER NOT NULL
    ) STRICT`);
  }

  add(alarm: Alarm, now: number): void {
    this.#sql.exec(
      "INSERT INTO outbox (incident, alarm, attempts, next_ms) VALUES (?, ?, 0, ?)",
      alarm.incident,
      JSON.stringify(alarm),
      now,
    );
  }

  /** "resolved" waits until "opened" of the same incident is accepted. */
  #waiting(): string {
    return `FROM outbox AS o WHERE NOT EXISTS
      (SELECT 1 FROM outbox AS e WHERE e.incident = o.incident AND e.position < o.position)`;
  }

  async deliver(receiver: Receiver, clock: () => number): Promise<void> {
    const due = rows(
      this.#sql,
      `SELECT position, alarm, attempts ${this.#waiting()} AND next_ms <= ?
       ORDER BY position LIMIT ${BATCH}`,
      clock(),
    );
    for (const row of due) {
      const position = row.int("position");
      const attempts = row.int("attempts") + 1;
      // Written by add() above, so it has the type.
      const outcome = await receiver.deliver(JSON.parse(row.text("alarm")) as Alarm);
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
