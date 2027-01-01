// A second TLS server with a real CORS boundary, no Playwright routing.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import type { OutgoingHttpHeaders, ServerResponse } from "node:http";
import { createSecureServer } from "node:http2";
import { extname, join } from "node:path";

export const bundle = process.env["BUNDLE_TEST"] === "1";
export const remote = "https://localhost:34871";
export const missing = "https://unresolvable.invalid";
export const fonts = { ".woff": "font/woff", ".woff2": "font/woff2", ".ttf": "font/ttf" };
export const scenarios = ["normal", "lazy", "privacy", "unlisted", "dns", "hang", "404", "content", "swapped", "old", "header", "cors", "live", "fast"];
export let fault = "";
export const edgeRequests: string[] = [];
const violations: string[] = [];
export function scenario(name: string) {
  fault = name;
  edgeRequests.length = 0;
}
export function assertPrivate() {
  // Consume this round's evidence even when the assertion throws.
  assert.deepEqual(violations.splice(0), []);
}

export async function secondServer(key: Buffer, cert: Buffer, site: string, root: string,
  types: Readonly<Record<string, string>>, offline: () => boolean,
  /** A phone reaches both hosts over the same line. */
  line: (path: string, bytes: Buffer, reply: ServerResponse, headers: OutgoingHttpHeaders) => void) {
  async function script(page: string, prefix: string) {
    const html = await readFile(join(page, "index.html"), "utf8");
    const path = html.match(new RegExp('src="(/assets/' + prefix + '-[^"]+\\.js)"'))?.[1];
    assert(path);
    return path;
  }
  const swap = await script(root, "main");
  const earlier = process.env["PAGE_BEFORE"];
  assert(earlier);
  const old = await script(earlier, "adapter");
  // A release can keep the adapter. Only the case with an old file needs two.
  const same = old === await script(root, "adapter");
  const server = createSecureServer({ allowHTTP1: true, key, cert }, (ask, answer) => {
    if (offline()) return void answer.destroy();
    const path = ask.url ?? "";
    const problems = [
      ...["cookie", "authorization", "referer", "x-session-token"].filter(key => ask.headers[key] !== undefined),
      ...(path.includes("n-second") ? ["session"] : []),
      ...(ask.headers.origin !== site ? ["origin"] : []),
      ...(!/^\/assets\/[\w.@-]+$/.test(path) ? ["path"] : []),
    ];
    if (problems.length) {
      // Never print a credential or an unexpected request URL.
      violations.push(problems.join(", "));
      return void answer.destroy();
    }
    edgeRequests.push(path);
    assert(fault !== "old" || !same, "the old file is the new one");
    if (fault === "hang") return;
    if (fault === "404") return void answer.writeHead(404).end();
    const source = fault === "swapped" ? join(root, swap) :
      fault === "old" ? join(earlier, old) : join(root, path);
    void readFile(source).then((bytes) => {
      if (answer.destroyed) return;
      const headers = {
        "content-type": fault === "header" ? "text/html" : types[extname(path)] ?? "application/octet-stream",
        "access-control-allow-origin": fault === "cors" ? "https://other.invalid" : site,
        "access-control-expose-headers": "Access-Control-Allow-Origin, Cross-Origin-Resource-Policy, X-Content-Type-Options",
        "cross-origin-resource-policy": "cross-origin",
        "x-content-type-options": "nosniff",
      };
      const wrong = fault === "content" || (fault === "lazy" && path.endsWith(".ttf"));
      line(path, wrong ? Buffer.from("globalThis.corrupt = true;") : bytes, answer as unknown as ServerResponse, headers);
    }, () => answer.writeHead(404).end());
  });
  server.on("sessionError", () => undefined);
  await new Promise<void>((done) => server.listen(34871, "127.0.0.1", done));
  return server;
}
