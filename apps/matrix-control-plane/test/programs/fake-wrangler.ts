#!/usr/bin/env bun
// Stands for wrangler: builds at once, but a deployment hangs until it is stopped.

import { appendFile, mkdir, readdir, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";

const args = process.argv.slice(2);
const after = (flag: string) => args[args.indexOf(flag) + 1] ?? "";
const trace = process.env["FAKE_WRANGLER_TRACE"] ?? "";

console.log("planted-output");
if (args.includes("--outdir")) {
  await mkdir(after("--outdir"), { recursive: true });
  await writeFile(join(after("--outdir"), "index.js"), "export default {};");
} else if (!args.includes("--dry-run")) {
  const secrets = dirname(after("--secrets-file"));
  process.on("SIGTERM", async () => {
    // Slower than its parent: the files have to stay until this process has ended.
    await Bun.sleep(300);
    await appendFile(trace, `stopped with ${(await readdir(secrets)).join()}\n`);
    process.exit(0);
  });
  setInterval(() => undefined, 1000);
  await appendFile(trace, `logs ${process.env["WRANGLER_LOG_PATH"]}\nready\n`);
}
