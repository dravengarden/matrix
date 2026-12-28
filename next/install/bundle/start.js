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
    await workers.register("/sw.js");
    if (!workers.controller) await claimed;
  }
  const ready = Promise.race([
    control().catch(() => undefined),
    new Promise((done) => setTimeout(done, 3000)),
  ]);
  document.addEventListener("DOMContentLoaded", async () => {
    await ready;
    const source = document.getElementById("bundle-start").content.querySelector("script");
    const script = document.createElement("script");
    for (const attr of source.attributes) script.setAttribute(attr.name, attr.value);
    document.head.append(script);
  }, { once: true });
})();
