// Inlined into the page by assemble.py, before the first script. Until the GUI
// runs, nothing else can say that one of its files never came: a cut leaves
// WebKit's module loading open for good, without an error. The stored app is
// then completed and opened again.
(() => {
  const RELOADS = 4;
  const KEY = "matrix:start-guard";
  let up = false;
  let busy = false;
  const pause = (ms) => new Promise((done) => setTimeout(done, ms));
  const mine = (event) =>
    event.target instanceof HTMLScriptElement && event.target.src.startsWith(location.origin + "/assets/");
  /** The worker stores every file of the app. True once all are there. */
  const store = async () => {
    const container = navigator.serviceWorker;
    // The same cut can have stopped the installation of the worker.
    if (container && !(await container.getRegistration())?.active)
      container.register("/sw.js").catch(() => undefined);
    const worker = container && (await Promise.race([container.ready, pause(8000)]))?.active;
    if (!worker) {
      const page = await (await fetch("/", { cache: "no-store" })).text();
      const files = [...page.matchAll(/(?:src|href)="(\/assets\/[^"]+)"/g)].map((found) => found[1]);
      const read = files.map(async (file) => (await fetch(file)).text());
      return files.length > 0 && (await Promise.all(read)).every(Boolean);
    }
    return new Promise((done) => {
      const { port1, port2 } = new MessageChannel();
      let quiet;
      const heard = () => {
        clearTimeout(quiet);
        quiet = setTimeout(() => done(false), 30_000);
      };
      port1.onmessage = ({ data }) => (data?.type === "progress" ? heard() : done(data?.ok === true));
      heard();
      worker.postMessage({ type: "matrix.refresh-shell", progress: true }, [port2]);
    });
  };
  const rescue = async () => {
    if (busy || up) return;
    busy = true;
    while (!up) {
      const whole = await store().catch(() => false);
      // Files that were only slow start the app by themselves.
      await pause(whole ? 3000 : 5000);
      if (up || !whole) continue;
      const count = Number(sessionStorage.getItem(KEY) ?? 0) + 1;
      if (count > RELOADS) return;
      sessionStorage.setItem(KEY, String(count));
      const target = new URL(location.href);
      target.searchParams.set("cowboy-recover", String(Date.now()));
      return location.replace(target);
    }
  };
  document.addEventListener("error", (event) => mine(event) && void rescue().catch(() => undefined), true);
  document.addEventListener(
    "load",
    (event) => {
      if (!mine(event) || event.target.type !== "module") return;
      up = true;
      sessionStorage.removeItem(KEY);
    },
    true,
  );
  setTimeout(() => void rescue().catch(() => undefined), 20_000);
})();
