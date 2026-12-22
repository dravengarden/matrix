// Purity check of components/session-rules (its README explains why).
//
// The crate decides; it never acts. Cargo enforces most of that, so this check
// pins the dependency list itself, and then refuses the parts of the standard
// library that reach a clock, a file, a socket, a process, a thread or global
// state. Test code follows the same rule: a rule test needs no runtime.

import { readdir, readFile } from "node:fs/promises";
import { join } from "node:path";
import { rustCode } from "./check-structure.ts";

export const CRATE = "components/session-rules";

/** Data formats only, and a generator for tests. */
const ALLOWED: Record<string, readonly string[]> = {
  dependencies: ["serde", "serde_json"],
  "dev-dependencies": ["proptest"],
};

/** `std` modules that observe or change the world outside the arguments. */
const FORBIDDEN_STD = ["env", "fs", "io", "net", "os", "path", "process", "sync", "thread"];
const FORBIDDEN_NAMES = ["Instant", "SystemTime", "UNIX_EPOCH", "thread_local", "static mut"];

export function manifestErrors(manifest: string): string[] {
  const errors: string[] = [];
  const parsed = Bun.TOML.parse(manifest) as Record<string, unknown>;
  for (const section of Object.keys(parsed)) {
    if (section === "features" || section === "target" || section === "build-dependencies") {
      errors.push(`[${section}] is not allowed: the crate has one form`);
    }
  }
  if ((parsed.package as Record<string, unknown> | undefined)?.build !== undefined) {
    errors.push("a build script is not allowed");
  }
  for (const [section, allowed] of Object.entries(ALLOWED)) {
    for (const name of Object.keys((parsed[section] as object | undefined) ?? {})) {
      if (!allowed.includes(name)) errors.push(`${section}: ${name} is not allowed`);
    }
  }
  return errors;
}

export function sourceErrors(path: string, source: string): string[] {
  const code = rustCode(source);
  const errors: string[] = [];
  const report = (index: number, what: string) => {
    errors.push(`${path}:${code.slice(0, index).split("\n").length}: ${what}`);
  };
  for (const match of code.matchAll(/\bstd\s*::\s*(?:([a-z_]+)|\{([^;]*)\})/g)) {
    // A grouped import names its modules at any depth; none of the forbidden
    // names is also an item the crate could need from an allowed module.
    const names = match[1] ? [match[1]] : [...match[2]!.matchAll(/[a-z_]+/g)].map((m) => m[0]);
    for (const name of names) {
      if (FORBIDDEN_STD.includes(name)) report(match.index, `std::${name} is not allowed`);
    }
  }
  for (const name of FORBIDDEN_NAMES) {
    for (const match of code.matchAll(new RegExp(`\\b${name}\\b`, "g"))) {
      report(match.index, `${name} is not allowed: time and state come in as arguments`);
    }
  }
  for (const match of code.matchAll(/\bextern\s+crate\s+std\b|\buse\s+std\s*(?:;|as\b)/g)) {
    report(match.index, "std may not be renamed or re-imported");
  }
  return errors;
}

async function rustSources(dir: string): Promise<string[]> {
  const out: string[] = [];
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) out.push(...(await rustSources(path)));
    else if (entry.name.endsWith(".rs")) out.push(path);
  }
  return out.sort();
}

if (import.meta.main) {
  const manifest = await readFile(join(CRATE, "Cargo.toml"), "utf8");
  const errors = manifestErrors(manifest).map((error) => `${CRATE}/Cargo.toml: ${error}`);
  const paths = [
    ...(await rustSources(join(CRATE, "src"))),
    ...(await rustSources(join(CRATE, "tests"))),
  ];
  for (const path of paths) errors.push(...sourceErrors(path, await readFile(path, "utf8")));
  if (errors.length > 0) {
    console.error(`Session rules must stay pure:\n${errors.join("\n")}`);
    process.exitCode = 1;
  } else {
    console.log(`Session rules: ${paths.length} files, pure`);
  }
}
