import type { Fleet } from "./fleet";
import {
  MAX_REPORT_BYTES,
  parseReport,
  type Report,
  REPORT_PATH,
  SIGNATURE_HEADER,
  signedBytes,
} from "./report";
import { type NodeKeys, nodeKeys, type SettingsSource } from "./settings";

export { Fleet } from "./fleet";

interface Env extends SettingsSource {
  readonly FLEET: DurableObjectNamespace<Fleet>;
}

const ECDSA = { name: "ECDSA", namedCurve: "P-256", hash: "SHA-256" } as const;

function base64url(text: string): Uint8Array<ArrayBuffer> | null {
  if (!/^[\w-]{1,128}$/.test(text)) return null;
  try {
    return Uint8Array.fromBase64(text, { alphabet: "base64url" });
  } catch {
    return null;
  }
}

/** The report, if it was signed with the key of the node that it names. */
async function authenticated(
  body: Uint8Array<ArrayBuffer>,
  signature: string,
  keys: NodeKeys,
): Promise<Report | null> {
  const report = parseReport(new TextDecoder().decode(body));
  const key = report === null ? undefined : keys.get(report.node);
  const point = key === undefined ? null : base64url(key);
  const signed = base64url(signature);
  if (point === null || signed === null) return null;
  const imported = await crypto.subtle.importKey("raw", point, ECDSA, false, ["verify"]);
  return (await crypto.subtle.verify(ECDSA, imported, signed, signedBytes(body))) ? report : null;
}

function refuse(status: number): Response {
  return new Response(null, { status, headers: { "cache-control": "no-store" } });
}

export default {
  async fetch(request, env): Promise<Response> {
    const url = new URL(request.url);
    if (url.pathname !== REPORT_PATH) return refuse(404);
    if (request.method !== "POST") return refuse(405);
    const length = Number(request.headers.get("content-length") ?? Number.NaN);
    if (!(length > 0 && length <= MAX_REPORT_BYTES)) return refuse(413);
    const body = new Uint8Array(await request.arrayBuffer());
    const signature = request.headers.get(SIGNATURE_HEADER) ?? "";
    // Nothing reaches the object, and costs its time, without a valid signature.
    const report = await authenticated(body, signature, nodeKeys(env));
    if (report === null) return refuse(401);
    const answer = await env.FLEET.getByName("fleet").report(report);
    return Response.json(answer, {
      status: answer.accepted ? 200 : 409,
      headers: { "cache-control": "no-store" },
    });
  },

  async scheduled(_controller, env): Promise<void> {
    await env.FLEET.getByName("fleet").look();
  },
} satisfies ExportedHandler<Env>;
