// Run with Bun from the root with the paired original and assembled distributions.
import { serve } from "../parity/replay.mjs";
const [oldPage, newPage] = process.argv.slice(2);
if (!oldPage || !newPage) throw Error("expected original and assembled distributions");
const pages = [serve(oldPage, false), serve(newPage, true)];
try {
  const test = Bun.spawn(
    ["node", "tests/all-on-2/webkit.mjs", ...pages.map((p) => String(p.url))],
    { stdout: "inherit", stderr: "inherit" },
  );
  process.exitCode = await test.exited;
} finally {
  for (const page of pages) page.stop(true);
}
