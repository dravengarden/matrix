// Prepend only to the old-off service worker.
// Never replace a worker that has pages. Chromium can lose the navigation that
// arrives while it stops the busy old one, and that load then never ends. The
// old worker stores the deployed page, and the new one starts after it.
self.addEventListener("install", (event) => event.stopImmediatePropagation());
// Element loads do not go through window.fetch. Refuse old resources before
// device proof or cache.
self.addEventListener("fetch", (event) => {
  const url = new URL(event.request.url);
  // Signed service reads and update probes must never fall back to CacheStorage.
  if (url.origin === self.location.origin && (url.pathname.startsWith("/v1/") ||
      (url.pathname === "/" && event.request.mode !== "navigate"))) {
    event.stopImmediatePropagation();
    return;
  }
  if (
    url.origin === self.location.origin &&
    (url.pathname.startsWith("/api/") || url.pathname === "/ws")
  ) {
    event.stopImmediatePropagation();
    event.respondWith(new Response("Only the copy on this device is available.", { status: 410 }));
  }
});

// A cached navigation can precede the adapter. Keep the original recovery
// check if the page never starts. A tap interrupts a speculative check.
const openingPages = new Set();
let checkingShell;
self.addEventListener("message", event => {
  if (event.data?.type !== "matrix.opening" || !event.source?.id) return;
  if (event.data.busy) {
    openingPages.add(event.source.id);
    checkingShell?.abort();
  } else openingPages.delete(event.source.id);
});

async function refreshAfterOpening() {
  await pause(3000);
  for (let i = 0; openingPages.size && i < 60; i++) {
    for (const id of openingPages) if (!await self.clients.get(id)) openingPages.delete(id);
    if (openingPages.size) await pause(500);
  }
  if (shellRefresh || checkingShell || await rollbackAttempts() > 0 || openingPages.size) return;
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

async function conditionalShell(signal) {
  const cached = await cachedShell();
  const tag = cached?.headers.get("etag");
  const response = await fetch("/", {
    signal, cache: "no-store", credentials: "same-origin",
    headers: tag ? { "If-None-Match": tag } : {},
  });
  return tag && response.status === 304 ? cached : response;
}
