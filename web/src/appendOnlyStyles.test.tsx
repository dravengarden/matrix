import { test } from "bun:test";
import { readFileSync } from "node:fs";
import { CacheProvider } from "@emotion/react";
import { renderToStaticMarkup } from "react-dom/server";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import { AppendOnlyStyles } from "./appendOnlyStyles";

type Cache = Parameters<typeof CacheProvider>[0]["value"];

test("[PERF-CI-17] only WebKit gets one style element per Emotion rule", () => {
  const speedyAfter = (engine: "webkit" | "blink") => {
    const sheet = { isSpeedy: true };
    renderToStaticMarkup(
      <CacheProvider value={{ sheet } as unknown as Cache}>
        <AppendOnlyStyles engine={engine} />
      </CacheProvider>,
    );
    return sheet.isSpeedy;
  };
  assertEquals(speedyAfter("webkit"), false);
  assertEquals(speedyAfter("blink"), true);
  // No shared cache outside a browser.
  assertEquals(renderToStaticMarkup(<AppendOnlyStyles engine="webkit" />), "");
});

test("[PERF-CI-17] the installed Emotion then appends one element per rule, in order", async () => {
  const react = Bun.resolveSync("@emotion/react", import.meta.dir);
  const cache = Bun.resolveSync("@emotion/cache", react);
  const { StyleSheet } = await import(Bun.resolveSync("@emotion/sheet", cache));
  interface Tag { text: string; nextSibling: null; setAttribute(): void; appendChild(node: string): void }
  const inserted: Tag[] = [];
  const previous = globalThis.document;
  globalThis.document = {
    createElement: (): Tag => ({
      text: "",
      nextSibling: null,
      setAttribute() {},
      appendChild(node) { this.text += node; },
    }),
    createTextNode: (text: string) => text,
  } as unknown as Document;
  try {
    const sheet = new StyleSheet({
      key: "css",
      speedy: true,
      container: { insertBefore: (tag: Tag) => inserted.push(tag) },
    });
    sheet.isSpeedy = false;
    for (const rule of [".a{}", ".b{}", ".c{}"]) sheet.insert(rule);
  } finally {
    globalThis.document = previous;
  }
  assertEquals(inserted.map((tag) => tag.text), [".a{}", ".b{}", ".c{}"]);
});

test("[PERF-CI-17] the product root applies it before any styled element", () => {
  const main = readFileSync(new URL("./main.tsx", import.meta.url), "utf8");
  const applied = main.indexOf("<AppendOnlyStyles />");
  assert(applied > 0 && applied < main.indexOf("<CssBaseline"));
});
