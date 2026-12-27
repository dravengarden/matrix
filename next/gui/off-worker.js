// Prepend only to the old-off service worker. Element loads do not go
// through window.fetch. Refuse old resources before device proof or cache.
self.addEventListener("fetch", (event) => {
  const url = new URL(event.request.url);
  if (
    url.origin === self.location.origin &&
    (url.pathname.startsWith("/api/") || url.pathname === "/ws")
  ) {
    event.stopImmediatePropagation();
    event.respondWith(new Response("Only the copy on this device is available.", { status: 410 }));
  }
});
