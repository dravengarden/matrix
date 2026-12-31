// Start registration while the browser parses the shell. Keep the adapter
// inert until a worker can check even transitive imports. With workers disabled
// or stalled the same local URLs still start the app without the second host.
(() => {
  const workers = navigator.serviceWorker;
  async function control() {
    if (!workers || workers.controller) return;
    const claimed = new Promise((done) => {
      workers.addEventListener("controllerchange", done, { once: true });
    });
    const registration = await workers.register("/sw.js");
    // Hard reload bypasses an already active worker for this document.
    // Registration does not activate it again or repeat clients.claim().
    // Use the same integrity-bound local entry as the deadline fallback.
    if (registration.active?.state === "activated") return;
    if (!workers.controller) await claimed;
  }
  // Local registration includes the worker and its imported script on the
  // slow link. Give it time independently of the 3 s remote file deadline.
  const ready = control().catch(() => undefined);
  document.addEventListener("DOMContentLoaded", async () => {
    await Promise.race([ready, new Promise((done) => setTimeout(done, 6000))]);
    const source = document.getElementById("bundle-start").content.querySelector("script");
    const script = document.createElement("script");
    for (const attr of source.attributes) script.setAttribute(attr.name, attr.value);
    document.head.append(script);
  }, { once: true });
})();
