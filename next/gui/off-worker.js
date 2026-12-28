// Prepend only to the old-off service worker.
// Never replace a worker that has pages. Chromium can lose the navigation that
// arrives while it stops the busy old one, and that load then never ends. The
// old worker stores the deployed page, and the new one starts after it.
self.addEventListener("install", (event) => event.stopImmediatePropagation());
// Element loads do not go through window.fetch. Refuse old resources before
// device proof or cache.
self.addEventListener("fetch", (event) => {
  const url = new URL(event.request.url);
  // The terminal is never an offline document or a replacement for the chat shell.
  if (url.origin === self.location.origin && url.pathname === "/v1/terminal") {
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
