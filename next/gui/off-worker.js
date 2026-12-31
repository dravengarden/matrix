/** @type {MatrixWorker} */
const offWorker = /** @type {typeof self & MatrixWorker} */ (self);
// Prepend only to the old-off service worker.
// Never replace a worker that has pages. Chromium can lose the navigation that
// arrives while it stops the busy old one, and that load then never ends. The
// old worker stores the deployed page, and the new one starts after it.
offWorker.addEventListener("install", (event) => event.stopImmediatePropagation());
// Element loads do not go through window.fetch. Refuse old resources before
// device proof or cache.
offWorker.addEventListener("fetch", (event) => {
  const url = new URL(event.request.url);
  // Signed service reads and update probes must never fall back to CacheStorage.
  if (url.origin === offWorker.location.origin && (url.pathname.startsWith("/v1/") ||
      (url.pathname === "/" && event.request.mode !== "navigate"))) {
    event.stopImmediatePropagation();
    return;
  }
  if (
    url.origin === offWorker.location.origin &&
    (url.pathname.startsWith("/api/") || url.pathname === "/ws")
  ) {
    event.stopImmediatePropagation();
    event.respondWith(new Response("Only the copy on this device is available.", { status: 410 }));
  }
});

// A cached navigation can precede the adapter. Keep the original recovery
// check if the page never starts. A tap interrupts a speculative check.
/** @type {Map<string,number>} */
const openingPages = new Map();
/** @type {AbortController|undefined} */
let checkingShell;
offWorker.addEventListener("message", event => {
  /** @type {unknown} */
  const data=event.data;
  if (typeof data!=="object"||data===null||!("type" in data)||data.type!=="matrix.opening"||
      event.source==null||!("id" in event.source)||event.source.id==="") return;
  if ("busy" in data && data.busy===true) {
    openingPages.set(event.source.id, Date.now());
    checkingShell?.abort();
    yieldLine();
  } else openingPages.delete(event.source.id);
});

/** Whether a conversation is on its way. A page can end without saying so. */
offWorker.matrixOpening = async () => {
  for (const [id, since] of openingPages)
    if (Date.now() - since > 30_000 || await offWorker.clients.get(id) == null) openingPages.delete(id);
  return openingPages.size > 0;
};

offWorker.refreshAfterOpening = async function refreshAfterOpening() {
  await pause(3000);
  for (let i = 0; openingPages.size > 0 && i < 60; i++) {
    for (const id of openingPages.keys()) if (await offWorker.clients.get(id) == null) openingPages.delete(id);
    if (openingPages.size > 0) await pause(500);
  }
  if (shellRefresh != null || checkingShell != null || await rollbackAttempts() > 0 || openingPages.size > 0) return;
  const check = new AbortController();
  checkingShell = check;
  const timeout = setTimeout(() => check.abort(), 20000);
  try {
    const response = await conditionalShell(check.signal);
    if (check.signal.aborted) return;
    // A new page is on its way. Neither the next tap nor the time limit may
    // throw it away: on a slow line it would never arrive.
    clearTimeout(timeout);
    checkingShell = undefined;
    await refreshShell(response);
  } catch {
    // Offline or a new selection. The page also checks on return.
  } finally {
    clearTimeout(timeout);
    checkingShell = undefined;
  }
}

// The deployed document as this device has read it last, also while its files
// are still on their way. The page and the worker share it, so neither reads
// what the other one has just read. The service confirms it each time.
offWorker.matrixSeen = undefined;
offWorker.matrixSee = (response) => {
  offWorker.matrixSeen = response;
  void caches.open("matrix-seen").then((cache) => cache.put("/matrix-seen", response.clone())).catch(() => undefined);
};
offWorker.matrixHeld = async () =>
  await caches.match("/matrix-seen", { cacheName: "matrix-seen" }).catch(() => undefined) ??
    offWorker.matrixSeen?.clone() ?? await cachedShell();

/** @param {AbortSignal} [signal] */
async function conditionalShell(signal) {
  const cached = await offWorker.matrixHeld();
  const tag = cached?.headers.get("etag");
  const response = await fetch("/", {
    ...(signal===undefined?{}:{signal}), cache: "no-store", credentials: "same-origin",
    headers: tag != null && tag !== "" ? { "If-None-Match": tag } : {},
  });
  return tag != null && tag !== "" && response.status === 304 ? cached : response;
}
