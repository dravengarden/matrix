// The only code that contacts the asset host. All browser-facing URLs, including
// relative imports and fonts, keep their local identity. Never forward a Request.
function verifiedBundle(origin, hashes, types) {
  let unavailableUntil = 0;
  // Undefined until we see the service shell. A plain release permits only
  // local delivery. Only its boot files may use the ordinary offline cache.
  let plainBoot;
  let restoring;
  async function restore() {
    if (plainBoot !== undefined) return;
    restoring ??= (async () => {
      const shell = await cachedShell();
      if (!shell) return;
      const html = await shell.text();
      // A concurrent refresh from the service takes precedence.
      if (plainBoot === undefined) learn(html, shell);
    })().catch(() => {}).finally(() => { restoring = undefined; });
    await restoring;
  }
  const pathOf = (url) => new URL(url.url ?? url, self.location.origin).pathname;
  const valid = (digest) => typeof digest === "string" && /^[A-Za-z0-9+/]{43}=$/.test(digest);
  const has = (path) => Object.hasOwn(hashes, path) && valid(hashes[path]);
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
  async function matches(url, response) {
    try {
      return Boolean(await checked(url, response.clone()));
    } catch {
      return false;
    }
  }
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
    await restore();
    if (plainBoot && !has(path)) return local(path, cache);
    if (!has(path)) throw new TypeError("Missing release digest");
    if (!plainBoot && Date.now() >= unavailableUntil) {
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
  function learn(html, response) {
    const source = new URL(response.url);
    if (!isShellResponse(source, response) || response.redirected ||
        source.origin !== self.location.origin || source.pathname !== "/") {
      throw new TypeError("Expected the service index");
    }
    const block = /<script type="application\/json" id="bundle-hashes">([^<]+)<\/script>/.exec(html);
    if (!block) {
      // Never interpret an incomplete verified page as a switch back.
      if (html.includes("matrix-bundle") || html.includes('id="bundle-hashes"') ||
          !html.includes('data-old="off"') || !html.includes("</html>")) {
        throw new TypeError("Incomplete service index");
      }
      plainBoot = new Set(bootAssetUrls(html));
      return;
    }
    const entries = Object.entries(JSON.parse(block[1]));
    for (const [path, digest] of entries) {
      if (!/^\/assets\/[\w.@-]+$/.test(path) || !valid(digest) ||
          (has(path) && hashes[path] !== digest)) throw new TypeError("Inconsistent release");
    }
    for (const [path, digest] of entries) hashes[path] = digest;
    plainBoot = null;
  }
  // After idle termination the installed script predates the cached shell.
  // Restore its bindings and check stored bytes before attempting any I/O
  // over the network. Unknown names never reach the static host.
  let refreshing;
  async function recover(path, local) {
    try {
      await restore();
      if (has(path)) {
        const hit = await cachedBootAsset(path);
        if (hit) return hit;
      } else if (plainBoot?.has(path)) {
        const hit = await caches.match(path);
        if (validBootAsset(path, hit)) return hit;
      }
      if (!has(path) && !plainBoot) await refresh();
      if (plainBoot && !has(path)) return await local(path, "reload");
      if (has(path)) {
        const response = await local(path, "reload");
        if (await matches(path, response)) return response;
      }
    } catch {
      // No trustworthy digest or no complete local file.
    }
    return new Response(null, { status: 404 });
  }
  function refresh() {
    refreshing ??= (async () => {
      const response = await fetch("/", {
        cache: "no-store", credentials: "omit", redirect: "error",
        referrerPolicy: "no-referrer", signal: AbortSignal.timeout(15000),
      });
      if (!response.ok) throw new TypeError("No index");
      learn(await response.text(), response);
    })().finally(() => { refreshing = undefined; });
    return refreshing;
  }
  return { has, matches, download, learn, recover };
}
