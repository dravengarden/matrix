import { expect, test } from "bun:test";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { assets } from "./assets.ts";

test("sign-in and recovery in Chromium and WebKit on phone and desktop", async () => {
  const directory = await mkdtemp(join(tmpdir(), "page-"));
  try {
    for (const [file, blob] of await assets())
      await Bun.write(join(directory, file), blob);
    const child = Bun.spawn(
      ["node", join(import.meta.dir, "signin.browser.cjs"), directory],
      { stdout: "inherit", stderr: "inherit" },
    );
    expect(await child.exited).toBe(0);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}, 90000);
