import { expect, test } from "bun:test";
import { join } from "node:path";

// Each of these keeps the object awake, and an object that is awake costs money. The stored
// alarm replaces timers; a lasting connection has to use the WebSocket Hibernation API.
const FORBIDDEN =
  /\bset(?:Timeout|Interval)\b|\bAbortSignal\.timeout\b|\.accept\(|\bnew WebSocket\(/;

test("nothing in the Worker can keep the object awake", async () => {
  for (const wrong of ["setTimeout(f, 1)", "setInterval(f, 1)", "socket.accept()"]) {
    expect(wrong).toMatch(FORBIDDEN);
  }
  const directory = join(import.meta.dir, "../src");
  const files = await Array.fromAsync(new Bun.Glob("**/*.ts").scan(directory));
  expect(files).toContain("fleet.ts");
  for (const file of files) {
    expect(await Bun.file(join(directory, file)).text(), file).not.toMatch(FORBIDDEN);
  }
});
