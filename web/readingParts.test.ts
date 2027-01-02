import { test } from "../next/gui/fixture/time.ts";
import { assert, assertEquals, assertThrows } from "../tools/test-assert.ts";
import { looseStylesheets, readingAssetPaths, repeatedReads } from "./bootAssets";
import { lazyParts, ownPart, type Preload } from "./lazyParts";
import { readingParts } from "./src/readingParts";

test("a part that fails is read again with growing pauses, the others only once", async () => {
  const asked: string[] = [];
  const pauses: number[] = [];
  await readingParts(["/a.js", "/b.js"], {
    worker: () => Promise.resolve(),
    pause: (ms) => { pauses.push(ms); return Promise.resolve(); },
    read: (path) => {
      asked.push(path);
      return path === "/a.js" && asked.filter((it) => it === path).length < 8
        ? Promise.reject(new Error("cut")) : Promise.resolve();
    },
  });
  assertEquals(asked.filter((path) => path === "/b.js").length, 1);
  assertEquals(pauses, [1000, 2000, 4000, 8000, 16_000, 30_000, 30_000]);
});

test("a page without a list imports at once", async () => {
  await readingParts([], { worker: () => new Promise(() => undefined) });
});

test("the reading list holds what no running surface has already loaded", () => {
  const chunk = (name: string, facadeModuleId: string | null, imports: string[] = [], css: string[] = []) => ({
    fileName: `assets/${name}.js`, facadeModuleId, modules: {},
    imports: imports.map((it) => `assets/${it}.js`),
    viteMetadata: { importedCss: new Set(css.map((it) => `assets/${it}.css`)) },
  });
  assertEquals(readingAssetPaths([
    chunk("mobile", "/src/mobile/MobileApp.tsx", ["core"]),
    chunk("desktop", "/src/desktop/DesktopApp.tsx", ["core", "chord"]),
    chunk("impl", "/src/MarkdownImpl.tsx", ["core", "markdown", "chord"], ["katex"]),
    chunk("core", null), chunk("markdown", null), chunk("chord", null),
  ]), ["/assets/chord.js", "/assets/impl.js", "/assets/katex.css", "/assets/markdown.js"]);
});

test("Vite's stylesheet links hold no style back while they load", async () => {
  const vite = Bun.resolveSync("vite", import.meta.dir);
  const node = vite.slice(0, vite.lastIndexOf("/dist/") + 6) + "node";
  const files = [...new Bun.Glob("**/*.js").scanSync(node)];
  const sources = await Promise.all(files.map((file) => Bun.file(`${node}/${file}`).text()));
  const source = sources.find((it) => it.includes("function preload(baseModule"));
  assert(source !== undefined);
  const from = source.indexOf("function preload(baseModule");
  const changed = looseStylesheets(source.slice(from, from + 4000));
  const order = ['link.media = "print"', "link.remove()", "document.head.appendChild(link)", 'link.media = "all"']
    .map((it) => changed.indexOf(it));
  assert(order.every((at, index) => at > (order[index - 1] ?? 0)), order.join());
  assert(changed.includes('link.media = "all"; res();'));
  assertThrows(() => looseStylesheets("another helper"), Error, "Unknown preload helper");
});

const quiet = { pause: () => Promise.resolve(), offline: () => false, stored: () => Promise.resolve(new Set<string>()) };

test("a view is imported after its files are here, and each is read once", async () => {
  const log: string[] = [];
  const preload: Preload = (load) => { log.push("import"); return load(); };
  const open = lazyParts(preload, { ...quiet, read: (path) => { log.push(path); return Promise.resolve(); } });
  assertEquals(await open(() => Promise.resolve(1), ["assets/view.js", "assets/view.css"]), 1);
  assertEquals(log, ["/assets/view.js", "/assets/view.css", "import"]);
  await open(() => Promise.resolve(1), ["assets/view.js"]);
  assertEquals(log.slice(3), ["import"]);
});

test("a refused file is read again, a few times, and again at the next attempt", async () => {
  let reads = 0;
  let refuse = 3;
  const pauses: number[] = [];
  let clock = 0;
  const open = lazyParts((load) => load(), {
    ...quiet,
    now: () => clock,
    pause: (ms) => { pauses.push(ms); clock += ms; return Promise.resolve(); },
    read: () => (++reads, refuse-- > 0 ? Promise.reject(new Error("cut")) : Promise.resolve()),
  });
  assertEquals(await open(() => Promise.resolve(1), ["assets/view.css"]), 1);
  assertEquals([reads, pauses], [4, [1000, 2000, 4000]]);
  reads = 0;
  refuse = 7;
  const failure = await open(() => Promise.resolve(1), ["assets/other.js"]).then(() => "", String);
  assert(failure.includes("Failed to fetch dynamically imported module: /assets/other.js"));
  assertEquals([reads, pauses.slice(3)], [7, [1000, 2000, 4000, 8000, 8000, 8000]]);
  assertEquals(await open(() => Promise.resolve(2), ["assets/other.js"]), 2);
});

test("a rejected import is repeated three times at most, an error of the view never", async () => {
  let imports = 0;
  const open = lazyParts((load) => load(), { ...quiet, read: () => Promise.resolve() });
  const failing = (text: string, times: number) => () =>
    ++imports <= times ? Promise.reject(new TypeError(text)) : Promise.resolve(imports);
  assertEquals(await open(failing("Importing a module script failed.", 2)), 3);
  imports = 0;
  await open(failing("Unable to preload CSS for /assets/view.css", 9)).catch(() => undefined);
  assertEquals(imports, 3);
  imports = 0;
  await open(failing("undefined is not a function", 9)).catch(() => undefined);
  assertEquals(imports, 1);
});

test("what the stored app holds is not read twice, and only a short loss of the network is waited out", async () => {
  const reads: string[] = [];
  const began = Date.now();
  let back = Infinity;
  const open = lazyParts((load) => load(), {
    offline: () => Date.now() < back,
    stored: () => Promise.resolve(new Set(["/assets/kept.js"])),
    read: (path) => { reads.push(path); return Date.now() < back ? Promise.reject(new Error("offline")) : Promise.resolve(); },
  });
  await open(() => Promise.resolve(1), ["assets/kept.js"]);
  const failed = await open(() => Promise.resolve(1), ["assets/kept.js", "assets/later.js"]).then(() => "opened", String);
  assert(failed.includes("/assets/later.js"));
  assert(!reads.includes("/assets/kept.js"));
  assertEquals(Date.now() - began, 5000);
  back = Date.now() + 2500;
  assertEquals(await open(() => Promise.resolve(2), ["assets/later.js"]), 2);
});

test("a view that is one file is found in its import", () => {
  const emitted = (text: string) => Object.assign(() => Promise.resolve(), { toString: () => text });
  assertEquals(ownPart(emitted("()=>import(`./view-A_1.js`).then(e=>({default:e.View}))")), "/assets/view-A_1.js");
  assertEquals(ownPart(emitted('async()=>{let{a:e}=await import("./view-A_1.js");return{a:e}}')), "/assets/view-A_1.js");
  assertEquals(ownPart(emitted("()=>Promise.resolve()")), undefined);
  assertThrows(() => repeatedReads("another helper", "/lazyParts.ts"), Error, "Unknown preload helper");
});
