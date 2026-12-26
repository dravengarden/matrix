import { ALARM_STATES } from "./alarm";
import { causeOf, type HomeAlarm, type HomeAlarms, type StoredAlarm } from "./home-alarm";
import type { Outbox } from "./outbox";
import { rows, type Sql, word } from "./sql";

const REMEMBERED_MS = 90 * 24 * 60 * 60_000;

/**
 * The alarms that Matrix hands over through the reporter. Each state of an incident is told
 * once. It is stored together with its place in the outbox, and only then confirmed. An
 * alarm that is not in a report any more means nothing. Only "resolved" ends one, or for a
 * stuck writer the word of a later Matrix that it has written.
 */
export class HomeAlarmBook {
  readonly #sql: Sql;
  readonly #outbox: Outbox;

  constructor(sql: Sql, outbox: Outbox) {
    this.#sql = sql;
    this.#outbox = outbox;
    sql.exec(`CREATE TABLE IF NOT EXISTS home_alarm (
      node TEXT NOT NULL,
      incident TEXT NOT NULL,
      state TEXT NOT NULL,
      kind TEXT NOT NULL,
      opened_at TEXT NOT NULL,
      changed_ms INTEGER NOT NULL,
      PRIMARY KEY (node, incident)
    ) STRICT, WITHOUT ROWID`);
    // So that a look for one that is still open reads nothing else.
    sql.exec(`CREATE INDEX IF NOT EXISTS home_alarm_writer ON home_alarm (node)
      WHERE kind = 'writer_stuck' AND state = 'opened'`);
  }

  receive(node: string, alarms: NonNullable<HomeAlarms>, now: number): StoredAlarm[] {
    // Within one report as well, the beginning comes before the end.
    const entries = alarms.entries.toSorted(
      (a, b) => ALARM_STATES.indexOf(a.state) - ALARM_STATES.indexOf(b.state),
    );
    const { written_at_ms } = alarms;
    for (const entry of entries) this.#take(node, entry, now, written_at_ms);
    // A replay can give an old list a new sequence and sent_at_ms. Only
    // compare times from Matrix itself, never infer recovery from arrival.
    if (alarms.writer_works && written_at_ms !== undefined && this.#writerIsStuck(node)) {
      this.#endOldWriter(node, now, written_at_ms);
    }
    return entries.map(({ incident, state }) => ({ incident, state }));
  }

  #writerIsStuck(node: string): boolean {
    return (
      rows(
        this.#sql,
        `SELECT 1 AS n FROM home_alarm
         WHERE node = ? AND kind = 'writer_stuck' AND state = 'opened' LIMIT 1`,
        node,
      ).length > 0
    );
  }

  forget(node: string): void {
    this.#sql.exec("DELETE FROM home_alarm WHERE node = ?", node);
  }

  #take(node: string, entry: HomeAlarm, now: number, written: number | undefined): void {
    const { incident, state } = entry;
    const [last] = rows(
      this.#sql,
      "SELECT state FROM home_alarm WHERE node = ? AND incident = ?",
      node,
      incident,
    );
    const before = last === undefined ? null : word(last, "state", ALARM_STATES);
    if (before === "resolved" || before === state) return;
    // Matrix ends an alarm by changing only its state, id and time. Its
    // original opening can therefore go first even if only the end arrives.
    if (before === null && state === "resolved") {
      this.#tell(node, { ...entry, state: "opened", at: entry.opened_at }, now);
    }
    // While a writer is open, remember the Home's observation time. Once
    // resolved, changed_ms always uses the cloud clock for retention.
    const changed =
      entry.kind === "writer_stuck" && state === "opened"
        ? Math.max(written ?? now, Date.parse(entry.opened_at))
        : now;
    this.#sql.exec(
      `INSERT INTO home_alarm (node, incident, state, kind, opened_at, changed_ms)
       VALUES (?, ?, ?, ?, ?, ?)
       ON CONFLICT (node, incident) DO UPDATE SET state = excluded.state,
         changed_ms = excluded.changed_ms`,
      node,
      incident,
      state,
      entry.kind,
      entry.opened_at,
      changed,
    );
    this.#sql.exec(
      `DELETE FROM home_alarm WHERE state = 'resolved' AND changed_ms < ?
       AND NOT EXISTS (SELECT 1 FROM outbox WHERE outbox.incident = home_alarm.incident
         AND json_extract(outbox.alarm, '$.home') = home_alarm.node)`,
      now - REMEMBERED_MS,
    );
    this.#tell(node, entry, now);
  }

  /** A Matrix that was started again knows nothing of the alarm of the one before. */
  #endOldWriter(node: string, now: number, written: number): void {
    const open = rows(
      this.#sql,
      `UPDATE home_alarm SET state = 'resolved', changed_ms = ?
       WHERE node = ? AND kind = 'writer_stuck' AND state = 'opened'
         AND changed_ms < ?
       RETURNING incident, opened_at`,
      now,
      node,
      written,
    );
    for (const row of open) {
      const end: HomeAlarm = {
        incident: row.text("incident"),
        state: "resolved",
        priority: "P1",
        kind: "writer_stuck",
        reason: "writer_stuck",
        work: "waits",
        target: { type: "home", alias: "0" },
        pending: 0,
        opened_at: row.text("opened_at"),
        at: new Date(now).toISOString(),
      };
      this.#tell(node, end, now);
    }
  }

  #tell(node: string, entry: HomeAlarm, now: number): void {
    const { incident, state } = entry;
    const cause = causeOf(entry);
    this.#outbox.add(
      {
        v: 1,
        id: crypto.randomUUID(),
        incident,
        home: node,
        // Nobody here knows how urgent it is.
        priority: cause.kind === "unknown" ? "P2" : entry.priority,
        ...cause,
        state,
        target: entry.target.type === "home" ? { type: "home", alias: node } : entry.target,
        counts: { pending: entry.pending },
        opened_at: entry.opened_at,
        at: entry.at,
      },
      now,
    );
  }
}
