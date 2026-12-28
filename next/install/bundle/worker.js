// The only code that contacts the asset host. All browser-facing URLs, including
// relative imports and fonts, keep their local identity. Never forward a Request.
function verifiedBundle(origin, hashes, types) {
  let unavailableUntil = 0;
  const pathOf = (url) => new URL(url.url ?? url, self.location.origin).pathname;
  const has = (path) => Object.hasOwn(hashes, path);
  const checked = async (url, response) => {
    const path = pathOf(url);
    if (!has(path) || response.status !== 200) return undefined;
    const mime = response.headers.get("content-type")?.split(";")[0].trim().toLowerCase();
    if (!types[path.split(".").pop()]?.includes(mime)) return undefined;
    const reader = response.body?.getReader();
    if (!reader) return undefined;
    const parts = [];
    let size = 0;
    for (;;) {
      const { value, done } = await reader.read();
      if (done) break;
      size += value.byteLength;
      if (size > 25 * 1024 * 1024) {
        void reader.cancel().catch(() => undefined);
        return undefined;
      }
      parts.push(value);
    }
    const bytes = await new Blob(parts).arrayBuffer();
    const digest = await crypto.subtle.digest("SHA-256", bytes);
    return hashes[path] === btoa(String.fromCharCode(...new Uint8Array(digest))) ? bytes : undefined;
  };
  const matches = async (url, response) => Boolean(await checked(url, response.clone()));
  async function remote(path, cache, signal) {
    const response = await fetch(origin + path, {
      cache, signal, credentials: "omit", redirect: "error", referrerPolicy: "no-referrer", mode: "cors",
    });
    const headers = response.headers;
    if (headers.get("access-control-allow-origin") !== self.location.origin ||
        headers.get("cross-origin-resource-policy") !== "cross-origin" ||
        headers.get("x-content-type-options") !== "nosniff") throw new TypeError("Invalid bundle headers");
    const bytes = await checked(path, response);
    if (!bytes) throw new TypeError("Invalid bundle file");
    // Rebuild from bytes. Neither foreign headers nor the final URL can
    // affect script execution, relative imports or the local cache key.
    return new Response(bytes, {
      headers: { "Content-Type": types[path.split(".").pop()][0] },
    });
  }
  async function download(url, cache, local) {
    const path = pathOf(url);
    if (!has(path)) throw new TypeError("Missing release digest");
    if (Date.now() >= unavailableUntil) {
      const stop = new AbortController();
      let timer;
      try {
        return await Promise.race([
          remote(path, cache, stop.signal),
          new Promise((_, reject) => {
            timer = setTimeout(() => reject(new TypeError("Bundle timeout")), 3000);
          }),
        ]);
      } catch {
        stop.abort();
        // A dead host must not cost three seconds at each level of imports.
        unavailableUntil = Date.now() + 60_000;
      } finally {
        clearTimeout(timer);
      }
    }
    const response = await local(path, cache);
    if (!await matches(path, response)) throw new TypeError("Invalid local file");
    return response;
  }
  // A controlling worker can store a newer shell while its successor waits.
  // Learn only from the service HTML, never replace an existing binding.
  function learn(html) {
    const block = /<script type="application\/json" id="bundle-hashes">([^<]+)<\/script>/.exec(html);
    if (!block) return;
    for (const [path, digest] of Object.entries(JSON.parse(block[1]))) {
      if (!/^\/assets\/[\w.@-]+$/.test(path) || !/^[A-Za-z0-9+/]{43}=$/.test(digest) ||
          (has(path) && hashes[path] !== digest)) throw new TypeError("Inconsistent release");
      hashes[path] = digest;
    }
  }
  return { has, matches, download, learn };
}
