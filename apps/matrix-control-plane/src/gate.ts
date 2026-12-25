// What a request has to pass before it reaches the object, the cheapest check first. It
// knows neither the object nor the Workers runtime, so the tests can watch each step.

import { readLimited } from "./body";
import { importedKey, SIGNATURE_BYTES, signatureBytes } from "./keys";
import {
  clockAnswer,
  MAX_REPORT_BYTES,
  parseReport,
  type Report,
  REPORT_PATH,
  type ReportAnswer,
  SIGNATURE_HEADER,
  signedBytes,
} from "./report";
import { nodeKeys, type SettingsSource, timing } from "./settings";

interface Limiter {
  limit(options: { key: string }): Promise<{ success: boolean }>;
}

export interface GateSettings extends SettingsSource {
  readonly ADDRESS_LIMIT: Limiter;
  readonly NODE_LIMIT: Limiter;
}

function refuse(status: number): Response {
  return new Response(null, { status, headers: { "cache-control": "no-store" } });
}

function respond(answer: ReportAnswer): Response {
  return Response.json(answer, {
    status: answer.accepted ? 200 : 409,
    headers: { "cache-control": "no-store" },
  });
}

/** The limits only save work. If one does not answer, a Home must not look silent. */
async function allowed(limiter: Limiter, key: string): Promise<boolean> {
  try {
    return (await limiter.limit({ key })).success;
  } catch {
    console.error(JSON.stringify({ event: "limiter_failed" }));
    return true;
  }
}

async function verified(
  report: Report,
  body: Uint8Array,
  signature: Uint8Array<ArrayBuffer>,
  settings: SettingsSource,
): Promise<boolean> {
  const pinned = nodeKeys(settings).get(report.node);
  const key = pinned === undefined ? null : await importedKey(report.node, pinned);
  if (key === null) return false;
  const ecdsa = { name: "ECDSA", hash: "SHA-256" };
  return crypto.subtle.verify(ecdsa, key, signature, signedBytes(body));
}

export async function handle(
  request: Request,
  settings: GateSettings,
  deliver: (report: Report) => Promise<ReportAnswer>,
): Promise<Response> {
  if (new URL(request.url).pathname !== REPORT_PATH) return refuse(404);
  if (request.method !== "POST") return refuse(405);
  const signature = signatureBytes(request.headers.get(SIGNATURE_HEADER) ?? "");
  if (signature?.length !== SIGNATURE_BYTES) return refuse(401);
  const length = request.headers.get("content-length") ?? "";
  if (!/^[1-9]\d{0,3}$/.test(length) || Number(length) > MAX_REPORT_BYTES) return refuse(413);
  const address = request.headers.get("cf-connecting-ip") ?? "none";
  if (!(await allowed(settings.ADDRESS_LIMIT, address))) return refuse(429);
  const body = await readLimited(request.body, MAX_REPORT_BYTES);
  if (body === "aborted") return refuse(400);
  if (body === "too long") return refuse(413);
  const report = parseReport(new TextDecoder().decode(body));
  if (report === null || !(await verified(report, body, signature, settings))) return refuse(401);
  // An old report that somebody kept must not wake the object, nor use up the node's limit.
  const wrongClock = clockAnswer(report, Date.now(), timing(settings).max_skew_ms);
  if (wrongClock !== null) return respond(wrongClock);
  if (!(await allowed(settings.NODE_LIMIT, report.node))) return refuse(429);
  return respond(await deliver(report));
}
