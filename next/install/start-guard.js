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
  // A slow line can need this long for one file, of which nothing shows before
  // it is whole. Files that still move are left alone.
  const QUIET_MS = 25_000;
  const SAY_MS = 8_000;
  const started = Date.now();
  let up = false;
  let begun = false;
  let busy = false;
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
      while (!up && whole && quiet() < 5000) await pause(1000);
      if (up || !whole) continue;
      const count = Number(sessionStorage.getItem(KEY) ?? 0) + 1;
      // The offer to open again stays on the screen.
      if (count > RELOADS || globalThis.matrixStartAgain?.() === false) return;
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
  // Count decoded bytes, including cache hits. A preload and its
  // import can have separate entries. Never count both, or speculative reads.
  let expected;
  let total = 0;
  let loaded = 0;
  let changed = started;
  // Retry or simultaneous sources count once. Keep the last byte pending
  // until the browser has the file (including the bundle integrity check).
  const completed = new Set();
  const received = new Map();
  const credit = (path, bytes, complete) => {
    const size = expected.get(path);
    if (!size) return;
    const previous = received.get(path) ?? 0;
    const now = complete ? size : Math.min(size - 1, bytes);
    if (now <= previous) return;
    loaded += now - previous;
    changed = Date.now();
    received.set(path, now);
    if (complete) expected.delete(path);
  };
  const measure = () => {
    if (!expected) {
      const graph = document.getElementById("start-bytes");
      if (!graph) return;
      expected = new Map();
      // Match SurfaceProvider, including an iPad with a trackpad.
      const touch = navigator.maxTouchPoints > 0 || matchMedia("(any-pointer: coarse)").matches;
      const host = globalThis.__TAURI_INTERNALS__ !== undefined ||
        (/Mac|Win|Linux/i.test(navigator.platform) && !(/Mac/i.test(navigator.platform) && navigator.maxTouchPoints > 1));
      const desktop = matchMedia("(pointer: fine) and (hover: hover)").matches && (host || !touch);
      for (const [path, [size, surfaces]] of Object.entries(JSON.parse(graph.textContent))) {
        if (surfaces & (desktop ? 1 : 2)) {
          expected.set(path, size);
          total += size;
        }
      }
    }
    for (const path of completed) credit(path, 0, true);
    completed.clear();
    for (const row of performance.getEntriesByType("resource")) {
      const url = new URL(row.name);
      if (url.origin !== location.origin || !expected.has(url.pathname)) continue;
      if (row.decodedBodySize === expected.get(url.pathname) || row.responseStatus === 200)
        credit(url.pathname, 0, true);
    }
    for (const path of have) credit(path, 0, true);
    const worker = navigator.serviceWorker?.controller;
    if (!expected.size || !worker) return;
    const { port1, port2 } = new MessageChannel();
    port1.onmessage = ({ data }) => {
      for (const [path, bytes] of data) credit(path, bytes, false);
      port1.close();
    };
    setTimeout(() => port1.close(), 2000);
    try {
      worker.postMessage({ type: "matrix.start-bytes" }, [port2]);
    } catch {
      port1.close();
    }
  };
  let note;
  let observer;
  const say = () => {
    const root = document.getElementById("root");
    const waiting = root && (root.childElementCount === 0 || document.getElementById("app-splash"));
    if (!waiting || document.querySelector("#app-splash .boot-note")) {
      observer?.disconnect();
      note?.remove();
      note = undefined;
      return;
    }
    const time = Date.now() - started;
    if (time < SAY_MS) return;
    if (!note) {
      note = document.createElement("div");
      note.id = "start-note";
      note.innerHTML = `<style>
        #start-note{position:fixed;inset:0;z-index:10001;display:grid;place-items:center;
          background:var(--boot-bg);color:var(--boot-ink);font:500 15px/1.5 system-ui,sans-serif}
        #start-note section{width:min(300px,calc(100vw - 64px));position:relative}
        #start-note header{display:flex;align-items:baseline;justify-content:space-between}
        #start-note span{font:400 14px/1.5 system-ui,sans-serif;font-variant-numeric:tabular-nums}
        #start-note [role=progressbar]{margin-top:12px;height:4px;background:var(--boot-line);border-radius:4px}
        #start-note i{display:block;height:100%;background:currentColor;border-radius:inherit}
        #start-note button{position:absolute;top:calc(100% + 28px);left:50%;transform:translateX(-50%);white-space:nowrap}
        @media(prefers-reduced-motion:no-preference){#start-note i{transition:width .18s ease-out}}
      </style><section><header><div role="status"></div><span></span></header>
        <div role="progressbar" aria-label="Loading Matrix" aria-valuemin="0" aria-valuemax="100"><i></i></div></section>`;
      document.body.append(note);
      // Give the window back in the same frame as the real screen.
      observer = new MutationObserver(() => {
        if (root.childElementCount && !document.getElementById("app-splash")) {
          observer.disconnect();
          note?.remove();
          note = undefined;
        }
      });
      observer.observe(root, { childList: true });
    }
    measure();
    const done = total > 0 && loaded === total;
    const label = note.querySelector("[role=status]");
    const text = done ? "Starting Matrix" : quiet() >= SAY_MS ? "Waiting for files" : "Loading Matrix";
    if (label.textContent !== text) label.textContent = text;
    const bar = note.querySelector("[role=progressbar]");
    bar.hidden = done;
    const value = note.querySelector("span");
    if (done) value.textContent = "";
    else if (total) {
      const percent = String(Math.min(99, Math.floor(100 * loaded / total)));
      if (bar.getAttribute("aria-valuenow") !== percent) {
        bar.setAttribute("aria-valuenow", percent);
        value.textContent = percent + "%";
        bar.firstChild.style.width = value.textContent;
      }
    } else bar.firstChild.style.width = "0";
    if (quiet() >= QUIET_MS && !note.querySelector("button")) {
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = "Open again";
      button.style.cssText =
        "min-height:44px;padding:0 20px;border:1px solid;border-radius:10px;background:none;color:inherit;font:600 14px/1 system-ui,sans-serif";
      button.addEventListener("click", () => void openAgain(button));
      note.querySelector("section").append(button);
    }
  };
  let count = 0;
  let moved = started;
  /** How long no file and no part of one has come. */
  const quiet = () => Date.now() - Math.max(changed, moved);
  setInterval(() => {
    try { say(); } catch {
      // Optional timing and worker reports must never interrupt rescue.
    }
    if (up) return;
    const now = arrived();
    if (now !== count) [count, moved] = [now, Date.now()];
    if (!busy && quiet() >= QUIET_MS) void rescue().catch(() => undefined);
  }, 1000);
  document.addEventListener("error", (event) => mine(event) && void rescue().catch(() => undefined), true);
  document.addEventListener(
    "load",
    (event) => {
      // Some WebKit cache hits have no Resource Timing size.
      const target = event.target;
      if (!up || document.getElementById("app-splash")) {
        const file = target instanceof HTMLLinkElement ? target.href : mine(event) && target.src;
        if (file && file.startsWith(location.origin + "/assets/")) {
          const path = new URL(file).pathname;
          if (expected) credit(path, 0, true);
          else completed.add(path);
        }
      }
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
