// Playwright's pinned PNG decoder. A changed pixel counts once, independent of
// how many of its channels changed. Never round a nonzero count down to zero.
import { createRequire } from "node:module";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import assert from "node:assert/strict";
const { PNG } = createRequire(import.meta.url)(
  process.env.MATRIX_VISUAL_PLAYWRIGHT + "/playwright-core/lib/utilsBundle.js",
);
const dir = process.argv[2],
  rows = [];
const files = readdirSync(dir);
for (const file of files.filter((f) => f.endsWith("-old.png"))) {
  const name = file.slice(0, -8);
  if (!files.includes(name + "-new.png")) continue;
  const read = (side) => PNG.sync.read(readFileSync(join(dir, name + "-" + side + ".png")));
  const a = read("old"),
    b = read("new");
  const { width, height } = a;
  assert.equal(width, b.width);
  assert.equal(height, b.height);
  const diff = new PNG({ width, height });
  const normal = read("new-undimmed");
  assert.equal(normal.width, width);
  assert.equal(normal.height, height);
  let count = 0, remaining = 0;
  for (let i = 0; i < a.data.length; i += 4) {
    const different = a.data.readUInt32LE(i) !== b.data.readUInt32LE(i);
    if (different) {
      count++;
      if (a.data.readUInt32LE(i) !== normal.data.readUInt32LE(i)) remaining++;
    }
    diff.data.writeUInt32BE(different ? 0xe80050ff : 0xeeeeeeff, i);
  }
  writeFileSync(join(dir, name + "-diff.png"), PNG.sync.write(diff));
  rows.push({ name, count, remaining, percent: (100 * count) / (width * height) });
}
const table = [
  "# Screen comparison",
  "",
  "Changed pixels as a share of each viewport. Red marks every changed pixel.",
  "",
  "| Screen | % | Pixels | Outside dimming | Pictures |",
  "|---|---:|---:|---:|---|",
];
for (const { name, count, remaining, percent } of rows.sort((a, b) => b.percent - a.percent)) {
  const links = ["old", "new", "diff"]
    .map((k) => "[" + k + "](" + basename(dir) + "/" + name + "-" + k + ".png)")
    .join(" ");
  table.push("| " + name + " | " + percent.toFixed(4) + " | " + count + " | " + remaining + " | " + links + " |");
}
writeFileSync(dir + ".md", table.join("\n") + "\n");
console.log(rows.length, "pairs");
assert.ok(rows.length);
if (!process.env.FILTER) assert.equal(rows.length, 136, "Incomplete comparison");

if (process.argv.includes("--gate")) {
  assert.ok(!process.env.FILTER && rows.length === 136, "Release requires the full comparison");
  const failed = rows.filter((row) => row.remaining);
  if (failed.length) {
    console.error(failed.length, "screens differ outside dimming. See", dir + ".md");
    process.exitCode = 1;
  }
}
