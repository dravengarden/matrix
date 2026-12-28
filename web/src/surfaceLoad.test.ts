import { test } from "bun:test";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import { isModuleLoadError } from "./moduleRecovery";
import { loadSurface } from "./surfaceLoad";

test("an import that never settles fails once the stored app is complete", async () => {
  const answers = [false, false, true];
  const error = await loadSurface(() => new Promise<string>(() => undefined), () => Promise.resolve(answers.shift() === true), 1, 1)
    .catch((error: Error) => error);
  assert(error instanceof Error && isModuleLoadError(error));
  assertEquals(answers, []);
});
test("a slow import is not given up while files are missing", async () => {
  let asked = 0;
  const slow = new Promise<string>((resolve) => setTimeout(() => resolve("app"), 40));
  assertEquals(await loadSurface(() => slow, () => { asked++; return Promise.resolve(false); }, 1, 1), "app");
  assert(asked > 1);
});
