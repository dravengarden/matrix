// Reports once that this Home is alive, then exits. A timer of the host starts it each
// minute. It is not part of Matrix: it still reports when Matrix hangs, and says so.
// It only reads, and only opens connections to the outside.

import { createPrivateKey, type KeyObject, sign } from "node:crypto";
import { readFile, statfs } from "node:fs/promises";
import { freemem, loadavg, uptime } from "node:os";
import { parseArgs } from "node:util";
import {
  isNodeId,
  isRelease,
  type MatrixAnswer,
  type Report,
  REPORT_PATH,
  SIGNATURE_HEADER,
  signedBytes,
} from "../src/report";
import { isCount, isFields, parseJson } from "../src/values";

const TIMEOUT_MS = 10_000;
const MIB = 1024 * 1024;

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
    },
  });
  const { node, cloud, disk } = values;
  const matrix = values["matrix-health"];
  const keyFile = values["key-file"];
  if (!isNodeId(node)) throw new Error("--node needs an alias such as home-1");
  if (cloud === undefined || matrix === undefined || keyFile === undefined) {
    throw new Error("--cloud, --matrix-health and --key-file are needed");
  }
  const { protocol, hostname } = new URL(cloud);
  if (protocol !== "https:" && hostname !== "127.0.0.1") throw new Error("--cloud needs https");
  const key = createPrivateKey(await readFile(keyFile));
  return { node, cloud, key, matrix, disk, releaseFile: values["release-file"] };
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
    throw new Error(`the control plane answered ${response.status}`);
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
  let offset = 0;
  let above = 0;
  for (let attempt = 1; attempt <= 3; attempt++) {
    const sent_at_ms = Date.now() + offset;
    const seq = Math.max(sent_at_ms, above + 1);
    const answer = await send(options, {
      v: 1,
      node: options.node,
      seq,
      sent_at_ms,
      release,
      matrix,
      health,
    });
    if (!isFields(answer)) break;
    if (answer["accepted"] === true) {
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
