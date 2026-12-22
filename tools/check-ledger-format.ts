// A Home ledger format must be readable one release before any release writes
// it. Compare the declared formats with the integrated base; the deployment
// checks the same rule again on the releases themselves.
const FILE = "components/store/src/ledger_format.json";

export type Formats = { reader: number; writer: number };

export function parseFormats(text: string): Formats {
  const value = JSON.parse(text) as Partial<Formats>;
  const { reader, writer } = value;
  if (
    Object.keys(value).sort().join() !== "reader,writer" ||
    !Number.isInteger(reader) ||
    !Number.isInteger(writer) ||
    reader! < 1 ||
    writer! < 0
  ) {
    throw new Error(`${FILE} must hold exactly a positive reader and a writer`);
  }
  return { reader: reader!, writer: writer! };
}

/** `base` is null when the base predates the declaration and reads nothing. */
export function formatProblem(
  base: Formats | null,
  next: Formats,
): string | null {
  const readable = base?.reader ?? 0;
  if (next.writer > next.reader) {
    return `writer ${next.writer} is above this release's own reader ${next.reader}`;
  }
  if (next.reader < readable || next.writer < (base?.writer ?? 0)) {
    return "a format can never be withdrawn; a stored ledger may need it";
  }
  if (next.writer > readable) {
    return (
      `writer ${next.writer} is above reader ${readable} of the integrated base; ` +
      "release the reader first and raise the writer in a later release"
    );
  }
  return null;
}

function git(...args: string[]): string | null {
  const result = Bun.spawnSync(["git", ...args]);
  return result.success ? result.stdout.toString().trim() : null;
}

function baseCommit(): string {
  const head = git("rev-parse", "HEAD");
  const merged = git("merge-base", "refs/remotes/origin/main", "HEAD");
  // On the integrated branch itself, compare with what it followed.
  const base = merged === head ? git("rev-parse", "HEAD^1") : merged;
  if (!base) throw new Error("the ledger format check needs an origin/main");
  return base;
}

if (import.meta.main) {
  const base = baseCommit();
  const listed = git("ls-tree", "--name-only", base, "--", FILE);
  const before = listed ? git("show", `${base}:${FILE}`) : null;
  if (listed === null || (listed && before === null)) {
    throw new Error(`cannot read ${FILE} at ${base}`);
  }
  const problem = formatProblem(
    before === null ? null : parseFormats(before),
    parseFormats(await Bun.file(FILE).text()),
  );
  if (problem) {
    console.error(`ledger format: ${problem}`);
    process.exit(1);
  }
  console.log(`ledger format: consistent with ${base.slice(0, 12)}`);
}
