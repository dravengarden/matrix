// Reports once that this Home is alive, then exits. A timer of the host starts it each
// minute. It is not part of Matrix: it still reports when Matrix hangs, and says so.
// It only reads, and only opens connections to the outside.

import { createPrivateKey, type KeyObject, sign } from "node:crypto";
import { chmod, readFile, rename, stat, statfs, writeFile } from "node:fs/promises";
import { freemem, loadavg, uptime } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { entryOfFile, type HomeAlarms, readStored } from "../src/home-alarm";
import {
  isNodeId,
  isRelease,
  type MatrixAnswer,
  MAX_REPORT_BYTES,
  type Report,
  REPORT_PATH,
  SIGNATURE_HEADER,
  signedBytes,
} from "../src/report";
import { isCount, isFields, parseJson } from "../src/values";

const TIMEOUT_MS = 10_000;
const MIB = 1024 * 1024;
/** An older list of alarms is none: Matrix writes it every few seconds. */
const OLDEST_LIST_MS = 3 * 60_000;
const MAX_FILE_BYTES = 256 * 1024;

interface Options {
  readonly node: string;
  /** Origin of the control plane. */
  readonly cloud: string;
  readonly key: KeyObject;
  /** Complete URL of the health check of Matrix. */
  readonly matrix: string;
  /** Any path on the file system whose free space counts. */
  readonly disk: string;
  /** File with the commit of the running release, if the host writes one. */
  readonly releaseFile: string | undefined;
  /** Here Matrix leaves its alarms, and gets to know which of them are stored. */
  readonly alarms: string | undefined;
}

async function readOptions(args: string[]): Promise<Options> {
  const { values } = parseArgs({
    args,
    options: {
      node: { type: "string" },
      cloud: { type: "string" },
      "key-file": { type: "string" },
      "matrix-health": { type: "string" },
      disk: { type: "string", default: "/" },
      "release-file": { type: "string" },
      alarms: { type: "string" },
    },
  });
  const { node, cloud, disk, alarms } = values;
  const matrix = values["matrix-health"];
  const keyFile = values["key-file"];
  if (!isNodeId(node)) throw new Error("--node needs an alias such as home-1");
  if (cloud === undefined || matrix === undefined || keyFile === undefined) {
    throw new Error("--cloud, --matrix-health and --key-file are needed");
  }
  const { protocol, hostname } = new URL(cloud);
  if (protocol !== "https:" && hostname !== "127.0.0.1") throw new Error("--cloud needs https");
  const key = createPrivateKey(await readFile(keyFile));
  return { node, cloud, key, matrix, disk, releaseFile: values["release-file"], alarms };
}

async function askMatrix(url: string): Promise<MatrixAnswer> {
  try {
    const response = await fetch(url, { signal: AbortSignal.timeout(TIMEOUT_MS) });
    await response.body?.cancel();
    return response.ok ? "ok" : "failing";
  } catch {
    return "unreachable";
  }
}

async function readRelease(file: string | undefined): Promise<string | null> {
  if (file === undefined) return null;
  const text = await readFile(file, "utf8").catch(() => "");
  return isRelease(text.trim()) ? text.trim() : null;
}

async function readJson(file: string): Promise<unknown> {
  try {
    if ((await stat(file)).size > MAX_FILE_BYTES) return undefined;
    return parseJson(await readFile(file, "utf8"));
  } catch {
    return undefined;
  }
}

/** What Matrix has to tell, or null if that is not known. Never an empty list instead. */
async function readAlarms(directory: string): Promise<HomeAlarms> {
  const list = await readJson(join(directory, "owed/list.json"));
  if (!isFields(list) || list["v"] !== 1) return null;
  const { written_at_ms, read_at_ms, writer_works, more, alarms } = list;
  // Matrix and this program have the same clock.
  const recent = (at: unknown): at is number =>
    isCount(at) && Math.abs(Date.now() - at) <= OLDEST_LIST_MS;
  if (!recent(written_at_ms) || !isCount(more) || !Array.isArray(alarms)) return null;
  const entries = alarms
    .map((alarm: unknown) => (isFields(alarm) ? entryOfFile(alarm) : null))
    .filter((entry) => entry !== null);
  const broken = alarms.length - entries.length;
  const complete = recent(read_at_ms);
  return { complete, written_at_ms, writer_works: writer_works === true, more, broken, entries };
}

/** The list has the most urgent first. What does not fit waits for a later minute. */
function fitting(report: Report, alarms: HomeAlarms): Report {
  if (alarms === null) return { ...report, alarms };
  const entries = [...alarms.entries];
  for (;;) {
    const more = alarms.more + alarms.entries.length - entries.length;
    const complete: Report = { ...report, alarms: { ...alarms, more, entries } };
    if (entries.length === 0 || JSON.stringify(complete).length <= MAX_REPORT_BYTES) {
      return complete;
    }
    entries.pop();
  }
}

/** What the last answer said about alarms. Only this program writes it, and Matrix reads it. */
class Memory {
  readonly #file: string;

  constructor(directory: string) {
    this.#file = join(directory, "stored/list.json");
  }

  /** An older control plane refuses a report with alarms, so it first has to offer it. */
  async taken(): Promise<boolean> {
    const memory = await readJson(this.#file);
    return isFields(memory) && memory["taken"] === true;
  }

  /** The report itself has arrived, or not, whatever becomes of this. */
  async write(answer: unknown): Promise<boolean> {
    const taken = isFields(answer) && answer["v"] === 1;
    const list = taken && Array.isArray(answer["stored"]) ? answer["stored"] : [];
    const stored = list.map(readStored).filter((pair) => pair !== null);
    const next = `${this.#file}.new`;
    try {
      await writeFile(next, JSON.stringify({ v: 1, taken, stored }));
      // Whatever the umask of the unit is: Matrix is another user.
      await chmod(next, 0o644);
      await rename(next, this.#file);
      return true;
    } catch (error) {
      process.exitCode = 1;
      console.error("cannot remember which alarms are stored:", String(error));
      return false;
    }
  }
}

/** The control plane does not take this report. */
class Refused extends Error {}

async function send(options: Options, report: Report): Promise<unknown> {
  const body = new TextEncoder().encode(JSON.stringify(report));
  const signature = sign("sha256", signedBytes(body), {
    key: options.key,
    dsaEncoding: "ieee-p1363",
  });
  const response = await fetch(new URL(REPORT_PATH, options.cloud), {
    method: "POST",
    redirect: "error",
    signal: AbortSignal.timeout(TIMEOUT_MS),
    headers: {
      "content-type": "application/json",
      [SIGNATURE_HEADER]: signature.toString("base64url"),
    },
    body,
  });
  if (response.status !== 200 && response.status !== 409) {
    const text = `the control plane answered ${response.status}`;
    throw response.status === 401 || response.status === 413 ? new Refused(text) : new Error(text);
  }
  return parseJson(await response.text());
}

/**
 * The number of a report is the time in ms, so nothing has to be stored. The cloud
 * corrects it: a wrong host clock must not look like a silent Home.
 */
async function main(options: Options): Promise<void> {
  const [matrix, release, { bavail, bsize }] = await Promise.all([
    askMatrix(options.matrix),
    readRelease(options.releaseFile),
    statfs(options.disk),
  ]);
  const health = {
    uptime_s: Math.floor(uptime()),
    load1_milli: Math.round((loadavg()[0] ?? 0) * 1000),
    mem_free_mib: Math.floor(freemem() / MIB),
    disk_free_mib: Math.floor((bavail * bsize) / MIB),
  };
  const memory = options.alarms === undefined ? null : new Memory(options.alarms);
  let alarms =
    options.alarms !== undefined && (await memory?.taken()) === true
      ? await readAlarms(options.alarms)
      : undefined;
  let offset = 0;
  let above = 0;
  let attempts = 3;
  for (let attempt = 1; attempt <= attempts; attempt++) {
    const sent_at_ms = Date.now() + offset;
    const seq = Math.max(sent_at_ms, above + 1);
    const report: Report = {
      v: 1,
      node: options.node,
      seq,
      sent_at_ms,
      release,
      matrix,
      health,
    };
    let answer: unknown;
    try {
      answer = await send(options, alarms === undefined ? report : fitting(report, alarms));
    } catch (error) {
      // Perhaps an older control plane is back. The next report comes without alarms.
      if (error instanceof Refused && alarms !== undefined) await memory?.write(undefined);
      throw error;
    }
    if (!isFields(answer)) break;
    if (answer["accepted"] === true) {
      const receipt = answer["alarms"];
      const remembered = await memory?.write(receipt);
      // An accepted probe is proof enough for this run. If the directory
      // stays unwritable, every run can still send alarms and flag the gap.
      if (
        remembered === false &&
        alarms === undefined &&
        options.alarms !== undefined &&
        isFields(receipt) &&
        receipt["v"] === 1
      ) {
        const list = await readAlarms(options.alarms);
        alarms = list === null ? null : { ...list, complete: false };
        above = seq;
        attempts++;
        continue;
      }
      console.log(JSON.stringify({ state: answer["state"], matrix, clock_offset_ms: offset }));
      return;
    }
    const { now_ms, last_seq } = answer;
    if (answer["reason"] === "clock" && isCount(now_ms)) offset = now_ms - Date.now();
    else if (answer["reason"] === "replay" && isCount(last_seq)) above = last_seq;
    else break;
  }
  throw new Error("the control plane did not accept the report");
}

await main(await readOptions(process.argv.slice(2)));
