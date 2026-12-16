import { readProviderSurfaceSource } from "./appSource.test.ts";
import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import { loadingProgressKeyframes } from "./loadingProgress.ts";

const loadingSource = await readFile(new URL("./loadingProgress.ts", import.meta.url), "utf8");
const themeSource = await readFile(new URL("./theme.ts", import.meta.url), "utf8");
const providerSurfaceSource = await readProviderSurfaceSource();

test("loading spinner keyframes are hoisted once into MuiCssBaseline instead of per-instance root overrides", () => {
  for (const name of [
    "@keyframes matrix-loading-rotate",
    "@keyframes matrix-loading-dash",
    "@keyframes matrix-starting-wave",
  ]) {
    assert(name in loadingProgressKeyframes);
  }
  assert(themeSource.includes("...loadingProgressKeyframes"));
  const rootStart = loadingSource.indexOf("styleOverrides:");
  assert(rootStart > 0);
  const rootBody = loadingSource.slice(rootStart);
  assertEquals(rootBody.includes("@keyframes matrix-loading-rotate"), false);
  assertEquals(rootBody.includes("@keyframes matrix-loading-dash"), false);
  assertEquals(rootBody.includes("@keyframes matrix-starting-wave"), false);
});

test("ProviderActivity text shimmer uses a seamless non-repeating loop without remounting on phrase changes", () => {
  assertEquals(providerSurfaceSource.includes("background-position: -200% 0"), false);
  assert(providerSurfaceSource.includes('backgroundSize: "340% 100%"'));
  assert(providerSurfaceSource.includes('backgroundRepeat: "no-repeat"'));
  assertEquals(
    providerSurfaceSource.includes(
      'key={node.label.kind === "phrase_cycle" ? phraseIndex : undefined}',
    ),
    false,
  );
});

test("Provider activity uses the same scaled size for mark slots and rings", () => {
  assert(providerSurfaceSource.includes("...TRANSCRIPT_FIRST_LINE_GLYPH_SX"));
  assertEquals(
    providerSurfaceSource.match(/size=\{TRANSCRIPT_LEADING\.size\}/g)?.length,
    3,
  );
  assert(providerSurfaceSource.includes('scaleWithFont="ui"'));
});

test("animated asset layers center their graphics and keep levitation geometry proportional", async () => {
  const source = await readFile(new URL("./providerActivityMarks.tsx", import.meta.url), "utf8");
  assert(source.includes('alignItems: "center"'));
  assert(source.includes('justifyContent: "center"'));
  assertEquals(source.match(/\.\.\.centeredGraphic/g)?.length, 4);
  assert(source.includes('transformOrigin: "center"'));
  assert(source.includes('left: "50%"'));
  assert(source.includes('bottom: "-14%"'));
  assert(source.includes('width: "80%"'));
  assertEquals(source.match(/"max\(1\.5px, 14%\)"/g)?.length, 3);
});
