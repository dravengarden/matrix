import { test } from "bun:test";
import { assert, assertEquals, assertThrows } from "../../tools/test-assert.ts";
import { asciiScript, asciiScripts } from "../asciiScripts";

const nonAscii = /[\u0080-\uffff]/;

test("[PERF-CI-18] a built script is pure ASCII and evaluates to the same values", () => {
  const source = [
    "[`…${1}·`",
    "'中文 😀'",
    '"\\é"',
    '"\\\\é"',
    "/[一-龥]+\\·/.test('中·')",
    "/^😀{2}$/u.test('😀😀')",
    "JSON.parse('{\"é\":\"→\"}')",
    "((é) => é + 1)(1)]",
  ].join(",");
  const escaped = asciiScript(source);
  assert(!nonAscii.test(escaped));
  const run = (code: string): unknown => new Function(`return ${code}`)();
  assertEquals(run(escaped), run(source));
  assertEquals(run(escaped), [
    "…1·", "中文 😀", "é", "\\é", true, true, { "é": "→" }, 2,
  ]);
});

test("[PERF-CI-18] the build escapes every chunk and refuses text a tag reads raw", () => {
  const { handler } = asciiScripts().generateBundle as unknown as {
    handler(this: unknown, options: unknown, bundle: Record<string, { type: string; fileName: string; code: string }>): void;
  };
  const tagged = {
    type: "TaggedTemplateExpression",
    quasi: { quasis: [{ value: { raw: "é" } }] },
  };
  const build = (code: string, tree: unknown) => {
    const chunk = { type: "chunk", fileName: "app.js", code };
    handler.call({
      parse: () => tree,
      error(message: string) { throw new Error(message); },
    }, {}, { "app.js": chunk });
    return chunk.code;
  };
  assertEquals(build("f`a`+'…'", { body: [{ type: "TemplateLiteral" }] }), "f`a`+'\\u2026'");
  assertThrows(() => build("String.raw`é`", { body: [tagged] }), Error, "non-ASCII");
});

test("[PERF-CI-18] the product build runs the step", async () => {
  const config = await Bun.file(new URL("../vite.config.ts", import.meta.url)).text();
  assert(config.includes("\n    asciiScripts(),\n"));
});
