import { readFile } from "node:fs/promises";
import { Command } from "../tools/lib/command.ts";

const issues: string[] = [];
const sources: string[] = [];
const files = new Bun.Glob("**/*");
for await (const file of files.scan({ cwd: "actors", dot: true, onlyFiles: true })) {
  if (
    /(^|\/)(tsconfig[^/]*\.json|\.oxlintrc\.json|oxlint\.config\..*)$/.test(file) &&
    file !== "tsconfig.json" &&
    file !== ".oxlintrc.json"
  )
    issues.push("extra configuration: " + file);
  if (!file.endsWith(".ts")) continue;
  const path = "actors/" + file;
  sources.push(path);
  const component = file.split("/")[0];
  if (!file.includes("/") || !(await Bun.file("actors/" + component + "/actor.toml").exists())) {
    issues.push("missing component manifest: " + file);
  }
  const lines = (await readFile(path, "utf8")).split("\n");
  for (const [i, line] of lines.entries()) {
    if (!/(?:oxlint|eslint)-disable|biome-ignore|@ts-(?:ignore|expect-error|nocheck)/.test(line))
      continue;
    const date = /\buntil=(\d{4}-\d{2}-\d{2})\b/.exec(line)?.[1];
    if (
      !date ||
      !/\bowner=[\w-]+\b/.test(line) ||
      !(Date.parse(date) > Date.now()) ||
      new Date(date).toISOString().slice(0, 10) !== date
    ) {
      issues.push("missing or expired exception: " + file + ":" + (i + 1));
    }
  }
}

async function run(label: string, command: Command): Promise<void> {
  const result = await command.output();
  for (const output of [result.stdout, result.stderr]) {
    if (output.length > 0) console.log(new TextDecoder().decode(output));
  }
  if (!result.success) issues.push(label + " exited " + result.code);
}

await run(
  "TypeScript",
  new Command("contract/node_modules/.bin/tsc", { args: ["-p", "actors/tsconfig.json"] }),
);
await run(
  "Oxlint",
  new Command("web/node_modules/.bin/oxlint", {
    env: { PATH: process.cwd() + "/web/node_modules/.bin:" + process.env["PATH"] },
    args: [
      "--type-aware",
      "-c",
      "actors/.oxlintrc.json",
      ...sources,
      "contract/contract.generated.ts",
    ],
  }),
);
console.log(JSON.stringify({ actors: sources.length, issues, reportOnly: true }));
