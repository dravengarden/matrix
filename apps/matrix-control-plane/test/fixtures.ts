import { Database } from "bun:sqlite";
import { generateKeyPairSync, type KeyObject, sign } from "node:crypto";
import type { Alarm, Delivery, Receiver } from "../src/alarm";
import type { HomeAlarm, HomeAlarms, StoredAlarm } from "../src/home-alarm";
import { Outbox } from "../src/outbox";
import { Presence } from "../src/presence";
import {
  type MatrixAnswer,
  type NodeState,
  type Report,
  type ReportAnswer,
  SIGNATURE_HEADER,
  signedBytes,
} from "../src/report";
import { TIMING } from "../src/settings";
import type { Sql } from "../src/sql";
import { timerToSet } from "../src/timer";

export const MINUTE = 60_000;

export function newReport(node: string, at: number, change: Partial<Report> = {}): Report {
  return {
    v: 1,
    node,
    seq: at,
    sent_at_ms: at,
    release: "97c47aa",
    matrix: "ok",
    health: { uptime_s: 1, load1_milli: 2, mem_free_mib: 3, disk_free_mib: 4 },
    ...change,
  };
}

export function accepted(state: NodeState, stored: readonly StoredAlarm[] = []): ReportAnswer {
  return { accepted: true, state, alarms: { v: 1, stored } };
}

/** An entry as Matrix gives it, `number` makes its incident. */
export function newEntry(number: number, change: Partial<HomeAlarm> = {}): HomeAlarm {
  return {
    incident: `00000000-0000-4000-8000-${String(number).padStart(12, "0")}`,
    state: "opened",
    priority: "P2",
    kind: "work_held",
    reason: "lane",
    work: "waits",
    target: { type: "session", alias: String(number) },
    pending: 14,
    opened_at: "2025-12-31T23:59:00.000Z",
    at: "2025-12-31T23:59:00.000Z",
    ...change,
  };
}

export function listed(...entries: HomeAlarm[]): NonNullable<HomeAlarms> {
  return { complete: true, writer_works: true, more: 0, broken: 0, entries };
}

export interface NodeKey {
  readonly privateKey: KeyObject;
  readonly pem: string;
  /** As it stands in NODES. */
  readonly pinned: string;
}

export function newKey(): NodeKey {
  const { privateKey, publicKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
  const der = publicKey.export({ type: "spki", format: "der" });
  return {
    privateKey,
    pem: privateKey.export({ type: "pkcs8", format: "pem" }).toString(),
    pinned: der.subarray(-65).toString("base64url"),
  };
}

export function signed(report: object, key: NodeKey): RequestInit & { body: string } {
  const body = JSON.stringify(report);
  const signature = sign("sha256", signedBytes(new TextEncoder().encode(body)), {
    key: key.privateKey,
    dsaEncoding: "ieee-p1363",
  });
  return {
    method: "POST",
    headers: { [SIGNATURE_HEADER]: signature.toString("base64url") },
    body,
  };
}

/** The rules of the object with the same SQL, but a clock that the test moves. */
export class Simulation implements Receiver {
  now = Date.parse("2026-01-01T00:00:00Z");
  answer: Delivery = "accepted";
  attempts = 0;
  wakes = 0;
  timerWrites = 0;
  #timer: number | null = null;
  /** How long the receiver takes for each alarm. */
  slow_ms = 0;
  readonly told: Alarm[] = [];
  /** The Home of each attempt. */
  readonly tried: string[] = [];
  readonly #database = new Database(":memory:");
  #outbox!: Outbox;
  #presence!: Presence;

  constructor() {
    this.restart();
  }

  /** Everything in memory is gone, the storage stays. */
  restart(): void {
    const sql: Sql = {
      exec: (query, ...values) => {
        const found = this.#database.query<object, typeof values>(query).all(...values);
        return { toArray: () => found };
      },
    };
    this.#outbox = new Outbox(sql, "hermes", TIMING.retry_ms);
    this.#presence = new Presence(sql, this.#outbox, TIMING);
  }

  deliver(alarm: Alarm): Promise<Delivery> {
    this.attempts++;
    this.now += this.slow_ms;
    this.tried.push(alarm.home);
    if (this.answer === "accepted") this.told.push(alarm);
    return Promise.resolve(this.answer);
  }

  report(node: string, change: Partial<Report> = {}): ReportAnswer {
    const answer = this.#presence.receive(newReport(node, this.now, change), this.now);
    this.#schedule();
    return answer;
  }

  #schedule(): void {
    const at = timerToSet(this.#timer, [this.#presence.nextAt(), this.#outbox.nextAt()]);
    if (at === null) return;
    this.#timer = at;
    this.timerWrites++;
  }

  /** Time goes by, and the stored timer wakes the object as it does in the cloud. */
  async pass(ms: number): Promise<void> {
    const end = this.now + ms;
    for (let turns = 0; turns < 10_000; turns++) {
      if (this.#timer === null || this.#timer > end) {
        this.now = Math.max(this.now, end);
        return;
      }
      this.now = Math.max(this.now, this.#timer);
      this.#timer = null;
      this.wakes++;
      this.#presence.check(this.now);
      await this.#outbox.deliver(
        () => this,
        () => this.now,
      );
      this.#schedule();
    }
    throw new Error("the timer does not come to rest");
  }

  /** One report each minute, each with these alarms. */
  async runWith(minutes: number, node: string, alarms: HomeAlarms): Promise<void> {
    for (let minute = 0; minute < minutes; minute++) {
      this.report(node, { alarms });
      await this.pass(MINUTE);
    }
  }

  /** One report each minute. */
  async run(minutes: number, node: string, matrix: MatrixAnswer = "ok"): Promise<void> {
    for (let minute = 0; minute < minutes; minute++) {
      this.report(node, { matrix });
      await this.pass(MINUTE);
    }
  }

  configure(...known: string[]): void {
    this.#presence.configure(new Set(known), this.now);
    this.#schedule();
  }

  get states(): Record<string, string> {
    return Object.fromEntries(this.#presence.view().map(({ node, state }) => [node, state]));
  }

  get owed(): number {
    return this.#outbox.size();
  }

  get summary(): string[] {
    return this.told.map(({ home, kind, state }) => `${home} ${kind} ${state}`);
  }
}
