import { Database } from "bun:sqlite";
import { generateKeyPairSync, type KeyObject, sign } from "node:crypto";
import type { Alarm, Delivery, Receiver } from "../src/alarm";
import { Outbox } from "../src/outbox";
import { Presence } from "../src/presence";
import {
  type MatrixAnswer,
  type Report,
  type ReportAnswer,
  SIGNATURE_HEADER,
  signedBytes,
} from "../src/report";
import { TIMING } from "../src/settings";
import type { Sql } from "../src/sql";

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
  readonly told: Alarm[] = [];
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
    this.#outbox = new Outbox(sql, TIMING.retry_ms);
    this.#presence = new Presence(sql, this.#outbox, TIMING);
  }

  deliver(alarm: Alarm): Promise<Delivery> {
    this.attempts++;
    if (this.answer === "accepted") this.told.push(alarm);
    return Promise.resolve(this.answer);
  }

  report(node: string, change: Partial<Report> = {}): ReportAnswer {
    return this.#presence.receive(newReport(node, this.now, change), this.now);
  }

  /** Jumps from one wish of the timer to the next one, as the real timer does. */
  async pass(ms: number): Promise<void> {
    const end = this.now + ms;
    for (let turns = 0; turns < 10_000; turns++) {
      const times = [this.#presence.nextAt(), this.#outbox.nextAt()].filter((at) => at !== null);
      const next = Math.max(Math.min(...times), this.now);
      if (times.length === 0 || next > end) {
        this.now = end;
        return;
      }
      this.now = next;
      this.#presence.check(this.now);
      await this.#outbox.deliver(this, () => this.now);
    }
    throw new Error("the timer does not come to rest");
  }

  /** One report each minute. */
  async run(minutes: number, node: string, matrix: MatrixAnswer = "ok"): Promise<void> {
    for (let minute = 0; minute < minutes; minute++) {
      this.report(node, { matrix });
      await this.pass(MINUTE);
    }
  }

  forget(...known: string[]): void {
    this.#presence.keepOnly(new Set(known), this.now);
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
