// Checks every program file of a page against the digests that came with it. All
// of them come from the address of the page: the service, or the place near the
// person that stands in front of it.
globalThis.verifiedBundle = function verifiedBundle(hashes, types) {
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
  async function matches(url, response) {
    try {
      const path = pathOf(url);
      if (!has(path) || response.status !== 200) return false;
      const mime = response.headers.get("content-type")?.split(";")[0].trim().toLowerCase();
      if (!types[path.split(".").pop()]?.includes(mime)) return false;
      const digest = await crypto.subtle.digest("SHA-256", await response.clone().arrayBuffer());
      return hashes[path] === btoa(String.fromCharCode(...new Uint8Array(digest)));
    } catch {
      return false;
    }
  }
  async function download(url, cache, read, signal, progress) {
    const path = pathOf(url);
    await restore();
    if (plainBoot && !has(path)) return read(path, cache);
    if (!has(path)) throw new TypeError("Missing release digest");
    const response = await read(path, cache, signal, progress);
    if (await matches(path, response)) return response;
    if (response.status !== 200) throw new TypeError("No file.");
    // The place near the person hands out its own copy. This asks past it: the
    // service checks its file at each read.
    const own = await read(path + "?from=service", "reload", signal, progress);
    if (!await matches(path, own)) throw new TypeError("Invalid file");
    return own;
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
  // Check stored bytes before attempting any I/O over the network.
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
