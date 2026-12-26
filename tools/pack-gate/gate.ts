import { join, resolve } from "node:path";
import { strictJson } from "../../contracts/strict-json.ts";
import { Command } from "../lib/command.ts";
import { build, check, digest } from "./build.ts";
import { preflight, readers } from "./preflight.ts";
import { loadWorker, replay } from "./replay.ts";

async function verify(command: string, args: readonly string[]): Promise<void> {
  const result = await new Command(command, {
    args,
    env: { PATH: resolve("web/node_modules/.bin") + ":" + process.env["PATH"] },
  }).spawn().status;
  check(result.success, command + " failed");
}

async function staticChecks(dir: string, scratch: string): Promise<void> {
  const files = Array.from(
    new Bun.Glob("**/*.ts").scanSync({ cwd: dir, absolute: true, dot: true }),
  );
  for (const path of files) {
    const text = await Bun.file(path).text();
    check(
      !/(?:oxlint|eslint)-disable|biome-ignore|@ts-(?:ignore|expect-error|nocheck)/.test(text),
      "disabled check in " + path,
    );
    check(text.split("\n").length <= 801, "file too long: " + path);
  }
  const tests = files.filter((path) => path.startsWith(join(dir, "tests") + "/"));
  check(
    tests.some((path) => path.endsWith(".test.ts")),
    "missing Pack tests",
  );
  const testConfig = join(scratch, "tests.json");
  await Bun.write(
    testConfig,
    JSON.stringify({
      extends: resolve("tools/pack-gate/tsconfig.json"),
      compilerOptions: { typeRoots: [resolve("node_modules/@types")] },
      include: [],
      files,
    }),
  );
  const config = join(scratch, "tsconfig.json");
  await Bun.write(
    config,
    JSON.stringify({
      extends: resolve("contract/tsconfig.json"),
      compilerOptions: { exactOptionalPropertyTypes: true, types: [] },
      include: [],
      files: files.filter((path) => !tests.includes(path)),
    }),
  );
  const results = await Promise.allSettled([
    verify("contract/node_modules/.bin/tsc", ["-p", config]),
    verify("contract/node_modules/.bin/tsc", ["-p", testConfig]),
    verify("web/node_modules/.bin/oxlint", [
      "--type-aware",
      "--disable-nested-config",
      "--tsconfig",
      testConfig,
      "-c",
      "tools/pack-gate/actor-lint.json",
      ...files,
    ]),
  ]);
  for (const result of results) if (result.status === "rejected") throw result.reason;
}

async function run(): Promise<void> {
  const [path, scratch, stored] = process.argv.slice(2);
  check(path && scratch, "expected Pack and scratch directories");
  const dir = resolve(path);
  const candidate = await build(dir, "local");
  const fits = await readers(dir, candidate.contract);
  const bytes = await Bun.file(stored || join(dir, "tests/stored.json")).text();
  const scan = preflight(candidate, strictJson(bytes, 16 * 1024 * 1024, 32), fits);
  await staticChecks(dir, scratch);
  await verify(process.execPath, ["test", join(dir, "tests")]);
  const samples = strictJson(
    await Bun.file(join(dir, "tests/replay.json")).text(),
    1024 * 1024,
    32,
  );
  const turns = await replay(candidate, samples, fits, await loadWorker(candidate.source));
  const artifact = digest(candidate.artifact);
  const file = "target/pack-gate/" + artifact + ".json";
  await Bun.write(file, candidate.artifact);
  console.log(
    JSON.stringify({
      component: candidate.name,
      contract: candidate.contract,
      artifact,
      file,
      stored: digest(bytes),
      ...scan,
      turns,
      unsigned: true,
    }),
  );
}

await run();
