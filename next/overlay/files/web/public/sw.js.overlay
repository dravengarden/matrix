// Service worker for the cowboy PWA: makes the app installable and opens it
// from this device, not from the network (docs/offline-first-sync.md §Boot).
//   - The app shell ("/") is CACHE-FIRST and refreshed in the background. A
//     weak connection is slow, not failed, so a network-first shell left the
//     installed PWA on a white page for as long as the request hung. A new
//     shell is promoted only after its boot assets are cached, so the launch
//     after a deploy is as instant as any other; the page's own build probe
//     (main.tsx) still detects the new build and offers the update.
//   - The content-hashed bundle under /assets/ is cache-first (its filenames
//     change on every build, so a cached copy is never stale).
//   - API and the unhashed root files (favicon, icons, manifest) stay
//     network-first: a stale transcript or a pinned old icon is worse than an
//     offline notice.
// VERSION names this worker's cache generation. A new value evicts the old
// caches after the next successful refresh, and the app's foreground update-check
// (main.tsx) only detects a new worker when this string changes. Every surface
// downloads the deployed build as soon as it is detected, then reloads itself
// after a visible countdown once its user is idle; a press only brings that
// reload forward.
// Do not edit the number: it is the frozen development value. The Nix web
// build (cowboy-web in flake.nix) replaces it with the source commit time,
// which grows along main, so cache generations stay numerically ordered.
const VERSION = "cowboy-v2108";
importScripts("/device-proof.js");
if (self.MatrixDeviceProof) self.MatrixDeviceProof.install();
else self.CowboyDeviceProof.install();
// A protected element can need a challenge from the worker itself. Forward
// its closed diagnostic codes to one page, not to every open client/tab.
self.addEventListener("cowboy:device-challenge", (event) => {
  void self.clients.matchAll({ type: "window" }).then((clients) => {
    const client = clients.find((candidate) => candidate.visibilityState === "visible") ?? clients[0];
    client?.postMessage({ type: "cowboy.device-challenge", detail: event.detail });
  }).catch(() => {});
});
// A cache exception is content-free evidence. Forward only a closed cause
// class to one controlled page; never a request URL, body or raw message.
async function reportCacheFailure(error) {
  const known = ["QuotaExceededError", "SecurityError", "InvalidStateError", "TypeError", "Error"];
  const cause = known.includes(error?.name) ? error.name : "unknown_error";
  try {
    const clients = await self.clients.matchAll({ type: "window" });
    const client = clients.find((candidate) => candidate.visibilityState === "visible") ?? clients[0];
    client?.postMessage({ type: "cowboy.cache-failure", cause });
  } catch (failure) {
    console.warn("cache failure report unavailable", known.includes(failure?.name) ? failure.name : "unknown_error");
  }
}
const ASSET_CACHE = `${VERSION}-assets`;
// The app shell ("/" — index.html). Served from here first; see the header.
// A redeploy is never pinned away: every launch refreshes this cache in the
// background, and the page compares its loaded entry with the deployed index
// over the network to surface the update.
const SHELL_CACHE = `${VERSION}-shell`;
// Immutable history pages (GET /api/history/:id/:page?v=<build>). Their content
// can never change (append-only log), and the `?v=` build token makes a new
// deploy use fresh urls — so cache-first is safe and a re-fetch (scroll back,
// reload, post-recycle) is zero-network. Version-prefixed so the activate
// cleanup evicts it on a SW update too.
const HISTORY_CACHE = `${VERSION}-history`;
// This generation's own notes. Version-scoped on purpose: the next deploy is a
// new VERSION with a fresh, empty state cache, so a note about a build can
// never outlive the build it was about.
const STATE_CACHE = `${VERSION}-state`;
// The deployed build was rolled back on this device because it did not start.
// The body is the number of times that has happened.
const ROLLBACK_MARK = "/cowboy-rolled-back";

self.addEventListener("install", () => {
  void self.skipWaiting();
});

self.addEventListener("activate", (event) => {
  // main.tsx owns the single navigation on controllerchange. Don't hold
  // activation (and the old client's interaction) behind storage cleanup.
  event.waitUntil(self.clients.claim());
});

let pruned = false;
async function pruneGenerations() {
  if (pruned) return;
  const keys = await caches.keys();
  // Keep the immediately previous Matrix cache generation as a rolling
  // hand-off for old clients and rollback. Never delete another app's caches.
  const matrixVersions = [...new Set(keys.flatMap((key) => {
    const match = /^(?:matrix-v|cowboy-v)(\d+)-/.exec(key);
    return match ? [Number(match[1])] : [];
  }))].sort((a, b) => b - a);
  // A delayed cleanup by an older worker must never evict a newer worker
  // or lose the current shell during a rollback to an earlier release.
  const current = Number(VERSION.replace(/^(?:matrix-v|cowboy-v)/, ""));
  const previous = matrixVersions.find((version) => version < current);
  const stale = keys.filter((key) => {
    const match = /^(?:matrix-v|cowboy-v)(\d+)-/.exec(key);
    return match != null && previous !== undefined && Number(match[1]) < previous;
  });
  for (const key of stale) await caches.delete(key);
  pruned = true;
}

const NOTIFICATION_CATEGORIES = new Set([
  "completed",
  "input",
  "permission",
  "error",
  "automation_attention",
]);
const SAFE_SESSION_ID = /^[A-Za-z0-9_-]{1,160}$/;
const SAFE_AUTOMATION_ID = /^[A-Za-z0-9_-]{1,160}$/;
const SAFE_RUN_ID = /^[A-Za-z0-9_-]{1,160}$/;
const SAFE_TAG = /^(?:matrix-|cowboy-)[A-Za-z0-9_-]{1,200}$/;
const SAFE_TASK = /^(subagent|call):[^\s#&]{1,300}$/;

/** A delegated request id is opaque (ACP also serializes string JSON-RPC
 *  ids). Split off the child only and encode the whole fragment value. */
function validNotificationInput(input) {
  if (typeof input !== "string") return false;
  const colon = input.indexOf(":");
  if (colon < 1 || !SAFE_SESSION_ID.test(input.slice(0, colon))) return false;
  const request = input.slice(colon + 1);
  if (request.length === 0 || request.length > 512) return false;
  for (const char of request) {
    const code = char.codePointAt(0);
    if (code < 32 || (code >= 127 && code <= 159) || (code >= 0xd800 && code <= 0xdfff))
      return false;
  }
  return true;
}

function unicodeScalarCount(value) {
  let count = 0;
  for (const _ of value) count += 1;
  return count;
}

function isAutomationRunNotification(message) {
  return Boolean(
    message && typeof message === "object" &&
    message.version === 2 &&
    message.destinationKind === "automation_run" &&
    NOTIFICATION_CATEGORIES.has(message.category) &&
    SAFE_AUTOMATION_ID.test(message.automationId ?? "") &&
    SAFE_RUN_ID.test(message.runId ?? "") &&
    typeof message.title === "string" && unicodeScalarCount(message.title) <= 120 &&
    typeof message.body === "string" && unicodeScalarCount(message.body) <= 140
  );
}

function validNotificationMessage(message) {
  if (isAutomationRunNotification(message)) return true;
  return Boolean(
    message && typeof message === "object" &&
    message.version === 1 &&
    NOTIFICATION_CATEGORIES.has(message.category) &&
    SAFE_SESSION_ID.test(message.sessionId ?? "") &&
    (message.input == null ||
      ((message.category === "permission" || message.category === "input") &&
        validNotificationInput(message.input))) &&
    typeof message.title === "string" && unicodeScalarCount(message.title) <= 120 &&
    typeof message.body === "string" && unicodeScalarCount(message.body) <= 240
  );
}

/** `/?session=…`, optionally focusing a delegated input or a task. */
function notificationUrl(sessionId, task, input) {
  const hash = validNotificationInput(input)
    ? `#input=${encodeURIComponent(input)}`
    : SAFE_TASK.test(task ?? "") ? `#task=${encodeURIComponent(task)}` : "";
  return `/?session=${encodeURIComponent(sessionId)}${hash}`;
}

/** `/?automation=…&run=…` for typed v2 Automation run alerts (same-origin only). */
function automationNotificationUrl(automationId, runId) {
  return `/?automation=${encodeURIComponent(automationId)}&run=${encodeURIComponent(runId)}`;
}

function showSessionNotification(message) {
  if (isAutomationRunNotification(message)) {
    const url = automationNotificationUrl(message.automationId, message.runId);
    const tag = SAFE_TAG.test(message.tag ?? "")
      ? message.tag
      : `cowboy-auto-${message.automationId}-${message.runId}`;
    return self.registration.showNotification(message.title, {
      body: message.body,
      icon: "/matrix-app-icon-192-v1.png",
      badge: "/matrix-app-icon-192-v1.png",
      tag,
      renotify: true,
      data: {
        url,
        destinationKind: "automation_run",
        automationId: message.automationId,
        runId: message.runId,
      },
    });
  }
  const url = message.test === true ? "/" : notificationUrl(message.sessionId, message.task, message.input);
  const tag = SAFE_TAG.test(message.tag ?? "") ? message.tag : `cowboy-session-${message.sessionId}`;
  return self.registration.showNotification(message.title, {
    body: message.body,
    icon: "/matrix-app-icon-192-v1.png",
    badge: "/matrix-app-icon-192-v1.png",
    tag,
    // A later burst replaces the banner and must still alert.
    renotify: true,
    data: {
      url,
      sessionId: message.test === true ? null : message.sessionId,
      task: message.task ?? null,
      input: message.input ?? null,
    },
  });
}

// --- App shell: cache-first, refreshed in the background ---------------------
// Navigations that ask for the deployed build explicitly (Desktop module
// recovery, an applied update) go to the network first.
const SHELL_NETWORK_PARAMS = ["matrix-recover", "matrix-update", "cowboy-recover", "cowboy-update"];
const BOOT_ASSET_FETCHES = 6;
let shellRefresh;
/** The build that is being stored, and whether a page has opened a newer one since. */
let storing;
let overtaken = false;
// Pages watching the refresh that is running now. The update control fills from
// this count, so every client sees one download — including a page that joined
// the refresh a navigation had already started, which is told the current count
// at once instead of waiting for the next batch.
const shellProgressPorts = new Set();
let shellProgress;

function publishShellProgress(done, total) {
  shellProgress = { type: "progress", done, total };
  for (const port of shellProgressPorts) {
    try {
      port.postMessage(shellProgress);
    } catch {
      shellProgressPorts.delete(port);
    }
  }
}

async function rollbackAttempts() {
  const hit = await caches.match(ROLLBACK_MARK, { cacheName: STATE_CACHE });
  if (!hit) return 0;
  const count = Number(await hit.text());
  return Number.isFinite(count) && count > 0 ? count : 1;
}

// Serve the newest generation that is not this one, and stop promoting the
// deployed shell until someone asks again. The two-generation retention above
// is what makes this possible: the build the user was running moments ago is
// still whole in cache, document and hashed assets alike.
async function rollbackShell() {
  const keys = await caches.keys();
  const generations = keys
    .filter((key) => /^(?:matrix-v|cowboy-v)\d+-shell$/.test(key) && key !== SHELL_CACHE)
    .sort((a, b) => Number(/\d+/.exec(b)[0]) - Number(/\d+/.exec(a)[0]));
  for (const key of generations) {
    const previous = await caches.match("/", { cacheName: key });
    if (!previous) continue;
    await (await caches.open(SHELL_CACHE)).put("/", previous.clone());
    const attempts = (await rollbackAttempts()) + 1;
    await (await caches.open(STATE_CACHE)).put(ROLLBACK_MARK, new Response(String(attempts)));
    return { ok: true, version: /(?:matrix-v|cowboy-v)\d+/.exec(key)[0], attempts };
  }
  // Nothing to fall back to. The caller keeps running whatever it has.
  return { ok: false, attempts: await rollbackAttempts() };
}

function isShellResponse(url, response) {
  return url.pathname === "/" && response.ok && response.type === "basic" &&
    /^text\/html\b/i.test(response.headers.get("content-type") ?? "");
}

async function cachedShell() {
  const current = await caches.match("/", { cacheName: SHELL_CACHE });
  if (current) return current;
  // A new worker generation starts with an empty shell cache. Until its first
  // refresh lands, the previous generation's shell still opens the app at
  // once: activation keeps that generation's hashed assets too.
  const generations = (await caches.keys())
    .filter((key) => /^(?:matrix-v|cowboy-v)\d+-shell$/.test(key) && key !== SHELL_CACHE)
    .sort((a, b) => Number(/\d+/.exec(b)[0]) - Number(/\d+/.exec(a)[0]));
  for (const key of generations) {
    const hit = await caches.match("/", { cacheName: key });
    if (hit) return hit;
  }
  return undefined;
}

// Everything a shell needs before the app can paint: the build-emitted boot
// closure (vite.config.ts `cowboy-boot-assets`, both surfaces) plus whatever
// the document itself references under /assets/.
function bootAssetUrls(html) {
  const urls = new Set();
  const block = /<script[^>]*\bid="(?:matrix-boot-assets|cowboy-boot-assets)"[^>]*>([\s\S]*?)<\/script>/.exec(html);
  if (block) {
    try {
      for (const url of JSON.parse(block[1])) {
        if (typeof url === "string" && url.startsWith("/assets/")) urls.add(url);
      }
    } catch {
      // A malformed list only loses the precache; the document scan remains.
    }
  }
  for (const match of html.matchAll(/<(?:script|link)\b[^>]*\b(?:src|href)="(\/assets\/[^"]+)"/g)) {
    urls.add(match[1]);
  }
  return [...urls];
}

function validBootAsset(url, response) {
  // "default" is a whole file this worker has put together itself.
  if (!response?.ok || !["basic", "default"].includes(response.type)) return false;
  const pathname = new URL(url.url ?? url, self.location.origin).pathname;
  const mime = response.headers.get("content-type") || "";
  if (pathname.endsWith(".js")) return /(?:javascript|ecmascript)/i.test(mime);
  if (pathname.endsWith(".css")) return /^text\/css\b/i.test(mime);
  return true;
}

async function cachedBootAsset(url, promoteTo) {
  const current = await caches.match(url, { cacheName: ASSET_CACHE });
  if (validBootAsset(url, current) && (!self.matrixBundle || await self.matrixBundle.matches(url, current))) return current;
  const hit = await caches.match(url);
  if (!validBootAsset(url, hit) || (self.matrixBundle && !await self.matrixBundle.matches(url, hit))) return undefined;
  // A boot dependency must survive eviction of its original generation.
  if (promoteTo) await promoteTo.put(url, hit.clone());
  return hit;
}

// One download per file, for the page and for the stored app together. A file is
// handed on only as a whole: WebKit waits forever for a module whose body was
// cut. The limit counts silence, not time, so a slow line gets through.
const ASSET_QUIET_MS = 15_000;
const ASSET_TRIES = 5;
/** A navigation can stay without an answer for good. */
const START_ANSWER_MS = 25_000;
const downloads = new Map();
const arrived = new Set();
/** Files a page waits for. The rest of the stored app lets them go first. */
let wanted = 0;
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function wholeAsset(url, cache, signal, progress) {
  const stop = new AbortController();
  let reader;
  const end = () => {
    // WebKit goes on with a download whose request alone was aborted.
    void reader?.cancel().catch(() => undefined);
    silent(new TypeError("The line is needed."));
    stop.abort();
  };
  let timer;
  let silent;
  // Rejects by itself. WebKit does not always end a read after an abort, and a
  // cut never reaches the reader of a cloned body, so the body is read directly.
  const silence = new Promise((_, reject) => { silent = reject; });
  silence.catch(() => undefined);
  if (signal?.aborted) end();
  signal?.addEventListener("abort", end, { once: true });
  const heard = (step) => {
    clearTimeout(timer);
    timer = setTimeout(() => {
      silent(new TypeError("The download went silent."));
      stop.abort();
    }, ASSET_QUIET_MS);
    return Promise.race([step, silence]);
  };
  try {
    const response = await heard(fetch(url, { cache, credentials: "omit", signal: stop.signal }));
    if (!validBootAsset(url, response) || !response.body) return response;
    reader = response.body.getReader();
    const parts = [];
    let size = 0;
    for (;;) {
      const { done, value } = await heard(reader.read());
      if (done) break;
      size += value.byteLength;
      progress?.(size);
      parts.push(value);
    }
    const headers = new Headers(response.headers);
    headers.delete("content-encoding");
    headers.delete("content-length");
    return new Response(new Blob(parts), { status: response.status, headers });
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener("abort", end);
  }
}

/** The deployed page, or an error after a while without an answer. */
function deployedIndex() {
  return Promise.race([
    fetch("/", { cache: "no-store", credentials: "same-origin" }),
    pause(20_000).then(() => { throw new TypeError("No answer."); }),
  ]);
}

// A page has just had the deployed one stored and is about to open it.
let updateStored = false;

/** How long a person who reloads waits for a new page before the stored one. */
const RELOAD_WAIT_MS = 4_000;

/** A person who reloads asks for the deployed page. They get it if the document
 *  and its missing files are here in time. If not, the stored page opens, the
 *  download goes on and the page offers the update. Undefined when the stored
 *  page is the deployed one, or was just fetched for an update. */
async function reloadedShell(event, cached) {
  const stored = updateStored;
  updateStored = false;
  if (stored || await rollbackAttempts() > 0) return undefined;
  const tag = cached.headers.get("etag");
  const download = (async () => {
    if (shellRefresh) return shellRefresh;
    const page = await deployedIndex();
    if (tag && page.headers.get("etag") === tag) return undefined;
    return refreshShell(page);
  })().catch(() => false);
  event.waitUntil(download);
  urgent++;
  const done = await Promise.race([download, pause(RELOAD_WAIT_MS).then(() => false)]);
  urgent--;
  return done === undefined ? undefined : await cachedShell() ?? cached;
}

/** Opened without a line before the app was stored. An installed app has no
 *  button of a browser to load again, so this page brings its own. */
function waitingPage() {
  const html = `<!doctype html><html lang="en"><meta charset="utf-8"><title>Matrix</title>
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<style>:root{color-scheme:light dark}body{margin:0;min-height:100vh;min-height:100dvh;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:16px;padding:24px;box-sizing:border-box;text-align:center;font:16px/1.4 system-ui,sans-serif}p{margin:0;max-width:32ch}button{min-height:44px;padding:0 20px;border:1px solid;border-radius:10px;background:none;color:inherit;font:600 14px/1 system-ui,sans-serif}</style>
<p role="status">Can't reach Matrix. The app is not stored on this device yet and opens once the connection is back.</p>
<button type="button">Try again</button>
<script>const open=()=>location.reload();document.querySelector("button").onclick=open;addEventListener("online",open);
setInterval(()=>fetch("/?start-probe="+Date.now(),{cache:"no-store",signal:AbortSignal.timeout(8000)}).then((page)=>{if(page.ok)open()},()=>{}),10000)</script></html>`;
  return new Response(html, {
    status: 503,
    headers: { "content-type": "text/html; charset=utf-8", "cache-control": "no-store" },
  });
}

// An update waits for the person. No file of it starts while a conversation or
// a view is on its way, and one that has started lets go of the line, once: a
// file that is asked for again is finished, so taps cannot starve an update.
const interruptible = new Map();
const yielded = new Set();
/** Reloads that wait for the new page. They get the whole line. */
let urgent = 0;
let updating = 0;
let acted = false;

// A page asks for its files in steps. The line is free after a second without one.
let neededAt = 0;
async function lineIsFree() {
  while (!urgent) {
    if (wanted > 0 || await self.matrixOpening?.()) neededAt = Date.now();
    else if (Date.now() - neededAt >= 1000) return;
    await pause(100);
  }
}

async function updateAsset(url, fresh) {
  // The page asks for this file itself. It does not wait for itself.
  if (downloads.has(url)) return downloadAsset(url, fresh);
  // Once a person has acted meanwhile, less is on the line for the next tap.
  while (updating >= (urgent || !acted ? BOOT_ASSET_FETCHES : 2)) await pause(50);
  updating++;
  try {
    for (;;) {
      if (!downloads.has(url)) await lineIsFree();
      // The page and the stored app want the same files. While this one waited,
      // the other may have stored it.
      const stored = fresh || downloads.has(url) ? undefined : await cachedBootAsset(url);
      if (stored) return stored;
      if (yielded.has(url) || downloads.has(url)) return await downloadAsset(url, fresh);
      const stop = new AbortController();
      interruptible.set(url, stop);
      try {
        return await downloadAsset(url, fresh, stop.signal);
      } catch (error) {
        if (!stop.signal.aborted) throw error;
        yielded.add(url);
      } finally {
        interruptible.delete(url);
      }
    }
  } finally {
    updating--;
  }
}

/** What the page itself has just loaded comes from the browser's cache. */
function downloadAsset(url, fresh = false, signal, progress) {
  // Without a network the page must not wait long for a font. A view without
  // its stylesheet does not open at all.
  const tries = /\.(?:js|css)$/.test(url) ? ASSET_TRIES : 2;
  let download = fresh && arrived.has(url) ? undefined : downloads.get(url);
  // A second reader needs the file now.
  if (download) interruptible.delete(url);
  if (!download) {
    download = (async () => {
      for (let attempt = 1; ; attempt++) {
        try {
          const mode = fresh || attempt > 1 ? "reload" : "default";
          const response = self.matrixBundle
            ? await self.matrixBundle.download(url, mode, wholeAsset, signal, progress)
            : await wholeAsset(url, mode, signal, progress);
          if (response.status < 500 || attempt === tries) return response;
        } catch (error) {
          if (attempt === tries || signal?.aborted) throw error;
        }
        await pause(Math.min(500 * 2 ** attempt, 5_000));
      }
    })();
    const mine = download;
    const gone = () => {
      if (downloads.get(url) !== mine) return;
      downloads.delete(url);
      arrived.delete(url);
    };
    // Until it is in the cache, a second reader still finds it here.
    download.then((response) => {
      if (!validBootAsset(url, response)) return gone();
      arrived.add(url);
      setTimeout(gone, 1000);
    }, gone);
    downloads.set(url, download);
  }
  return download.then((response) => response.clone());
}

async function cacheBootAssets(urls, fresh = false) {
  const assets = await caches.open(ASSET_CACHE);
  let next = 0;
  let done = 0;
  let failed = false;
  let lastProgress = 0;
  publishShellProgress(0, urls.length);
  async function worker() {
    while (!failed && !overtaken && next < urls.length) {
      const url = urls[next++];
      try {
        if (fresh || !await cachedBootAsset(url, assets)) {
          const asset = await updateAsset(url, fresh);
          if (!validBootAsset(url, asset)) {
            failed = true;
            return;
          }
          await assets.put(url, asset);
        }
        done++;
        // Keep the first meaningful sample for clients that distinguish a
        // streamed download from a cache hit. Coalesce subsequent samples.
        const now = Date.now();
        if (done === urls.length || (done >= BOOT_ASSET_FETCHES && now - lastProgress >= 150)) {
          publishShellProgress(done, urls.length);
          lastProgress = now;
        }
      } catch (error) {
        failed = true;
        await reportCacheFailure(error);
      }
    }
  }
  await Promise.all(Array.from({ length: Math.min(BOOT_ASSET_FETCHES, urls.length) }, worker));
  return !failed && !overtaken;
}

// Fetch the deployed shell and cache its boot assets; promote it only when the
// whole set is here, so a cached shell can always boot without the network.
function refreshShell(candidate, fresh = false) {
  // On a slow line a page can open a newer build while the first one is still
  // being stored. Storing the first would take that page back to it.
  const tag = candidate?.headers.get("etag");
  if (shellRefresh && tag && storing && tag !== storing) {
    overtaken = true;
    return shellRefresh.then(() => refreshShell(candidate, fresh));
  }
  shellRefresh ??= (async () => {
    try {
      // A device that rolled back has already watched this build fail to
      // start. Fetching it again would quietly put it back as the shell.
      if (await rollbackAttempts() > 0) return false;
      const response = candidate ?? await deployedIndex();
      if (!isShellResponse({ pathname: "/" }, response)) return false;
      storing = response.headers.get("etag");
      // A body that stays silent for good would hold back every later refresh.
      const html = await Promise.race([
        response.clone().text(),
        pause(120_000).then(() => { throw new TypeError("No document."); }),
      ]);
      self.matrixBundle?.learn(html, response);
      self.matrixSee?.(response.clone());
      const urls = bootAssetUrls(html);
      if (!await cacheBootAssets(urls, fresh)) return false;
      // Re-checked: a rollback can land while this refresh is in flight, and
      // promoting here would undo it.
      if (await rollbackAttempts() > 0 || overtaken) return false;
      await (await caches.open(SHELL_CACHE)).put("/", response);
      await pruneGenerations().catch(reportCacheFailure);
      return true;
    } catch (error) {
      await reportCacheFailure(error);
      return false;
    }
  })().finally(() => {
    shellRefresh = undefined;
    shellProgress = undefined;
    storing = undefined;
    overtaken = false;
  });
  return shellRefresh;
}

// The crash card's last resort: download every boot asset again over the cached
// copy, in case the copy is what fails. Nothing is deleted first, so losing the
// network halfway leaves an app that still opens. The press also lifts a
// rollback, and a failed download puts that mark back.
async function cleanShell() {
  while (shellRefresh) await shellRefresh;
  const attempts = await rollbackAttempts();
  const state = await caches.open(STATE_CACHE);
  await state.delete(ROLLBACK_MARK);
  while (shellRefresh) await shellRefresh;
  const ok = await refreshShell(undefined, true);
  if (!ok && attempts > 0) await state.put(ROLLBACK_MARK, new Response(String(attempts)));
  return ok;
}

// Explicit requests share one check. If a navigation had picked its HTML
// already, compare the deployed document before acknowledging it. Only a
// different build (or a failed refresh) needs a second asset scan.
let updateRefresh;
function refreshDeployedShell() {
  updateRefresh ??= (async () => {
    const background = shellRefresh;
    if (!background) return refreshShell();
    try {
      const deployed = await deployedIndex();
      if (!isShellResponse({ pathname: "/" }, deployed)) return false;
      if (await background) {
        const current = await caches.match("/", { cacheName: SHELL_CACHE });
        if (current && await current.text() === await deployed.clone().text()) return true;
      }
      return refreshShell(deployed);
    } catch (error) {
      await reportCacheFailure(error);
      return false;
    }
  })().finally(() => { updateRefresh = undefined; });
  return updateRefresh;
}

// No messages on a fast start. Only an asking tab sees its own active reads.
const receiving = new Set();
self.addEventListener("message", (event) => {
  const message = event.data;
  if (message?.type === "matrix.start-bytes") {
    const rows = [];
    for (const read of receiving) {
      if (read.client && read.client === event.source?.id) rows.push([read.file, read.size]);
    }
    event.ports[0]?.postMessage(rows);
    return;
  }
  if (message?.type === "matrix.auth-navigation") {
    event.ports[0]?.postMessage({ ready: true });
    return;
  }
  // The page asks for the deployed shell the moment it detects a deploy, long
  // before it reloads: the reload then boots the new build from cache instead of
  // racing the network, and the control that brings it forward can promise that.
  // Progress is OPT-IN, and it has to stay that way. This reply port's consumer
  // is the PREVIOUS build's client — the one asking to be replaced — and that
  // client resolves on the first message it receives, reading anything without
  // `ok` as a failed download. Streaming progress at it unasked strands it on
  // "could not be downloaded yet" for the rest of its life, retrying every
  // minute against a download that in fact succeeded. So the legacy request
  // keeps its exact one-message contract, and only a client that asks by
  // sending `progress: true` is told about batches. Never widen what an
  // unflagged `cowboy.refresh-shell` sends back.
  if (message?.type === "matrix.refresh-shell" || message?.type === "cowboy.refresh-shell") {
    const port = event.ports?.[0];
    const watching = port && message.progress === true;
    event.waitUntil((async () => {
      // A press means "try that again", so it is also what lifts a rollback.
      if (message.retry === true) {
        await (await caches.open(STATE_CACHE)).delete(ROLLBACK_MARK);
      }
      const rejected = await rollbackAttempts();
      if (rejected > 0) {
        // Still exactly one message, and still shaped for the previous
        // build: it reads the missing `ok` as "not downloaded", which is true.
        port?.postMessage({ ok: false, rolledBack: true, attempts: rejected });
        return;
      }
      if (watching) {
        shellProgressPorts.add(port);
        if (shellProgress) port.postMessage(shellProgress);
      }
      // A page can then tell a slow download from a worker the system has ended.
      const alive = watching && setInterval(() =>
        port.postMessage(shellProgress ?? { type: "progress", done: 0, total: 0 }), 5_000);
      const ok = await refreshDeployedShell();
      if (watching) updateStored = ok;
      clearInterval(alive);
      if (!port) return;
      if (watching) shellProgressPorts.delete(port);
      port.postMessage({ ok });
    })());
    return;
  }

  if (message?.type === "matrix.clean-shell") {
    const port = event.ports?.[0];
    if (!port) return;
    // Answer at once: silence is how the page recognizes an older worker.
    port.postMessage({ type: "progress", done: 0, total: 0 });
    shellProgressPorts.add(port);
    event.waitUntil(cleanShell().catch(() => false).then((ok) => {
      shellProgressPorts.delete(port);
      port.postMessage({ ok });
    }));
    return;
  }

  // The build that just replaced this one did not start. Put back the one
  // that did, and remember not to promote this deploy again.
  if (message?.type === "matrix.rollback-shell" || message?.type === "cowboy.rollback-shell") {
    const port = event.ports?.[0];
    event.waitUntil(rollbackShell().then((result) => port?.postMessage(result)));
    return;
  }
  if (
    !message ||
    (message.type !== "matrix.session-notification" &&
      message.type !== "cowboy.session-notification") ||
    !validNotificationMessage(message)
  ) return;
  event.waitUntil(showSessionNotification(message));
});

self.addEventListener("push", (event) => {
  let message;
  try {
    message = event.data?.json();
  } catch {
    return;
  }
  if (!validNotificationMessage(message)) return;
  // Every received push is shown: WebKit can revoke a subscription whose pushes
  // produce no notification. The Controller decides what not to send
  // (docs/task-notifications.md#presence).
  event.waitUntil(showSessionNotification(message));
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const data = event.notification.data;
  if (data?.url === "/") {
    const target = new URL("/", self.location.origin).href;
    event.waitUntil((async () => {
      const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
      const client = windows.find((candidate) => new URL(candidate.url).origin === self.location.origin);
      if (client) {
        await client.focus();
        return;
      }
      await self.clients.openWindow(target);
    })());
    return;
  }
  if (
    data?.destinationKind === "automation_run" &&
    SAFE_AUTOMATION_ID.test(data.automationId ?? "") &&
    SAFE_RUN_ID.test(data.runId ?? "")
  ) {
    const target = new URL(
      automationNotificationUrl(data.automationId, data.runId),
      self.location.origin,
    ).href;
    event.waitUntil((async () => {
      const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
      const client = windows.find((candidate) => new URL(candidate.url).origin === self.location.origin);
      if (client) {
        await client.navigate(target);
        await client.focus();
        return;
      }
      await self.clients.openWindow(target);
    })());
    return;
  }
  const sessionId = data && SAFE_SESSION_ID.test(data.sessionId ?? "")
    ? data.sessionId
    : null;
  if (!sessionId) return;
  const target = new URL(notificationUrl(sessionId, data.task, data.input), self.location.origin).href;
  event.waitUntil((async () => {
    const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
    const client = windows.find((candidate) => new URL(candidate.url).origin === self.location.origin);
    if (client) {
      await client.navigate(target);
      await client.focus();
      return;
    }
    await self.clients.openWindow(target);
  })());
});

self.addEventListener("fetch", (event) => {
  const { request } = event;
  if (request.method !== "GET") return;
  const url = new URL(request.url);
  if (url.origin !== self.location.origin) return;

  // A redirect or callback must reach the server even with a warm shell.
  if (url.pathname === "/auth/sign-in" || url.pathname === "/auth/callback" ||
      url.pathname === "/auth/sign-out") return;

  // The public challenge is already fetched with no-store by the page's
  // signer. A second fetch through respondWith adds no value and in WebKit
  // can turn a transient transport failure into a worker fetch error.
  if (url.pathname === "/api/auth/browser/challenge") return;

  // History is the only API cache. Ordinary page fetches already carry a
  // device proof, so let the browser handle the network and its failures.
  // In particular auth/admin GETs never consult a cache or get re-signed
  // by a second realm. Elements without a proof (e.g. protected images)
  // still use the worker signer. Navigations are handled by the server.
  if (url.pathname.startsWith("/api/auth/") || url.pathname.startsWith("/api/admin/")) {
    if (request.mode !== "navigate" && !request.headers.has("x-cowboy-browser-proof")) {
      event.respondWith(fetch(request));
    }
    return;
  }

  if (url.pathname.startsWith("/api/") && !url.pathname.startsWith("/api/history/")) {
    if (request.mode !== "navigate" && !request.headers.has("x-cowboy-browser-proof")) {
      event.respondWith(fetch(request));
    }
    return;
  }

  // Content-hashed bundle (vite emits hashed filenames under /assets/):
  // cache-first, populating the cache on first fetch. Safe to pin forever — a
  // new build produces new filenames.
  if (url.pathname.startsWith("/assets/")) {
    // The page can ask again under another address. The file is the same.
    const file = self.matrixBundle ? url.pathname : url.pathname + url.search;
    // A part the page only fetches in advance (web/lazyParts.ts). It waits its
    // turn like the files of an update and takes the line from nobody.
    const later = self.matrixBundle && url.search === "?later";
    // A font outlives the caches of the releases before this one.
    const stays = file.endsWith(".woff2") || file.endsWith(".css") ? {
      put: (path, copy) => {
        void caches.open(ASSET_CACHE).then((c) => c.put(path, copy)).catch(reportCacheFailure);
      },
    } : undefined;
    const load = () =>
      cachedBootAsset(self.matrixBundle ? file : request, stays).then((cached) => {
        if (cached) return cached;
        const keep = (resp) => {
          if (validBootAsset(url, resp)) {
            const copy = resp.clone();
            void caches.open(ASSET_CACHE).then((c) => c.put(self.matrixBundle ? file : request, copy)).catch(reportCacheFailure);
          }
          return resp;
        };
        if (later) return updateAsset(file, false).then(keep);
        // The very file the page asks for is not interrupted.
        interruptible.delete(url.pathname);
        wanted++;
        // What is on its way ends. Views ask for small parts one after the
        // other, and a file cut for each of them would start again.
        acted = true;
        const read = { client: event.clientId, file: url.pathname, size: 0 };
        receiving.add(read);
        return downloadAsset(file, false, undefined, size => {
          read.size = Math.max(read.size, size);
        }).finally(() => {
          receiving.delete(read);
          wanted--;
          neededAt = Date.now();
        }).then(keep);
      });
    // A worker starts without digests and a waiting update may have added files.
    // Never let an unknown URL fall through to an unchecked network load.
    event.respondWith(self.matrixBundle && !self.matrixBundle.has(url.pathname)
      ? self.matrixBundle.known(url.pathname, event.clientId && self.clients.get(event.clientId).then((page) => page?.url)).catch(() => false).then((known) =>
        known ? load() : self.matrixBundle.recover(url.pathname, wholeAsset))
      : load());
    return;
  }

  // The optional mvdan/sh formatter is a lazy, versioned application asset.
  // Cache it after first use so the relatively large WASM parser is paid for
  // once per release, never on startup and never on every Tool details open.
  if (url.pathname === "/shellfmt.wasm" || url.pathname === "/wasm_exec.js") {
    event.respondWith(
      caches.match(request).then((cached) => {
        if (cached) return cached;
        return fetch(request).then((resp) => {
          if (resp.ok && resp.type === "basic") {
            const copy = resp.clone();
            void caches.open(ASSET_CACHE).then((cache) => cache.put(request, copy)).catch(reportCacheFailure);
          }
          return resp;
        });
      }),
    );
    return;
  }

  // Immutable history pages: cache-first (see HISTORY_CACHE). The `?v=` build
  // token guarantees a redeployed/format-changed page is a fresh url, so a
  // cached hit is never stale for the running version.
  if (url.pathname.startsWith("/api/history/")) {
    event.respondWith(
      caches.match(request).then((cached) => {
        if (cached) return cached;
        return fetch(request).then((resp) => {
          // Only cache complete pages; the still-growing latest page must not be
          // pinned. A complete page is `no-store` for the HTTP cache, which
          // sign-out cannot clear, and is marked for this cache, which it can.
          // `immutable` is how a Controller from before that split says so.
          const cacheable = resp.headers.get("x-cowboy-history") === "complete" ||
            resp.headers.get("cache-control")?.includes("immutable");
          if (resp.ok && resp.type === "basic" && cacheable) {
            const copy = resp.clone();
            void caches.open(HISTORY_CACHE).then((c) => c.put(request, copy)).catch(reportCacheFailure);
          }
          return resp;
        });
      }),
    );
    return;
  }

  // Navigations: the cached shell answers at once and the deployed one is
  // fetched behind it (see the header). Only a device with no shell at all, or
  // an explicit request for the deployed build, waits for the network.
  if (request.mode === "navigate") {
    // The system-Safari Passkey ceremony is a short-lived security surface,
    // not the application shell. Never cache it as the offline root document.
    if (url.pathname === "/passkey.html") {
      event.respondWith(fetch(request));
      return;
    }
    // Retained frame-route defense (req-934h0v) carries its own
    // network-denying headers; never answer it with, or cache it as, a shell.
    // (Chromium already skips workers for its opaque sandboxed frame.)
    if (url.pathname.startsWith("/app-shell") || url.pathname.startsWith("/mcp-app/")) return;
    // The admin console is a separate Vite entry. Never pin /admin, /admin/*,
    // or /admin.html as the PWA shell and never serve the chat shell when
    // /admin is offline. A successful admin navigation must not write SHELL_CACHE["/"].
    if (
      url.pathname === "/admin" ||
      url.pathname.startsWith("/admin/") ||
      url.pathname === "/admin.html"
    ) {
      event.respondWith(fetch(request));
      return;
    }
    event.respondWith((async () => {
      const wantsDeployed = SHELL_NETWORK_PARAMS.some((name) => url.searchParams.has(name));
      if (!wantsDeployed) {
        const cached = await cachedShell();
        if (cached) {
          const reloaded = ["no-cache", "reload"].includes(request.cache) && await reloadedShell(event, cached);
          if (reloaded) return reloaded;
          event.waitUntil(refreshShell());
          return cached;
        }
      }
      try {
        const answer = fetch(request);
        // A stored app opens instead of a line that does not answer.
        const slow = pause(8_000).then(cachedShell);
        const never = pause(START_ANSWER_MS).then(() => { throw new TypeError("No answer."); });
        const resp = await Promise.race([answer, slow.then((stored) => stored ?? answer), never]);
        // Only the app document may become the shell. A shell-network parameter
        // works on any URL, and whatever else answers it (a script, a public
        // file) would otherwise open as the app on the next launch.
        if (isShellResponse(url, resp)) {
          // The navigating client needs the HTML now, but even an explicit
          // recovery visit cannot promote a half-downloaded shell. Otherwise
          // a transient 502 on a lazy boot chunk poisons the next offline boot.
          event.waitUntil(refreshShell(resp.clone()));
        } else {
          event.waitUntil(refreshShell());
        }
        return resp;
      } catch {
        return (await cachedShell()) ?? waitingPage();
      }
    })());
    return;
  }

  // Everything else — unhashed root files (favicon, icons, manifest):
  // network-first. Fall back to cache only when offline.
  event.respondWith(
    fetch(request).catch(async () => (await caches.match(request)) ?? Response.error()),
  );
});
