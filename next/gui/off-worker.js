// Prepend only to the old-off service worker. Element loads do not go
// through window.fetch. Refuse old resources before device proof or cache.
self.addEventListener("fetch", (event) => {
  const url = new URL(event.request.url);
  if (
    url.origin === self.location.origin &&
    (url.pathname.startsWith("/api/") || url.pathname === "/ws")
  ) {
    event.stopImmediatePropagation();
    const image = /^\/api\/artifacts\/([a-fA-F0-9]{64}\.(?:png|jpg|webp|gif|avif))$/.exec(
      url.pathname,
    );
    if (event.request.method === "GET" && image) {
      event.respondWith(
        fetch("/v1/archive/attachments/" + image[1], {
          credentials: "same-origin",
          cache: "no-store",
          redirect: "error",
        }),
      );
      return;
    }
    event.respondWith(new Response("Unavailable in the archive.", { status: 410 }));
  }
});
