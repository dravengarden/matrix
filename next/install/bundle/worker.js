// The only code that contacts the asset host. All browser-facing URLs, including
// relative imports and fonts, keep their local identity. Never forward a Request.
globalThis.verifiedBundle = function verifiedBundle(origin, hashes, types) {
  let unavailableUntil = 0;
  // Undefined until we see the service shell. A plain release permits only
  // local delivery. Only its boot files may use the ordinary offline cache.
  let plainBoot;
  let restoring;
  // One silence for the whole host: files that share a slow line wait for each
  // other, so a single one says nothing about it.
  let heardAt = 0;
  // A place near the person served this page. It has the files too, and the
  // static host can be far away or silent from there.
  let placed = false;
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
  const checked = async (url, response, heard, signal) => {
    const path = pathOf(url);
    if (!has(path) || response.status !== 200) return undefined;
    const mime = response.headers.get("content-type")?.split(";")[0].trim().toLowerCase();
    if (!types[path.split(".").pop()]?.includes(mime)) return undefined;
    const reader = response.body?.getReader();
    if (!reader) return undefined;
    // WebKit goes on with a download whose request alone was aborted.
    signal?.addEventListener("abort", () => void reader.cancel().catch(() => undefined), { once: true });
    const parts = [];
    let size = 0;
    for (;;) {
      const { value, done } = await reader.read();
      heard?.(size + (value?.byteLength ?? 0));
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
  async function remote(path, cache, signal, progress) {
    const response = await fetch(origin + path, {
      cache, signal, credentials: "omit", redirect: "error", referrerPolicy: "no-referrer", mode: "cors",
    });
    heardAt = Date.now();
    const headers = response.headers;
    if (headers.get("access-control-allow-origin") !== self.location.origin ||
        headers.get("cross-origin-resource-policy") !== "cross-origin" ||
        headers.get("x-content-type-options") !== "nosniff") throw new TypeError("Invalid bundle headers");
    const bytes = await checked(path, response, (size) => { heardAt = Date.now(); progress?.(size); }, signal);
    if (!bytes) throw new TypeError("Invalid bundle file");
    // Rebuild from bytes. Neither foreign headers nor the final URL can
    // affect script execution, relative imports or the local cache key.
    return new Response(bytes, {
      headers: { "Content-Type": types[path.split(".").pop()][0] },
    });
  }
  /** Resolves once the host has said nothing for a while. */
  async function silence(signal) {
    const started = Date.now();
    while (!signal.aborted) {
      const heard = Date.now() - heardAt < 60_000;
      const left = Math.max(started, heardAt) + (heard ? 6000 : 3000) - Date.now();
      if (left <= 0) return;
      await new Promise((done) => setTimeout(done, left));
    }
  }
  async function nearby(path, cache, local, signal) {
    const response = await local(path, cache, signal);
    if (!await matches(path, response)) throw new TypeError("Invalid local file");
    return response;
  }
  async function download(url, cache, read, signal, progress) {
    const local = (file, mode, stop) => read(file, mode, stop, progress);
    const path = pathOf(url);
    await restore();
    if (plainBoot && !has(path)) return local(path, cache);
    if (!has(path)) throw new TypeError("Missing release digest");
    if (!plainBoot && placed) {
      try {
        return await nearby(path, cache, local, signal);
      } catch {
        signal?.throwIfAborted();
      }
    }
    if (!plainBoot && Date.now() >= unavailableUntil) {
      const stop = new AbortController();
      const end = () => stop.abort();
      if (signal?.aborted) end();
      signal?.addEventListener("abort", end, { once: true });
      try {
        const far = remote(path, cache, stop.signal, progress);
        const first = await Promise.race([
          far.then((response) => ({ response }), () => ({})),
          silence(stop.signal),
        ]);
        if (first?.response) return first.response;
        signal?.throwIfAborted();
        // A dead host must not cost this wait at each level of imports.
        unavailableUntil = Date.now() + 60_000;
        // Silent, not refused: what has arrived may still become the file.
        if (!first) {
          const near = nearby(path, cache, local, stop.signal);
          return await Promise.any([
            Promise.race([
              far.then((response) => {
                unavailableUntil = 0;
                return response;
              }),
              // Neither has it. The caller asks again, a silent host never would end.
              near.then(() => new Promise(() => undefined), async (error) => {
                await silence(stop.signal);
                throw error;
              }),
            ]),
            near,
          ]);
        }
      } finally {
        signal?.removeEventListener("abort", end);
        stop.abort();
      }
    }
    return nearby(path, cache, local, signal);
  }
  // Never replace an existing binding.
  function add(entries) {
    for (const [path, digest] of entries) {
      if (!/^\/assets\/[\w.@-]+$/.test(path) || !valid(digest) ||
          (has(path) && hashes[path] !== digest)) throw new TypeError("Inconsistent release");
    }
    for (const [path, digest] of entries) hashes[path] = digest;
  }
  // A controlling worker can store a newer shell while its successor waits.
  // Learn only from the service.
  function learn(html, response) {
    const source = new URL(response.url);
    if (!isShellResponse(source, response) || response.redirected ||
        source.origin !== self.location.origin || source.pathname !== "/") {
      throw new TypeError("Expected the service index");
    }
    placed = response.headers.has("matrix-place");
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
    add(entries);
    apart = entries.find(([path]) => APART.test(path))?.[0];
    plainBoot = null;
  }
  // The page names the files it starts from, and one that names its other files.
  const APART = /^\/assets\/release-files-[0-9a-f]{64}\.js$/;
  let apart;
  const parts = new Map();
  async function readApart() {
    const path = apart;
    if (!path) return;
    if (!parts.has(path)) {
      parts.set(path, (async () => {
        let file = await cachedBootAsset(path);
        if (!file) {
          file = await downloadAsset(path);
          // The stored app needs it too, and then finds it here.
          const copy = file.clone();
          await caches.open(ASSET_CACHE).then((cache) => cache.put(path, copy)).catch(() => undefined);
        }
        add(Object.entries(await file.json()));
      })().catch(() => { parts.delete(path); }));
    }
    await parts.get(path);
  }
  // The worker carries no digests itself. A stored page names its own files.
  // An open page of an earlier release can still ask for one of its files after
  // a newer page was stored: only then the list of all kept releases is read.
  async function known(path, page) {
    await restore();
    if (has(path) || plainBoot) return has(path);
    // On a new device the browser still holds the document it has just opened.
    if (page && !self.matrixSeen) {
      opening ??= Promise.resolve(page).then((page) => fetch(page || "/", {
        cache: "only-if-cached", mode: "same-origin", credentials: "same-origin", redirect: "error",
      })).then(async (response) => {
        const seen = response.clone();
        learn(await response.text(), response);
        self.matrixSee(seen);
      }).catch(() => undefined).finally(() => { opening = undefined; });
      await opening;
      if (has(path) || plainBoot) return has(path);
    }
    await readApart();
    if (has(path)) return true;
    await refresh();
    if (!has(path) && !plainBoot) await readApart();
    if (!has(path) && !plainBoot) await readList();
    return has(path);
  }
  let opening;
  let listing;
  let listedAt = 0;
  function readList() {
    if (Date.now() - listedAt < 60_000) return listing;
    listedAt = Date.now();
    listing = (async () => {
      const response = await fetch("/bundle-hashes.json", {
        cache: "no-cache", credentials: "omit", redirect: "error",
        referrerPolicy: "no-referrer", signal: AbortSignal.timeout(60_000),
      });
      if (response.ok && response.type === "basic") add(Object.entries(await response.json()));
    })().catch(() => { listedAt = 0; });
    return listing;
  }
  // Check stored bytes before attempting any I/O over the network. Unknown
  // names never reach the static host.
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
      const tag = (await self.matrixHeld())?.headers.get("etag");
      const response = await fetch("/", {
        cache: "no-store", credentials: "omit", redirect: "error",
        referrerPolicy: "no-referrer", signal: AbortSignal.timeout(60_000),
        headers: tag ? { "If-None-Match": tag } : {},
      });
      if (response.status === 304) return;
      if (!response.ok) throw new TypeError("No index");
      const seen = response.clone();
      learn(await response.text(), response);
      self.matrixSee(seen);
    })().finally(() => { refreshing = undefined; });
    return refreshing;
  }
  return { has, known, matches, download, learn, recover };
};
