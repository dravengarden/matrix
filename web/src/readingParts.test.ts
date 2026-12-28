import { test } from "bun:test";
import { assert, assertEquals, assertThrows } from "../../tools/test-assert.ts";
import { looseStylesheets, readingAssetPaths } from "../bootAssets";
import { readingParts } from "./readingParts";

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
  assert(changed.indexOf('link.media = "print"') < changed.indexOf("document.head.appendChild(link)"));
  assert(changed.includes('link.media = "all"; res();'));
  assertThrows(() => looseStylesheets("another helper"), Error, "Unknown preload helper");
});
