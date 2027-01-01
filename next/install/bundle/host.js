// The asset host. It knows public program files only, and hands each one out as
// it was packed at build time. Cloudflare packs by itself too, but in a hurry:
// that is about a quarter larger. A header rule alone cannot do this, because
// the host would then pack the packed file once more.
const TYPES = {
  js: "text/javascript",
  css: "text/css",
  woff: "font/woff",
  woff2: "font/woff2",
  ttf: "font/ttf",
};

/** Whether the browser reads this form. The host replaces the header itself. */
export function reads(request) {
  const accepted = request.cf?.clientAcceptEncoding ?? request.headers.get("accept-encoding") ?? "";
  return accepted.split(",").some((part) => {
    const [name, ...rest] = part.trim().toLowerCase().split(/\s*;\s*/);
    return name === "br" && !rest.some((it) => /^q=0(?:\.0*)?$/.test(it));
  });
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const [, name, kind] = /^\/assets\/([\w@.-]+\.([a-z0-9]+))$/.exec(url.pathname) ?? [];
    if (!name || !Object.hasOwn(TYPES, kind)) return new Response(null, { status: 404 });
    if (request.method !== "GET" && request.method !== "HEAD") return new Response(null, { status: 405 });
    const stored = (path) => env.ASSETS.fetch(new Request(new URL(path, url.origin)));
    const headers = {
      "Content-Type": TYPES[kind],
      "Cache-Control": "public, max-age=31536000, immutable",
      "Access-Control-Allow-Origin": env.PAGE_ORIGIN,
      "Access-Control-Expose-Headers": "Access-Control-Allow-Origin, Cross-Origin-Resource-Policy, X-Content-Type-Options",
      "Cross-Origin-Resource-Policy": "cross-origin",
      "X-Content-Type-Options": "nosniff",
      "Vary": "Accept-Encoding",
    };
    const body = (answer) => (request.method === "HEAD" ? null : answer.body);
    if (reads(request)) {
      const packed = await stored(`/packed/${name}.br`);
      if (packed.status === 200)
        return new Response(body(packed), { headers: { ...headers, "Content-Encoding": "br" }, encodeBody: "manual" });
    }
    const plain = await stored(url.pathname);
    if (plain.status !== 200) return new Response(null, { status: 404 });
    return new Response(body(plain), { headers });
  },
};
