// React draws in steps that it posts to itself over a MessageChannel. In WebKit
// such messages pass through another process. When that one ends, a step on its
// way is lost, React waits for it for good and the page never changes again.
// React takes setImmediate where it exists. This one notices a lost step.
(() => {
  if ("setImmediate" in globalThis || /Chrom(e|ium)\//.test(navigator.userAgent) || !/AppleWebKit\//.test(navigator.userAgent)) return;
  const LOST_MS = 2000;
  const steps = [];
  let last = 0;
  let line;
  const next = () => steps.shift()?.run();
  const open = () => {
    line = new MessageChannel();
    line.port1.onmessage = next;
  };
  open();
  globalThis.setImmediate = (step, ...rest) => {
    steps.push({ id: ++last, at: Date.now(), run: () => step(...rest) });
    line.port2.postMessage(0);
    return last;
  };
  globalThis.clearImmediate = (id) => {
    const at = steps.findIndex((step) => step.id === id);
    if (at >= 0) steps.splice(at, 1);
  };
  // A message too many finds no step and does nothing.
  setInterval(() => {
    if (!steps.length || Date.now() - steps[0].at < LOST_MS) return;
    open();
    for (const step of steps) {
      step.at = Date.now();
      line.port2.postMessage(0);
    }
  }, 1000);
})();
// Inlined into the page by assemble.py, before the first script. Until the GUI
// runs, nothing else can say that one of its files never came: a cut leaves
// WebKit's module loading open for good, without an error. The files are then
// completed and the page is opened again from this device. What is said here
// needs no file at all.
(() => {
  const RELOADS = 4;
  const KEY = "matrix:start-guard";
  const QUIET_MS = 20_000;
  const SAY_MS = 8_000;
  const OFFER_MS = 30_000;
  const started = Date.now();
  let up = false;
  let begun = false;
  let busy = false;
  let read = 0;
  const pause = (ms) => new Promise((done) => setTimeout(done, ms));
  const mine = (event) =>
    event.target instanceof HTMLScriptElement && event.target.src.startsWith(location.origin + "/assets/");
  const arrived = () =>
    performance.getEntriesByType("resource").filter((row) => new URL(row.name).pathname.startsWith("/assets/")).length;
  /** Rejects once nothing was heard for a while. WebKit does not always end a
   *  read whose line was cut, not even after an abort. */
  const heardWithin = (ms) => {
    let timer;
    let fail;
    const silence = new Promise((_, reject) => { fail = reject; });
    silence.catch(() => undefined);
    const heard = () => {
      clearTimeout(timer);
      timer = setTimeout(() => fail(new Error("No answer.")), ms);
    };
    heard();
    return { heard, silence, end: () => clearTimeout(timer) };
  };
  /** The worker stores every file of the app. True once all are there. */
  const store = async () => {
    const container = navigator.serviceWorker;
    if (!container) return false;
    // The same cut can have stopped the installation of the worker.
    if (!(await Promise.race([container.getRegistration(), pause(8000)]))?.active)
      container.register("/sw.js").catch(() => undefined);
    const worker = (await Promise.race([container.ready, pause(8000)]))?.active;
    if (!worker) return false;
    const line = heardWithin(30_000);
    const { port1, port2 } = new MessageChannel();
    const answer = new Promise((done) => {
      port1.onmessage = ({ data }) => {
        if (data?.type === "progress") {
          read = Math.max(read, data.done ?? 0);
          line.heard();
        } else done(data?.ok === true);
      };
    });
    worker.postMessage({ type: "matrix.refresh-shell", progress: true }, [port2]);
    return Promise.race([answer, line.silence]).finally(line.end);
  };
  /** Without a worker that answers: the files this page asked for are read here and put
   *  where the worker looks for them. A worker that hangs on a file would hand
   *  the same request on, so it gets another address. */
  const have = new Set();
  const readAll = async () => {
    const line = heardWithin(QUIET_MS);
    const build = document.querySelector('meta[name="cowboy-web-build"]')?.content;
    const cache = "caches" in window && build ? await caches.open(build + "-assets") : undefined;
    const manifest = document.getElementById("bundle-hashes");
    const hashes = manifest && JSON.parse(manifest.textContent);
    const files = [document.querySelector("script[data-main]")?.src]
      .concat([...document.querySelectorAll("script[data-main]")].map((it) => it.dataset.main))
      .concat([...document.querySelectorAll("link[rel=modulepreload]")].map((it) => it.href))
      .filter(Boolean);
    const one = async (file) => {
      const url = new URL(file, location.origin);
      if (have.has(url.pathname)) return;
      // In verified releases a cache hit alone proves nothing. Ask with the
      // page digest even during recovery, before marking a file as available.
      if (hashes || !(await cache?.match(url.pathname))) {
        const again = navigator.serviceWorker?.controller ? `?start=${Date.now()}` : "";
        if (hashes && !hashes[url.pathname]) throw new Error("Unknown file.");
        const integrity = hashes ? "sha256-" + hashes[url.pathname] : "";
        const response = await fetch(url.pathname + again, { cache: "reload", credentials: "omit", integrity });
        if (!response.ok) throw new Error("No such file.");
        const reader = response.body.getReader();
        const parts = [];
        for (;;) {
          const { done, value } = await reader.read();
          line.heard();
          if (done) break;
          parts.push(value);
        }
        const type = response.headers.get("content-type") ?? "text/javascript";
        await cache?.put(url.pathname, new Response(new Blob(parts), { headers: { "content-type": type } }));
      }
      have.add(url.pathname);
      read++;
    };
    return Promise.race([Promise.all(files.map(one)), line.silence]).then(() => files.length > 0).finally(line.end);
  };
  const rescue = async () => {
    if (busy || up) return;
    busy = true;
    while (!up) {
      // Before the first small file ran, only the two that start the app are
      // needed. Everything else is asked for after them, as in any start.
      const steps = begun ? [store, readAll] : [readAll, store];
      let whole = false;
      for (const step of steps) whole ||= !up && (await step().catch(() => false));
      // Files that were only slow start the app by themselves.
      await pause(whole ? 3000 : 5000);
      if (up || !whole) continue;
      const count = Number(sessionStorage.getItem(KEY) ?? 0) + 1;
      // The offer to open again stays on the screen.
      if (count > RELOADS) return;
      sessionStorage.setItem(KEY, String(count));
      // Everything is on this device now. A plain address opens from there.
      const target = new URL(location.href);
      target.searchParams.delete("cowboy-recover");
      return location.replace(target);
    }
  };
  /** Only stored pages and their files go, and only when the service answers.
   *  Drafts, unsent prompts, the sign-in and the notifications stay. */
  const openAgain = async (button) => {
    button.disabled = true;
    button.textContent = "Opening…";
    const answers = await Promise.race([
      fetch(`/?start-probe=${Date.now()}`, { cache: "no-store" }).then((page) => page.ok, () => false),
      pause(8000).then(() => false),
    ]);
    const target = new URL(location.href);
    target.searchParams.delete("cowboy-recover");
    if (answers) {
      const drop = async () => {
        for (const name of await caches.keys())
          if (/^(?:matrix-v|cowboy-v)\d+-(?:shell|assets|state)$/.test(name)) await caches.delete(name);
      };
      await Promise.race([drop().catch(() => undefined), pause(3000)]);
      target.searchParams.set("cowboy-recover", String(Date.now()));
    }
    sessionStorage.removeItem(KEY);
    location.replace(target);
  };
  let note;
  const say = () => {
    // Before the app has painted there is the skeleton of the page or nothing.
    const root = document.getElementById("root");
    const waiting = root && (root.childElementCount === 0 || document.getElementById("app-splash"));
    // The app has its own words once it runs.
    if (!waiting || document.querySelector("#app-splash .boot-note")) {
      note?.remove();
      note = undefined;
      return;
    }
    const time = Date.now() - started;
    if (time < SAY_MS) return;
    if (!note) {
      note = document.createElement("div");
      note.className = "boot-note";
      note.id = "start-note";
      note.setAttribute("role", "status");
      note.style.cssText = "z-index:10000;font-family:system-ui,sans-serif;color:var(--boot-ink)";
      note.append(document.createElement("span"));
      document.body.append(note);
    }
    const parts = Math.max(arrived(), read);
    const text = parts > 0 ? `Still loading… ${parts} parts are here` : "Still loading…";
    if (note.firstChild.textContent !== text) note.firstChild.textContent = text;
    if (time >= OFFER_MS && !note.querySelector("button")) {
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = "Open again";
      button.style.cssText =
        "min-height:44px;padding:0 20px;border:1px solid;border-radius:10px;background:none;color:inherit;font:600 14px/1 system-ui,sans-serif";
      button.addEventListener("click", () => void openAgain(button));
      note.append(button);
    }
  };
  // A download that still moves is left alone.
  let count = 0;
  let moved = started;
  setInterval(() => {
    say();
    if (up || busy) return;
    const now = arrived();
    if (now !== count) [count, moved] = [now, Date.now()];
    // The first small file is alone on the line and is missed sooner.
    if (Date.now() - moved >= (begun ? QUIET_MS : QUIET_MS / 2)) void rescue().catch(() => undefined);
  }, 1000);
  document.addEventListener("error", (event) => mine(event) && void rescue().catch(() => undefined), true);
  document.addEventListener(
    "load",
    (event) => {
      if (!mine(event)) return;
      if (event.target.type === "module") {
        up = true;
        sessionStorage.removeItem(KEY);
      } else if (event.target.dataset.main) {
        begun = true;
        // The large modules come after the small file that starts them.
        const modules = document.getElementById("start-modules");
        if (modules) document.head.append(modules.content.cloneNode(true));
      }
    },
    true,
  );
})();

// A definite sign-out can arrive before React mounts, or in another tab.
// Cover both the saved picture and the running app through the logout reload.
globalThis.addEventListener("matrix-device-closed", () => {
  document.getElementById("boot-snapshot")?.remove();
  document.documentElement.style.visibility = "hidden";
});
