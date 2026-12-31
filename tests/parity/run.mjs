import { serve } from "./replay.mjs";
const [old, next, out, mode] = process.argv.slice(2);
const pages = [
  serve(old, false),
  serve(next, true),
  ...Array.from({ length: 4 }, () => [serve(old, false, true), serve(next, true, true)]).flat(),
];
const child = Bun.spawn(
  ["node", "tests/parity/screens.mjs", out, ...pages.map((p) => String(p.url)), ...(mode === "--accepted-reference" ? [mode] : [])],
  { stdout: "inherit", stderr: "inherit" },
);
process.exit(await child.exited);
