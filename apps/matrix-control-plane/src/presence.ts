import type { Alarm, OwnCause } from "./alarm";
import { HomeAlarmBook } from "./home-alarms";
import type { Outbox } from "./outbox";
import {
  clockAnswer,
  MATRIX_ANSWERS,
  type MatrixAnswer,
  NODE_STATES,
  type NodeState,
  type Report,
  type ReportAnswer,
} from "./report";
import type { Timing } from "./settings";
import { type Row, rows, type Sql, word } from "./sql";

export interface NodeView {
  readonly node: string;
  readonly state: NodeState;
  readonly matrix: MatrixAnswer;
  /** Before the first report: when the node came into the settings. */
  readonly received_ms: number;
}

const NEVER = -1;

interface NodeRow extends NodeView {
  /** NEVER until the first report. */
  readonly seq: number;
  /** Since when reports come without a gap. */
  readonly steady_ms: number;
  /** Since when Matrix gives the present kind of answer, good or bad. */
  readonly matrix_ms: number;
}

const LISTS = ["ok", "no_list", "broken_list"] as const;
type ListState = (typeof LISTS)[number];

/** null: this report says nothing about it. */
function listOf({ alarms }: Report): ListState | null {
  if (alarms === undefined) return null;
  if (alarms === null || !alarms.complete) return "no_list";
  return alarms.broken > 0 ? "broken_list" : "ok";
}

function ownCause(kind: OwnCause["kind"], row: Row): OwnCause {
  switch (kind) {
    case "home_silent":
      return { kind, reason: word(row, "reason", ["no_report", "never_reported"]) };
    case "matrix_not_answering":
      return { kind, reason: word(row, "reason", ["failing", "unreachable"]) };
    case "alarms_unreadable":
      return { kind, reason: word(row, "reason", ["no_list", "broken_list"]) };
  }
}

/**
 * Which Homes report, and which alarms that means. It has no clock and no timer: the
 * caller gives the time of receipt, and asks when to come back.
 */
export class Presence {
  readonly #sql: Sql;
  readonly #outbox: Outbox;
  readonly #timing: Timing;
  readonly #book: HomeAlarmBook;

  constructor(sql: Sql, outbox: Outbox, timing: Timing) {
    this.#sql = sql;
    this.#outbox = outbox;
    this.#timing = timing;
    this.#book = new HomeAlarmBook(sql, outbox);
    sql.exec(`CREATE TABLE IF NOT EXISTS node (
      node TEXT PRIMARY KEY,
      seq INTEGER NOT NULL,
      received_ms INTEGER NOT NULL,
      report TEXT,
      state TEXT NOT NULL,
      steady_ms INTEGER NOT NULL,
      matrix TEXT NOT NULL,
      matrix_ms INTEGER NOT NULL
    ) STRICT`);
    sql.exec(`CREATE TABLE IF NOT EXISTS incident (
      node TEXT NOT NULL,
      kind TEXT NOT NULL,
      incident TEXT NOT NULL,
      reason TEXT NOT NULL,
      opened_ms INTEGER NOT NULL,
      PRIMARY KEY (node, kind)
    ) STRICT`);
    // Only of nodes that have sent a list at least once.
    sql.exec(`CREATE TABLE IF NOT EXISTS list (
      node TEXT PRIMARY KEY,
      state TEXT NOT NULL,
      since_ms INTEGER NOT NULL
    ) STRICT, WITHOUT ROWID`);
  }

  /** The signature has been checked. Time and number decide here, beside the last report. */
  receive(report: Report, now: number): ReportAnswer {
    const wrongClock = clockAnswer(report, now, this.#timing.max_skew_ms);
    if (wrongClock !== null) return wrongClock;
    // A silence that has ended is still told, even if the timer was late.
    this.check(now);
    const last = this.#node(report.node);
    if (last !== null && report.seq <= last.seq) {
      return { accepted: false, reason: "replay", last_seq: last.seq };
    }
    const first = last === null || last.seq === NEVER;
    const gap = first || now - last.received_ms >= this.#timing.late_ms;
    const { alarms, ...presence } = report;
    const sameAnswer = !gap && (last.matrix === "ok") === (report.matrix === "ok");
    this.#sql.exec(
      `INSERT INTO node (node, seq, received_ms, report, state, steady_ms, matrix, matrix_ms)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?)
       ON CONFLICT (node) DO UPDATE SET seq = excluded.seq, received_ms = excluded.received_ms,
         report = excluded.report, steady_ms = excluded.steady_ms, matrix = excluded.matrix,
         matrix_ms = excluded.matrix_ms`,
      report.node,
      report.seq,
      now,
      JSON.stringify(presence),
      last?.state ?? "healthy",
      gap ? now : last.steady_ms,
      report.matrix,
      sameAnswer ? last.matrix_ms : now,
    );
    const node = this.#node(report.node);
    if (node === null) throw new Error("the stored report is missing");
    this.#checkMatrix(node, now);
    // Presence first: nothing in the list can keep a Home from being alive.
    const state = this.#checkSilence(node, now);
    this.#checkList(node, listOf(report), gap, now);
    const stored = alarms ? this.#book.receive(report.node, alarms, now) : [];
    return { accepted: true, state, alarms: { v: 1, stored } };
  }

  /** Silence that begins without any message. */
  check(now: number): void {
    for (const node of this.#nodes()) this.#checkSilence(node, now);
  }

  /**
   * Takes over the nodes of the settings. A new one is missed from now on, even if it never
   * reports. One that left is not missed any more, and its alarms end.
   */
  configure(known: ReadonlySet<string>, now: number): void {
    for (const node of known) {
      this.#sql.exec(
        `INSERT INTO node (node, seq, received_ms, report, state, steady_ms, matrix, matrix_ms)
         VALUES (?, ?, ?, NULL, 'expected', ?, 'ok', ?) ON CONFLICT (node) DO NOTHING`,
        node,
        NEVER,
        now,
        now,
        now,
      );
    }
    for (const { node } of this.#nodes()) {
      if (known.has(node)) continue;
      this.#resolve(node, "home_silent", now);
      this.#resolve(node, "matrix_not_answering", now);
      this.#resolve(node, "alarms_unreadable", now);
      this.#book.forget(node);
      this.#sql.exec("DELETE FROM list WHERE node = ?", node);
      this.#sql.exec("DELETE FROM node WHERE node = ?", node);
    }
  }

  /** When check() can next find something new. A silent Home needs no further look. */
  nextAt(): number | null {
    const { late_ms, silent_ms } = this.#timing;
    const times = this.#nodes()
      .filter(({ state }) => state !== "silent")
      .map(({ state, received_ms }) => {
        const nextIsSilent = state === "late" || state === "expected";
        return received_ms + (nextIsSilent ? silent_ms : late_ms);
      });
    return times.length === 0 ? null : Math.min(...times);
  }

  view(): NodeView[] {
    return this.#nodes().map(({ node, state, matrix, received_ms }) => ({
      node,
      state,
      matrix,
      received_ms,
    }));
  }

  #checkSilence(node: NodeRow, now: number): NodeState {
    const gap = now - node.received_ms;
    if (gap >= this.#timing.silent_ms) {
      const reason = node.seq === NEVER ? "never_reported" : "no_report";
      this.#open(node, { kind: "home_silent", reason }, gap, now);
    } else if (
      gap < this.#timing.late_ms &&
      // From its first to its last report since the gap. Time after the last proves nothing.
      node.received_ms - node.steady_ms >= this.#timing.steady_ms
    ) {
      this.#resolve(node.node, "home_silent", now);
    }
    const state = this.#stateOf(node, gap);
    if (state !== node.state) {
      this.#sql.exec("UPDATE node SET state = ? WHERE node = ?", state, node.node);
      const change = { event: "presence", node: node.node, from: node.state, to: state };
      console.log(JSON.stringify(change));
    }
    return state;
  }

  #stateOf(node: NodeRow, gap: number): NodeState {
    if (gap >= this.#timing.silent_ms) return "silent";
    if (node.seq === NEVER) return "expected";
    if (gap >= this.#timing.late_ms) return "late";
    return this.#isOpen(node.node, "home_silent") ? "back" : "healthy";
  }

  /** Only a new report says something about Matrix. Silence of the Home does not. */
  #checkMatrix(node: NodeRow, now: number): void {
    const lasted = now - node.matrix_ms;
    if (node.matrix === "ok") {
      if (lasted >= this.#timing.steady_ms) this.#resolve(node.node, "matrix_not_answering", now);
    } else if (lasted >= this.#timing.matrix_ms) {
      this.#open(node, { kind: "matrix_not_answering", reason: node.matrix }, lasted, now);
    }
  }

  /**
   * Whether the alarms of Matrix come through. A node that has never sent a list is not
   * missed, but one that has stopped is. While Matrix does not answer, that is the alarm.
   */
  #checkList(node: NodeRow, found: ListState | null, gap: boolean, now: number): void {
    const [row] = rows(this.#sql, "SELECT state, since_ms FROM list WHERE node = ?", node.node);
    if (row === undefined && found === null) return;
    const last =
      row === undefined ? null : { state: word(row, "state", LISTS), since: row.int("since_ms") };
    const asked = node.matrix === "ok";
    const state = asked ? (found ?? "no_list") : (last?.state ?? "ok");
    const goesOn = last !== null && (last.state === "ok") === (state === "ok") && asked && !gap;
    const since = goesOn ? last.since : now;
    if (last?.state !== state || last.since !== since) {
      this.#sql.exec(
        `INSERT INTO list (node, state, since_ms) VALUES (?, ?, ?)
         ON CONFLICT (node) DO UPDATE SET state = excluded.state, since_ms = excluded.since_ms`,
        node.node,
        state,
        since,
      );
    }
    const lasted = now - since;
    if (state === "ok") {
      if (lasted >= this.#timing.steady_ms) this.#resolve(node.node, "alarms_unreadable", now);
    } else if (lasted >= this.#timing.list_ms) {
      this.#open(node, { kind: "alarms_unreadable", reason: state }, lasted, now);
    }
  }

  #isOpen(node: string, kind: OwnCause["kind"]): boolean {
    return (
      rows(this.#sql, "SELECT 1 AS n FROM incident WHERE node = ? AND kind = ?", node, kind)
        .length > 0
    );
  }

  #open(node: NodeRow, cause: OwnCause, lasted: number, now: number): void {
    if (this.#isOpen(node.node, cause.kind)) return;
    const incident = crypto.randomUUID();
    this.#sql.exec(
      "INSERT INTO incident (node, kind, incident, reason, opened_ms) VALUES (?, ?, ?, ?, ?)",
      node.node,
      cause.kind,
      incident,
      cause.reason,
      now,
    );
    this.#announce(node.node, cause, "opened", incident, now, lasted, now);
  }

  #resolve(node: string, kind: OwnCause["kind"], now: number): void {
    // A DELETE that finds nothing is billed as a row, and this runs with each good report.
    if (!this.#isOpen(node, kind)) return;
    const [row] = rows(
      this.#sql,
      "DELETE FROM incident WHERE node = ? AND kind = ? RETURNING incident, reason, opened_ms",
      node,
      kind,
    );
    if (row === undefined) return;
    const cause = ownCause(kind, row);
    const opened = row.int("opened_ms");
    this.#announce(node, cause, "resolved", row.text("incident"), opened, now - opened, now);
  }

  #announce(
    home: string,
    cause: OwnCause,
    state: Alarm["state"],
    incident: string,
    opened: number,
    lasted: number,
    now: number,
  ): void {
    const alarm: Alarm = {
      v: 1,
      id: crypto.randomUUID(),
      incident,
      home,
      priority: cause.kind === "alarms_unreadable" ? "P2" : "P1",
      ...cause,
      state,
      target: { type: "home", alias: home },
      counts: { lasted_s: Math.floor(lasted / 1000) },
      opened_at: new Date(opened).toISOString(),
      at: new Date(now).toISOString(),
    };
    this.#outbox.add(alarm, now);
  }

  #node(id: string): NodeRow | null {
    return this.#nodes().find(({ node }) => node === id) ?? null;
  }

  #nodes(): NodeRow[] {
    return rows(this.#sql, "SELECT * FROM node ORDER BY node").map((row) => ({
      node: row.text("node"),
      seq: row.int("seq"),
      received_ms: row.int("received_ms"),
      state: word(row, "state", NODE_STATES),
      steady_ms: row.int("steady_ms"),
      matrix: word(row, "matrix", MATRIX_ANSWERS),
      matrix_ms: row.int("matrix_ms"),
    }));
  }
}
