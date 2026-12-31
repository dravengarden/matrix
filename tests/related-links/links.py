"""Recorded links between source lines and the tests that executed them.

    links.py build   --revision REV --functions F --browser DIR --rust DIR [--bun DIR] --out FILE
    links.py select  BASE HEAD [--links FILE] [--no-tests]
    links.py refresh HEAD [--links FILE]          list only what a change makes stale
    links.py merge   HEAD --fresh FILE --out FILE keep the rest, moved to the new lines

The store holds one revision. For every source file it has rows of lines and, for
each row, the set of cases that executed it. An empty set is knowledge too: no
recorded case runs that code. Only positive executions make a link. Selection
code can import this file: load(), then choose(store, base, head).
"""
import argparse
from collections import Counter, defaultdict
from functools import lru_cache
import gzip
import json
from pathlib import Path
from posixpath import normpath
import re
import subprocess

HERE = Path(__file__).resolve().parent
TESTS = re.compile(r"^(tests/|next/tests/)|/tests/|(\.test|\.isolated)\.[mc]?[jt]sx?$")
# A block that more than a quarter of the cases with one set-up execute is common.
COMMON = 4
SCRIPT = re.compile(r"\.([mc]?[jt]sx?)$")


def git(*args):
    return subprocess.check_output(["git", *args]).decode(errors="replace")


@lru_cache(maxsize=2048)
def text(rev, path):
    try:
        return subprocess.check_output(["git", "show", f"{rev}:{path}"], stderr=subprocess.DEVNULL).decode(errors="replace").split("\n")
    except subprocess.CalledProcessError:
        return None


@lru_cache(maxsize=4096)
def hunks(old, new, path):
    diff = git("diff", "--no-ext-diff", "--no-textconv", "--no-color", "--no-renames", "-U0", old, new, "--", path)
    return [tuple(int(x) if x else 1 for x in m) for m in
            re.findall(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@", diff, re.M)]


# ---------------------------------------------------------------- store

def pack(numbers):
    """Ascending numbers as differences. Runs of ones become x and their length."""
    out, last, run = [], -1, 0
    for n in sorted(numbers):
        if n == last + 1:
            run += 1
        else:
            if run:
                out.append(f"x{run}")
            out.append(str(n - last))
            run = 0
        last = n
    return " ".join(out + ([f"x{run}"] if run else []))


def unpack(line):
    out, last = [], -1
    for part in line.split():
        for step in [1] * int(part[1:]) if part[0] == "x" else [int(part)]:
            last += step
            out.append(last)
    return frozenset(out)


class Store:
    def __init__(self, revision, cases, files, facts):
        self.revision, self.cases, self.files, self.facts = revision, cases, files, facts
        self.kinds = Counter(map(self.kind, range(len(cases))))

    def kind(self, number):
        """Cases with the same set-up: one harness, or one suite of one binary."""
        case = self.cases[number]
        return case.split(":")[0] if case.startswith(("stand:", "bun:")) else re.match(r"\w+:(?:[^:]|::)+", case)[0]

    @property
    @lru_cache(maxsize=4)
    def starts(self):
        """Observed requests and fixture switches, independent of case names."""
        roles = defaultdict(set)
        for i, case in enumerate(self.cases):
            if not case.startswith("stand:"):
                continue
            fact = self.facts.get(case, {})
            requests = set(fact.get("requests", ()))
            offers = set(fact.get("offers", ()))
            if "stand /auth/sign-out" in requests:
                roles[i].add("signed out")
            if "noHolds" in offers:
                roles[i].add("older service")
            if any(re.match("slow|stall|delayed", o) for o in offers):
                roles[i].add("late answer")
        # Only attribute a switch to a recorded fixture block, never to the
        # surrounding dispatch loop. A switch can exercise more than one path.
        for path, rows in self.files.items():
            if not path.startswith("tests/session-choice/"):
                continue
            source = text(self.revision, path) or []
            for first, last, hits, _ in rows:
                if not hits or len(hits) * COMMON > self.kinds["stand"]:
                    continue
                block = "\n".join(source[first - 1:last])
                if re.search(r"\.setOffline\(true\)", block):
                    for i in hits:
                        roles[i].add("offline")
                        if ".destroy()" in block:
                            roles[i].add("disconnected watch")
                if re.search(r"\b\w+Bad\s*=\s*[1-9]", block):
                    for i in hits:
                        roles[i].add("late capabilities")
        for i, case in enumerate(self.cases):
            if not case.startswith("stand:"):
                continue
            if not roles[i]:
                roles[i].add("normal")
            if {"disconnected watch", "late answer"} <= roles[i]:
                roles[i].add("disconnected watch with delayed reply")
        return roles

    def save(self, path):
        sets, index, files = [], {}, {}
        for name, rows in sorted(self.files.items()):
            files[name] = []
            for first, last, hit, title in rows:
                if hit not in index:
                    index[hit] = len(sets)
                    sets.append(pack(hit))
                files[name].append([first, last - first, index[hit], *([title] if title else [])])
        data = dict(revision=self.revision, cases=self.cases, sets=sets, files=files, facts=self.facts)
        path.write_bytes(gzip.compress(json.dumps(data, separators=(",", ":")).encode(), 9, mtime=0))


def load(path=None):
    path = path or max(HERE.glob("recorded/*.json.gz"))
    return decode(json.loads(gzip.decompress(Path(path).read_bytes())))


def decode(data):
    sets = [unpack(line) for line in data["sets"]]
    files = {name: [(row[0], row[0] + row[1], sets[row[2]], row[3] if len(row) > 3 else "") for row in rows]
             for name, rows in data["files"].items()}
    return Store(data["revision"], data["cases"], files, data["facts"])


def outer(rows):
    """Leave out a block that exactly the cases of its surroundings execute."""
    kept, open_rows = [], []
    for row in sorted(rows, key=lambda r: (r[0], -r[1])):
        while open_rows and open_rows[-1][1] < row[0]:
            open_rows.pop()
        if not open_rows or open_rows[-1][2] != row[2]:
            kept.append(row)
            open_rows.append(row)
    return kept


def build(args):
    cases, facts, hits = [], {}, defaultdict(lambda: defaultdict(set))
    known, names = defaultdict(set), {}
    # Harness and Rust lines. Every known line has one set.
    lines, instrumented = defaultdict(lambda: defaultdict(set)), defaultdict(set)

    def number(case):
        cases.append(case)
        return len(cases) - 1

    # Page functions and their blocks are ranges that can nest.
    functions = json.loads(args.functions.read_text())
    assert functions["revision"] == args.revision, "functions of another revision"
    table = [(path, first, last, name) for path, name, first, last in functions["functions"]]
    reached = {table[i][0] for folder in (*args.browser, args.bun) if folder for file in folder.glob("*.json")
               for i in json.loads(file.read_text()).get("hits", [])}
    for path, first, last, name in table:
        if path in reached:
            names[path, first, last] = name
            known[path].add((first, last))
    for file in sorted(file for folder in args.browser for file in folder.glob("*.json")):
        row = json.loads(file.read_text())
        layout, name = row["label"].split()
        case = number(f"stand:{name}@{layout}")
        for i in row["hits"]:
            path, first, last, _ = table[i]
            hits[path][first, last].add(case)
        for name, spans in row["harness"].items():
            for a, b in spans:
                for n in range(a, b + 1):
                    lines["tests/session-choice/" + name][n].add(case)
        facts[cases[case]] = dict(seconds=round(row["seconds"], 1), requests=[r for r in row["requests"] if "/assets/" not in r], offers=row["offers"], worker=row["worker"])
    units = {}
    if args.bun:
        for file in sorted(args.bun.glob("*.json")):
            row = json.loads(file.read_text())
            # The thousands of small tests under web/ run by file.
            name = f"bun:{row['file']}" + ("" if row["file"].startswith("web/") else f"#{row['test']}")
            case = units[name] if name in units else units.setdefault(name, number(name))
            for i in row["hits"]:
                path, first, last, _ = table[i]
                hits[path][first, last].add(case)
    nested = {path: outer((a, b, frozenset(hits[path].get((a, b), ())), names[path, a, b]) for a, b in spans)
              for path, spans in known.items()}

    # Equal neighbours are one row.
    for file in sorted(args.rust.glob("known-*")):
        for path, spans in json.loads(file.read_text()).items():
            instrumented[normpath(path)].update(n for a, b in spans for n in range(a, b + 1))
    for file in sorted(args.rust.glob("*.json")):
        row = json.loads(file.read_text())
        case = number(f"{row['suite']}:{row['binary']}:{row['test']}")
        facts[cases[case]] = dict(seconds=row["seconds"])
        for path, spans in row["lines"].items():
            for a, b in spans:
                for n in range(a, b + 1):
                    lines[normpath(path)][n].add(case)
    for path in sorted(instrumented.keys() | lines.keys()):
        every = instrumented[path]
        rows = []
        for n in sorted(every | lines[path].keys()):
            hit = frozenset(lines[path].get(n, ()))
            if rows and rows[-1][1] == n - 1 and rows[-1][2] == hit:
                rows[-1] = (rows[-1][0], n, hit, "")
            else:
                rows.append((n, n, hit, ""))
        nested[path] = rows
    Store(args.revision, cases, nested, facts).save(args.out)
    print(f"{len(cases)} cases, {len(nested)} files, {args.out.stat().st_size} bytes")


# ---------------------------------------------------------------- lines of a change

def moved(rev, ref, path, line):
    """The line of ref for an unchanged line of rev, else None."""
    offset = 0
    for a, b, c, d in hunks(rev, ref, path):
        start = a if b else a + 1
        if line < start:
            break
        if b and line < a + b:
            return None
        offset = (c + d) - (a + b) + (0 if d else 1) - (0 if b else 1)
    return line + offset


def places(rev, ref, path, first, count):
    """Lines of ref that stand for a changed range of rev. When none is left
    there, the two surviving lines of ref that enclose the place."""
    exact = {there for line in range(first, first + count) if (there := moved(rev, ref, path, line))}
    if exact:
        return exact, None
    size, above, below = len(text(rev, path) or ()), first - (1 if count else 0), first + (count or 1)
    while above >= 1 and moved(rev, ref, path, above) is None:
        above -= 1
    while below <= size and moved(rev, ref, path, below) is None:
        below += 1
    if above < 1 or below > size:
        return exact, None
    return exact, (moved(rev, ref, path, above), moved(rev, ref, path, below))


NOTHING = re.compile(r"^\s*(//.*|/\*.*|\*.*|[)\]}>;,({\[]*|#\[.*\]|import\b.*|use .*|mod \w+;|pub mod \w+;)$")
ITEM = re.compile(r"^(?:export )?(?:default )?(?:declare )?(?:pub(?:\([\w:]+\))? )?(?:async )?"
                  r"(import|type|interface|const|let|var|class|enum|function|static|struct|trait|fn|impl|use|mod|macro_rules!)\b[ {*]*(?:mut )?(\w+)?")


@lru_cache(maxsize=4096)
def mentions(ref, name):
    try:
        return git("grep", "--threads=2", "-InwF", name, ref, "--", "web", "components", "next", "tests/session-choice").splitlines()
    except subprocess.CalledProcessError:
        return []


@lru_cache(maxsize=65536)
def reads(ref, file, path, stem, name):
    """Whether the file imports the name from the module, or names a data file."""
    body = "\n".join(text(ref, file) or [])
    if SCRIPT.search(path):
        return any(re.search(rf"\b{re.escape(name)}\b|\*", names) for names in
                   re.findall(rf"""(?:import|export)([^;'"]*?)from\s*["'][^"']*\b{re.escape(stem)}(?:\.[jt]sx?)?["']""", body))
    if path.endswith(".rs"):
        return file.endswith(".rs") and re.search(rf"\b{re.escape(stem)}\b", body) is not None
    return True


def rows_at(rows, line):
    """The innermost function of a line, and its parents while they share the line."""
    found = sorted((r for r in rows if r[0] <= line <= r[1]), key=lambda r: r[1] - r[0])
    out = []
    for row in found:
        out.append(row)
        if row[0] != line and row[1] != line:
            break
    return out


class Choice:
    def __init__(self, store):
        self.store, self.why, self.gaps, self.rows = store, defaultdict(set), {}, set()

    def add(self, cases, reason):
        self.rows.add(cases)
        for case in cases:
            self.why[self.store.cases[case]].add(reason)

    def pack_readers(self):
        # SESSION_FIXTURE is an environment input, not a source import.
        for hit in mentions(self.store.revision, "SESSION_FIXTURE"):
            _, file, line, _ = hit.split(":", 3)
            if file in self.store.files:
                self.line(file, int(line), " opens SESSION_FIXTURE")

    def compact(self):
        """Keep rare paths intact and cover each observed startup path per common block."""
        chosen, common = set(), set()
        for row in self.rows:
            parts = defaultdict(set)
            for c in row:
                parts[self.store.kind(c)].add(c)
            for kind, part in parts.items():
                if len(part) * COMMON <= self.store.kinds[kind]:
                    chosen.update(part)
                elif kind == "stand":
                    starts = defaultdict(set)
                    for c in part:
                        for role in self.store.starts[c]:
                            starts[role].add(c)
                    common.update(map(frozenset, starts.values()))
                else:
                    common.add(frozenset(part))
        while common := {part for part in common if not part & chosen}:
            votes = Counter(c for part in common for c in part)
            chosen.add(max(votes, key=lambda c: (
                votes[c], -self.store.facts.get(self.store.cases[c], {}).get("seconds", 0), -c)))
        return {self.store.cases[c] for c in chosen} | {
            name for name, reasons in self.why.items()
            if any(r.endswith(" opens SESSION_FIXTURE") for r in reasons)
        }

    def line(self, path, n, reason):
        """Whether the store knows this line. An empty set stays a gap."""
        rows = rows_at(self.store.files.get(path, ()), n)
        for row in rows:
            title = f"{path}:{row[0]}-{row[1]} {row[3]}".strip()
            if row[2]:
                self.add(row[2], title + reason)
            else:
                self.gaps[title] = "no recorded case executes this"
        return bool(rows)

    def between(self, path, above, below):
        """Code was only added or only removed here. What holds both lines changed."""
        rows = self.store.files.get(path, ())
        if any(row[3] for row in rows):
            found = sorted((r for r in rows if r[0] <= above and below <= r[1]), key=lambda r: r[1] - r[0])[:1]
        else:
            # Flat rows. A new item between two items touches neither.
            found = [r for n in (above, below) for r in rows if r[0] <= n <= r[1]]
            found = found if len(found) == 2 else []
        for row in found:
            title = f"{path}:{row[0]}-{row[1]} {row[3]}".strip()
            if row[2]:
                self.add(row[2], title + " around the edit")
            else:
                self.gaps[title] = "no recorded case executes this"

    def item(self, path, n, depth=0, seen=None):
        """A declaration outside functions reaches the executed lines that name it."""
        ref, seen = self.store.revision, seen if seen is not None else set()
        source = text(ref, path) or []
        if n > len(source) or NOTHING.match(source[n - 1]):
            return
        start = next((k for k in range(n, 0, -1) if ITEM.match(source[k - 1])), None)
        match = ITEM.match(source[start - 1]) if start else None
        if not match:
            self.gaps[f"{path}:{n}"] = "no declaration found for this line"
            return
        kind, name = match.groups()
        if kind in ("import", "use", "mod") or (SCRIPT.search(path) and kind in ("type", "interface")):
            return  # erased before the program runs, the type check reads it
        if kind in ("function", "fn") or name == "cases":
            self.gaps[f"{path}:{n} {name}"] = "no recorded case executes this"
            return
        field = re.match(r"\s+(?:pub(?:\([\w:]+\))? )?(\w+)\??:", source[n - 1])
        if path.endswith(".rs") and kind in ("struct", "enum") and field:
            name = field[1]
        self.named(path, name, depth, seen)

    def named(self, path, name, depth, seen):
        if not name or (path, name) in seen:
            return
        seen.add((path, name))
        ref, found = self.store.revision, False
        stem = Path(path).stem
        if stem in ("mod", "lib", "index", "main"):
            stem = Path(path).parent.name if Path(path).parent.name != "src" else Path(path).parent.parent.name
        # Only a declaration that leaves its file can be meant in another one.
        source = text(ref, path) or []
        shared = path not in self.store.files or any(
            re.match(r"\s*(export|pub)\b", line) and re.search(rf"\b{re.escape(name)}\b", line) for line in source)
        near = {}
        for hit in mentions(ref, name):
            _, file, line, _ = hit.split(":", 3)
            if file not in self.store.files:
                continue
            if name == Path(path).name and f"{Path(path).parent.name}/{name}" not in hit and \
                    not path.startswith(str(Path(file).parent) + "/"):
                continue  # another file of the same name
            if file not in near:
                near[file] = file == path or shared and reads(ref, file, path, stem, name)
            if near[file]:
                if self.line(file, int(line), f" names {name} of {path}"):
                    found = True
                elif depth < 2 and (file, int(line)) not in seen:
                    seen.add((file, int(line)))
                    self.item(file, int(line), depth + 1, seen)
        if not found and not depth:
            self.gaps[f"{path} {name}"] = "no executed line names this declaration"


def pack_input(path):
    return (path.startswith(("next/packs/session/", "next/crates/session-core/"))
            and not TESTS.search(path) and not path.endswith(".md"))


def choose(store, base, head, tests=True, both=True, *, paths=None):
    """Cases that executed code changed between two trees, with the reasons.

    both=False follows only what the base already had, as before a release: no
    recording can know a function that the change adds."""
    choice, ref = Choice(store), store.revision
    if paths is None:
        paths = [p for p in git("diff", "--name-only", "--no-renames", "-z", base, head, "--").split("\0") if p]
    for path in paths:
        if not tests and TESTS.search(path):
            continue
        if pack_input(path):
            choice.pack_readers()
            choice.gaps[path] = "uninstrumented Pack — SESSION_FIXTURE readers"
            if path not in store.files:
                continue
        if path not in store.files:
            source = text(ref, path) or text(head, path) or text(base, path)
            if re.search(r"\.(md|txt)$", path) and "crates" not in path:
                continue
            if source and not SCRIPT.search(path) and not path.endswith(".rs"):
                # An executed line that names the file reads it, or embeds it.
                before = len(choice.why)
                if "." in Path(path).name:
                    choice.named(path, Path(path).name, 1, set())
                if len(choice.why) == before:
                    choice.gaps[path] = "no executed line names this file"
            else:
                choice.gaps[path] = "not executed by any recorded case"
            continue
        exact, pairs = set(), set()
        for a, b, c, d in hunks(base, head, path):
            sides = [places(rev, ref, path, first, count)
                     for rev, first, count in ((base, a, b), (head, c, d))[: 2 if both else 1] if text(rev, path) is not None]
            lines = set().union(*(lines for lines, _ in sides))
            exact |= lines
            if not lines:
                pairs |= {pair for _, pair in sides if pair}
        source = text(ref, path) or []
        for n in sorted(exact):
            if n > len(source) or NOTHING.match(source[n - 1]):
                continue
            if not choice.line(path, n, ""):
                choice.item(path, n)
        for above, below in sorted(pairs):
            choice.between(path, above, below)
    return choice


# ---------------------------------------------------------------- command line

def exact_revision(name):
    return git("rev-parse", "--verify", "--end-of-options", name + "^{commit}").strip()


def merge(args):
    old, fresh, head = load(args.links), load(args.fresh), exact_revision(args.head)
    assert fresh.revision == head, "fresh links of another revision"
    replaced = set(fresh.cases)
    keep = {i: c for i, c in enumerate(old.cases) if c not in replaced}
    cases = [*keep.values(), *fresh.cases]
    index = {c: i for i, c in enumerate(cases)}
    left, right = defaultdict(dict), defaultdict(dict)
    for side, store, rename in ((left, old, {i: index[c] for i, c in keep.items()}),
                                (right, fresh, {i: index[c] for i, c in enumerate(fresh.cases)})):
        for name, listed in store.files.items():
            if text(head, name) is None:
                continue
            for first, last, hit, title in listed:
                # Rows without a name are single lines, named rows can nest.
                for x, y in [(first, last)] if title else [(n, n) for n in range(first, last + 1)]:
                    a, b = (moved(store.revision, head, name, n) for n in (x, y))
                    if a and b:
                        side[name][a, b] = {rename[i] for i in hit if i in rename}, title
    files = {}
    for name in sorted(left.keys() | right.keys()):
        merged = []
        spans = left[name].keys() | right[name].keys()
        for a, b in spans:
            hit, title = set(), ""
            for side, rev in ((left[name], old.revision), (right[name], head)):
                own = (a, b) if (a, b) in side else None
                # outer() left this block out: it has the cases of its surroundings.
                # A block that is new since the old store has no case there.
                if not own and any(t for _, t in side.values()) and moved(head, rev, name, a) and moved(head, rev, name, b):
                    own = min((s for s in side if s[0] <= a and b <= s[1]), key=lambda s: s[1] - s[0], default=None)
                if own:
                    hit |= side[own][0]
                    title = title or side[own][1]
            merged.append((a, b, frozenset(hit), title))
        if any(row[3] for row in merged):
            files[name] = outer(merged)
            continue
        files[name] = []
        for row in sorted(merged):
            before = files[name][-1] if files[name] else None
            if before and before[1] == row[0] - 1 and before[2] == row[2]:
                files[name][-1] = (before[0], row[1], row[2], "")
            else:
                files[name].append(row)
    facts = {c: (fresh if c in replaced else old).facts.get(c) for c in cases}
    Store(head, cases, files, facts).save(args.out)
    stale = set(choose(old, old.revision, head).why) - replaced
    print(f"{len(keep)} kept, {len(fresh.cases)} fresh, {len(stale)} still to record again", *sorted(stale), sep="\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    one = sub.add_parser("build")
    one.add_argument("--revision", required=True)
    for name in ("functions", "rust", "out"):
        one.add_argument("--" + name, type=Path, required=True)
    one.add_argument("--browser", type=Path, required=True, nargs="+")
    one.add_argument("--bun", type=Path)
    two = sub.add_parser("select")
    two.add_argument("base")
    two.add_argument("head")
    two.add_argument("--no-tests", action="store_true")
    three = sub.add_parser("refresh")
    three.add_argument("head")
    four = sub.add_parser("merge")
    four.add_argument("head")
    four.add_argument("--fresh", type=Path, required=True)
    four.add_argument("--out", type=Path, required=True)
    for each in (two, three, four):
        each.add_argument("--links", type=Path)
    args = parser.parse_args()
    if args.command == "build":
        build(args)
    elif args.command == "merge":
        merge(args)
    else:
        store = load(args.links)
        base = exact_revision(args.base) if args.command == "select" else store.revision
        choice = choose(store, base, exact_revision(args.head), not getattr(args, "no_tests", False))
        if args.command == "select":
            print(json.dumps(dict(recorded=store.revision, compact=sorted(choice.compact()), tests={k: sorted(v) for k, v in sorted(choice.why.items())},
                                  gaps=choice.gaps), indent=1))
        else:
            print("\n".join(sorted(choice.why)))


if __name__ == "__main__":
    main()
