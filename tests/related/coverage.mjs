// Preload from the root in an isolated, instrumented test checkout.
// No bundle, server or case edits on disk. Only the in-memory harness is wrapped.
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { registerHooks, SourceMap } from "node:module";
import { basename, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const harness = pathToFileURL(resolve("tests/session-choice/select.mts")).href;
const output = process.env.CASE_EDGES;
const git = (...args) => execFileSync("git", args, { encoding: "utf8", maxBuffer: 32 << 20 });
const tree = git("rev-parse", "HEAD").trim();
const files = git("ls-files", "-z", "web", "next").split("\0").filter(Boolean);
const sources = new Map();
function original(path, content) {
  if (!path || !content) return;
  if (!sources.has(path)) {
    const matches = files.filter(file => basename(file) === basename(path) && readFileSync(file, "utf8") === content);
    sources.set(path, matches.length === 1 ? matches[0] : null);
  }
  return sources.get(path);
}

// sample executed function entries only. A script loading does not imply
// every bundled module ran. Unknown scripts and maps are reported explicitly.
export function modules(script, map, lookup) {
  const locations = new SourceMap(map);
  const starts = [0];
  for (const match of script.source.matchAll(/\n/g)) starts.push(match.index + 1);
  const found = new Set();
  for (const fn of script.functions) {
    const first = fn.ranges[0];
    if (!first?.count || first.startOffset === 0) continue;
    const line = starts.findLastIndex(offset => offset <= first.startOffset);
    const pos = locations.findEntry(line, first.startOffset - starts[line]);
    const i = map.sources.indexOf(pos?.originalSource);
    const input = lookup(map.sources[i], map.sourcesContent?.[i]);
    if (input) found.add(input);
  }
  return found;
}

async function sample(context, label, run) {
  const pages = new Map();
  const warnings = new Set();
  const inputs = new Set();
  const attach = page => {
    if (!pages.has(page)) pages.set(page, page.coverage.startJSCoverage({ resetOnNavigation: false })
      .catch(() => warnings.add("late or closed tab")));
  };
  context.on("page", attach);
  context.pages().forEach(attach);
  await Promise.all(pages.values());
  await run();
  for (const [page, ready] of pages) {
    await ready;
    if (page.isClosed()) {
      warnings.add("closed tab");
      continue;
    }
    for (const script of await page.coverage.stopJSCoverage()) {
      if (!script.url || !script.source) continue;
      const file = basename(new URL(script.url).pathname);
      if (!file.endsWith(".js")) continue;
      try {
        const asset = resolve(process.env.PAGE, "assets", file);
        if (readFileSync(asset, "utf8") !== script.source) throw Error("different generation");
        const map = JSON.parse(readFileSync(resolve(process.env.CASE_MAPS, file + ".map"), "utf8"));
        const used = modules(script, map, original);
        if (!used.size) throw Error("no matched functions");
        for (const input of used) inputs.add(input);
      } catch {
        warnings.add(file);
      }
    }
  }
  if (!inputs.size) throw Error("no matching source maps");
  const rows = [...inputs].map(input => JSON.stringify({
    tree, input, first: 1, last: readFileSync(input, "utf8").split("\n").length,
    case: "stand:" + label.split(" ")[1], proof: "Chromium V8 function entry, module level, " + label,
  }));
  return () => {
    writeFileSync(output + ".warnings", JSON.stringify([...warnings]), { flag: "wx" });
    writeFileSync(output, rows.join("\n") + "\n", { flag: "wx" });
  };
}

if (output) {
  if (git("status", "--porcelain") || process.env.ROUNDS !== "1" ||
    process.argv[2] !== "--exact" || process.argv.length !== 4 || !/^chromium-(desktop|phone) \w+$/.test(process.argv[3]))
    throw Error("one ordinary Chromium label and clean checkout required");
  globalThis.recordModules = sample;
  registerHooks({
    load(url, context, next) {
      const loaded = next(url, context);
      if (url !== harness) return loaded;
      const code = String(loaded.source);
      const call = "await run(context, url, phone);";
      const ok = 'console.log("ok", label, round);';
      if ([call, ok].some(token => code.split(token).length !== 2)) throw Error("harness changed");
      return { ...loaded, source: code
        .replace(call, "const finish = await globalThis.recordModules(context, label, () => run(context, url, phone));")
        .replace(ok, "finish(); " + ok) };
    },
  });
}
