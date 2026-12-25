// gate-scope.ts: may a gate leave out the Rust test runs, because only the web
// client changed since the last full gate? The gate (`check-gate`) asks it only
// when MATRIX_GATE_WEB_ONLY=1; without that every gate is full.
//
//   decide                  `web-only <commit of that full gate>`, or `full: <reason>`
//   state                   `<commit> <tree>` of a checkout without changes
//   record <commit> <tree>  notes a passed full gate; run by the full gate alone
//
// Anything unknown, unreadable or unexpected is `full`. A web-only gate notes
// nothing, so the changes since the last full gate add up. A passed full gate is
//   $XDG_STATE_HOME/matrix-gate/full/<commit>.json   (~/.local/state by default)
//   {"gate":"full","result":"passed","commit":"<40 hex>","tree":"<40 hex>",...}
// and whoever releases a Controller or a Machine can ask for exactly that file.

import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { isAbsolute, join } from "node:path";

const BASELINE = "ops/namespace-baseline.jsonl";
// The list of signals and the table generated from it name the client file that
// owns each signal. That is text for people, and nothing opens the file by it.
const NAMES_OWNERS = ["components/signal-codes/src/codes.rs", "observability/signal-codes.toml"];
// The one Rust file that compiles a client file in, and the file it takes.
const KNOWN_READER = "src/protocol_contract.rs";
const KNOWN_READ = "../web/src/protocol.ts";

const FOLDERS: readonly [prefix: string, extensions: readonly string[]][] = [
  ["web/src/", ["ts", "tsx", "css", "md"]],
  ["storybook/src/", ["ts", "tsx", "css", "md"]],
  ["tests/visual/", ["ts", "tsx", "css", "png"]],
];

// The first lines of a file that a program or another project owns.
const GENERATED = /@generated|do not edit|generated (by|from)|auto-?generated/i;

/** Why this path needs the full gate, or null. */
export function pathProblem(path: string): string | null {
  if (path === BASELINE) return null; // its lines are checked on their own
  const folder = FOLDERS.find(([prefix]) => path.startsWith(prefix));
  if (!folder) return `${path} is outside the client folders`;
  const name = path.slice(path.lastIndexOf("/") + 1);
  if (path === "web/src/protocol.ts") return `${path} is compiled into Rust`;
  if (name.includes(".generated.")) return `${path} is generated`;
  if (!/^[\w./@+-]+$/.test(path) || path.split("/").includes("..")) {
    return `${path} has an unusual name`;
  }
  const extension = name.includes(".") ? name.slice(name.lastIndexOf(".") + 1) : "";
  return folder[1].includes(extension) ? null : `${path} is no client source`;
}

/** Why this change of the namespace list needs the full gate, or null. */
export function baselineProblem(before: string, after: string): string | null {
  const count = (text: string) => {
    const lines = new Map<string, number>();
    for (const line of text.split("\n")) lines.set(line, (lines.get(line) ?? 0) + 1);
    return lines;
  };
  const [old, now] = [count(before), count(after)];
  for (const line of new Set([...old.keys(), ...now.keys()])) {
    if (old.get(line) === now.get(line)) continue;
    let entry: unknown;
    try {
      entry = JSON.parse(line);
    } catch {
      return `${BASELINE} changed in a line that is no entry`;
    }
    const path = Array.isArray(entry) ? entry[1] : undefined;
    if (typeof path !== "string" || path === BASELINE || pathProblem(path)) {
      return `${BASELINE} changed for something else than client files`;
    }
  }
  return null;
}

/** Why this record does not prove a passed full gate of the commit, or null. */
export function recordProblem(text: string, commit: string, tree: string): string | null {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return `the record of ${commit} is no JSON`;
  }
  const record = value as Record<string, unknown> | null;
  return record?.gate === "full" &&
    record.result === "passed" &&
    record.commit === commit &&
    record.tree === tree
    ? null
    : `the record of ${commit} is not that of its passed full gate`;
}

function git(cwd: string, args: string[], allowed = [0]): string {
  const result = Bun.spawnSync(["git", ...args], {
    cwd,
    stderr: "pipe",
  });
  if (!allowed.includes(result.exitCode)) {
    throw new Error(`git ${args[0]}: ${result.stderr.toString().trim()}`);
  }
  return new TextDecoder("utf-8", { fatal: true }).decode(result.stdout);
}

/** The changed paths, or the reason why their kind of change needs the full gate. */
export function changedPaths(raw: string): string[] | string {
  const fields = raw.split("\0");
  if (fields.pop() !== "") return "the list of changes is cut off";
  const paths: string[] = [];
  for (let i = 0; i < fields.length; i += 2) {
    const [head, path] = [fields[i], fields[i + 1]];
    // Without rename detection a renamed file is one that went and one that came.
    const match = /^:(\d{6}) (\d{6}) [0-9a-f]+ [0-9a-f]+ ([AMD])$/.exec(head ?? "");
    if (!match || !path) return "a change of an unknown kind";
    // Plain files only: no link, submodule or program.
    const modes = [match[1], match[2]].filter((mode) => mode !== "000000");
    if (modes.some((mode) => mode !== "100644")) return `${path} is no plain file`;
    paths.push(path);
  }
  return paths;
}

const HASH = /^[0-9a-f]{40}$/;

/** Where the passed full gates of this user are noted, outside every checkout. */
export function recordFolder(env = process.env): string {
  const state = env.XDG_STATE_HOME || join(homedir(), ".local/state");
  if (!isAbsolute(state)) throw new Error("the state directory is no absolute path");
  return join(state, "matrix-gate/full");
}

/** Commit and tree of a checkout without changes; an error otherwise. */
export function checkoutState(cwd: string): { root: string; commit: string; tree: string } {
  const root = git(cwd, ["rev-parse", "--show-toplevel"]).trimEnd();
  if (git(root, ["status", "--porcelain", "--untracked-files=all"]) !== "") {
    throw new Error("the checkout has changes that are not committed");
  }
  const [commit = "", tree = ""] = git(root, ["rev-parse", "HEAD", "HEAD^{tree}"]).split("\n");
  if (!HASH.test(commit) || !HASH.test(tree)) throw new Error("HEAD is no commit");
  return { root, commit, tree };
}

/** Notes a passed full gate, if the checkout is still the one it started with. */
export function record(cwd: string, folder: string, commit: string, tree: string): string {
  const now = checkoutState(cwd);
  if (now.commit !== commit || now.tree !== tree) {
    throw new Error("the checkout changed during the gate");
  }
  mkdirSync(folder, { recursive: true });
  const file = join(folder, `${commit}.json`);
  const text = { gate: "full", result: "passed", commit, tree, at: new Date().toISOString() };
  const draft = `${file}.${process.pid}`;
  writeFileSync(draft, `${JSON.stringify(text)}\n`);
  renameSync(draft, file);
  return file;
}

function decide(cwd: string, folder: string): string {
  const { root } = checkoutState(cwd);
  // The latest commit in the history of HEAD with a record. One that cannot be
  // trusted ends the search: nobody looks past it for an older one.
  const history = git(root, ["rev-list", "HEAD"]).split("\n");
  const commit = history.find((id) => HASH.test(id) && existsSync(join(folder, `${id}.json`)));
  if (!commit) return "full: no commit in the history of HEAD has a recorded full gate";
  const tree = git(root, ["rev-parse", `${commit}^{tree}`]).trim();
  const proof = recordProblem(readFileSync(join(folder, `${commit}.json`), "utf8"), commit, tree);
  if (proof) return `full: ${proof}`;
  const paths = changedPaths(
    git(root, ["diff-tree", "-r", "-z", "--raw", "--no-renames", commit, "HEAD"]),
  );
  if (typeof paths === "string") return `full: ${paths}`;
  if (paths.length === 0) return "full: nothing changed";
  for (const path of paths) {
    const problem = pathProblem(path);
    if (problem) return `full: ${problem}`;
  }
  // A generated file may not have it in its name. Its first lines say so then.
  for (const revision of [commit, "HEAD"]) {
    const there = new Set(git(root, ["ls-tree", "-r", "-z", "--name-only", revision]).split("\0"));
    for (const path of paths.filter((path) => there.has(path) && !path.endsWith(".png"))) {
      const top = git(root, ["show", `${revision}:${path}`])
        .split("\n", 5)
        .join("\n");
      if (GENERATED.test(top)) return `full: ${path} says that it is generated or copied`;
    }
  }
  if (paths.includes(BASELINE)) {
    const problem = baselineProblem(
      git(root, ["show", `${commit}:${BASELINE}`]),
      git(root, ["show", `HEAD:${BASELINE}`]),
    );
    if (problem) return `full: ${problem}`;
  }
  // The Rust and Nix sources are those of the full gate. Does one name a changed
  // file, or compile a client file in that this script does not know?
  const sources = ["--", ":(glob)**/*.rs", ":(glob)**/*.nix", ":(glob)**/*.toml"];
  const grep = (args: string[]) =>
    git(root, ["grep", ...args, "HEAD", ...sources], [0, 1])
      .split("\n")
      .filter((line) => line !== "")
      .map((line) => line.slice("HEAD:".length));
  const named = grep(["-l", "-F", ...paths.flatMap((path) => ["-e", path])]);
  const reader = named.find((file) => !NAMES_OWNERS.includes(file));
  if (reader) return `full: ${reader} names a changed file`;
  const includes = "include(_str|_bytes|_dir)?!.*(web/|storybook/|tests/visual/)";
  for (const line of grep(["-E", includes])) {
    if (!(line.startsWith(`${KNOWN_READER}:`) && line.includes(`"${KNOWN_READ}"`))) {
      return `full: ${line.split(":")[0]} compiles in a client file`;
    }
  }
  return `web-only ${commit}`;
}

/** `web-only <commit>`, or `full: <reason>`; an error is a reason as well. */
export function gateScope(cwd: string, folder: string): string {
  try {
    return decide(cwd, folder);
  } catch (error) {
    return `full: ${error instanceof Error ? error.message : String(error)}`;
  }
}

function main([command, ...args]: string[]): string {
  const cwd = process.cwd();
  if (command === "decide" && args.length === 0) return gateScope(cwd, recordFolder());
  if (command === "state" && args.length === 0) {
    const { commit, tree } = checkoutState(cwd);
    return `${commit} ${tree}`;
  }
  const [commit, tree] = args;
  if (command === "record" && commit && tree && args.length === 2) {
    return record(cwd, recordFolder(), commit, tree);
  }
  throw new Error("usage: gate-scope.ts decide | state | record <commit> <tree>");
}

if (import.meta.main) {
  try {
    console.log(main(process.argv.slice(2)).replaceAll("\n", " "));
  } catch (error) {
    console.error(`gate-scope: ${error instanceof Error ? error.message : String(error)}`);
    process.exitCode = 1;
  }
}
