// Preload for tests/session-choice/select.mts with an instrumented page.
// Writes one JSON file per passed label. The harness on disk stays as it is.
//   LINKS_OUT=dir node --import ./cases.mjs tests/session-choice/select.mts --exact LABEL...
import { mkdirSync, writeFileSync } from "node:fs";
import { Session } from "node:inspector/promises";
import { registerHooks } from "node:module";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const out = resolve(process.env.LINKS_OUT);
mkdirSync(out, { recursive: true });
const folder = resolve("tests/session-choice");
const harness = pathToFileURL(join(folder, "select.mts")).href;
const sources = new Map();
let requests, offered;

globalThis.linkRequest = (host, path) => {
  // Identifiers, digests and numbers of one run do not name an endpoint.
  const name = path.replace(/[?#].*$/, "").split("/").map((part) =>
    /^[a-z][a-z._-]*$/i.test(part) && !/^n-/.test(part) || part === "" || part === "v1" ? part : ":id").join("/");
  requests?.set(`${host} ${name}`, (requests.get(`${host} ${name}`) ?? 0) + 1);
};
globalThis.linkOffer = (offers, name) => {
  const has = offers.has(name);
  if (has) offered?.add(name);
  return has;
};

registerHooks({
  load(url, context, next) {
    const loaded = next(url, context);
    if (!url.startsWith("file:") || !fileURLToPath(url).startsWith(folder) || !url.endsWith(".mts")) return loaded;
    let source = String(loaded.source);
    if (url === harness) {
      const call = "await run(context, url, phone);";
      const ok = 'console.log("ok", label, round);';
      const ask = "  requests.push(path);";
      for (const token of [call, ok, ask]) if (source.split(token).length !== 2) throw Error("harness changed: " + token);
      source = source
        .replace(call, "const linked = await globalThis.linkCase(context, label, new URL(url).host, () => run(context, url, phone));")
        .replace(ok, "linked(); " + ok)
        .replace(ask, '  globalThis.linkRequest("stand", path);' + ask)
        .replaceAll("offers.has(", "globalThis.linkOffer(offers, ");
    }
    sources.set(url, source);
    return { ...loaded, source };
  },
});

const inspector = new Session();
inspector.connect();
await inspector.post("Profiler.enable");
await inspector.post("Profiler.startPreciseCoverage", { callCount: true, detailed: true });

// Lines of the harness with a positive count. V8 lists the blocks of a function
// from the outside in, an inner count replaces the outer one.
function harnessLines(result) {
  const files = {};
  for (const script of result) {
    const source = sources.get(script.url);
    if (source === undefined) continue;
    const starts = [0];
    for (const match of source.matchAll(/\n/g)) starts.push(match.index + 1);
    const line = (offset) => {
      let low = 0, high = starts.length;
      while (high - low > 1) {
        const mid = (low + high) >> 1;
        if (starts[mid] <= offset) low = mid; else high = mid;
      }
      return low + 1;
    };
    const ran = new Set();
    // The module body runs once per process, not once per case. Its functions
    // are listed on their own, also those that never ran.
    for (const fn of script.functions.filter((fn) => fn.ranges[0].startOffset > 0 && fn.ranges[0].count > 0)) {
      const own = new Set();
      for (const { startOffset, endOffset, count } of fn.ranges) {
        const [first, last] = [line(startOffset), line(endOffset - 1)];
        // An unexecuted block shares its first and last line with its surroundings.
        if (count > 0) for (let n = first; n <= last; n++) own.add(n);
        else for (let n = first + 1; n < last; n++) own.delete(n);
      }
      for (const nested of script.functions)
        if (nested !== fn && nested.ranges[0].startOffset > fn.ranges[0].startOffset && nested.ranges[0].endOffset <= fn.ranges[0].endOffset)
          for (let n = line(nested.ranges[0].startOffset) + 1; n < line(nested.ranges[0].endOffset - 1); n++) own.delete(n);
      for (const n of own) ran.add(n);
    }
    const spans = [];
    for (const n of [...ran].sort((a, b) => a - b)) {
      if (spans.at(-1)?.[1] === n - 1) spans.at(-1)[1] = n; else spans.push([n, n]);
    }
    files[script.url.slice(pathToFileURL(folder).href.length + 1)] = spans;
  }
  return files;
}

globalThis.linkCase = async (context, label, stand, run) => {
  const hits = new Set();
  requests = new Map();
  offered = new Set();
  await context.exposeBinding("relatedHits", (_, ids) => ids.split(",").forEach((id) => hits.add(Number(id))));
  await context.addInitScript(() => {
    if (globalThis.__h) return;
    const seen = new Set();
    let waiting = [];
    globalThis.__h = (id) => {
      if (seen.has(id)) return;
      seen.add(id);
      if (waiting.push(id) === 1) queueMicrotask(() => {
        const ids = waiting.join();
        waiting = [];
        try { void globalThis.relatedHits?.(ids)?.catch?.(() => undefined); } catch { /* the page is going */ }
      });
    };
  });
  let worker = false;
  context.on("serviceworker", () => { worker = true; });
  context.on("request", (asked) => {
    const { protocol, host, pathname } = new URL(asked.url());
    if (/^https?:$/.test(protocol) && host !== stand) globalThis.linkRequest(host === "localhost:34871" ? "edge" : "foreign", pathname);
  });
  const start = Date.now();
  await inspector.post("Profiler.takePreciseCoverage");
  await run();
  const { result } = await inspector.post("Profiler.takePreciseCoverage");
  const found = { requests: Object.fromEntries([...requests].sort()), offers: [...offered].sort() };
  requests = offered = undefined;
  worker ||= context.serviceWorkers().length > 0;
  return () => writeFileSync(join(out, label.replace(" ", "--") + ".json"), JSON.stringify({
    label, seconds: (Date.now() - start) / 1000, hits: [...hits].sort((a, b) => a - b),
    harness: harnessLines(result), worker, ...found,
  }));
};
