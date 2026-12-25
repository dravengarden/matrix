// gate-scope.ts <full-gate-commit> <receipt>: may the gate of HEAD leave out the
// Rust test runs, because only the web client changed since that commit?
//
// Prints `web-only` when that is proven, otherwise `full: <reason>`. Anything
// unknown, unreadable or unexpected is `full`; a caller compares the whole
// output with `web-only` and takes everything else, an empty output too, for the
// full gate. Nothing calls this yet.
//
// The receipt is the JSON that a passed full gate leaves for its commit:
//   {"gate":"full","result":"passed","commit":"<40 hex digits>"}
// A web-only gate leaves none, so the changes since the last full gate add up.

const BASELINE = "ops/namespace-baseline.jsonl";
// The list of signals and the table generated from it name the client file that
// owns each signal. That is text for people, and nothing opens the file by it.
const NAMES_OWNERS = [
  "components/signal-codes/src/codes.rs",
  "observability/signal-codes.toml",
];
// The one Rust file that compiles a client file in, and the file it takes.
const KNOWN_READER = "src/protocol_contract.rs";
const KNOWN_READ = "../web/src/protocol.ts";

const FOLDERS: readonly [prefix: string, extensions: readonly string[]][] = [
  ["web/src/", ["ts", "tsx", "css", "md"]],
  ["storybook/src/", ["ts", "tsx", "css", "md"]],
  ["tests/visual/", ["ts", "tsx", "css", "png"]],
];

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

/** Why this receipt does not prove a passed full gate of the commit, or null. */
export function receiptProblem(text: string, commit: string): string | null {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return "the receipt is no JSON";
  }
  const receipt = value as Record<string, unknown> | null;
  return receipt?.gate === "full" &&
    receipt.result === "passed" &&
    receipt.commit === commit
    ? null
    : `no passed full gate of ${commit}`;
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

async function decide(
  cwd: string,
  commit: string,
  receipt: string,
): Promise<string> {
  if (!/^[0-9a-f]{40}$/.test(commit)) return "full: the commit is no full hash";
  const proof = receiptProblem(await Bun.file(receipt).text(), commit);
  if (proof) return `full: ${proof}`;
  const root = git(cwd, ["rev-parse", "--show-toplevel"]).trimEnd();
  if (git(root, ["status", "--porcelain", "--untracked-files=all"]) !== "") {
    return "full: the checkout has changes that are not committed";
  }
  if (git(root, ["merge-base", commit, "HEAD"]).trim() !== commit) {
    return "full: HEAD does not descend from the commit of the full gate";
  }
  const paths = changedPaths(
    git(root, ["diff-tree", "-r", "-z", "--raw", "--no-renames", commit, "HEAD"]),
  );
  if (typeof paths === "string") return `full: ${paths}`;
  if (paths.length === 0) return "full: nothing changed";
  for (const path of paths) {
    const problem = pathProblem(path);
    if (problem) return `full: ${problem}`;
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
  return "web-only";
}

/** `web-only`, or `full: <reason>`; an error is a reason as well. */
export async function gateScope(
  cwd: string,
  commit: string,
  receipt: string,
): Promise<string> {
  try {
    return await decide(cwd, commit, receipt);
  } catch (error) {
    return `full: ${error instanceof Error ? error.message : String(error)}`;
  }
}

if (import.meta.main) {
  const [commit, receipt, ...rest] = process.argv.slice(2);
  const answer =
    commit && receipt && rest.length === 0
      ? await gateScope(process.cwd(), commit, receipt)
      : "full: usage: gate-scope.ts <full-gate-commit> <receipt>";
  console.log(answer.replaceAll("\n", " "));
}
