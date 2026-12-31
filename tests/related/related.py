"""Offline planning experiment. No execution, gate or release state."""

import argparse
from collections import defaultdict
from functools import lru_cache
import json
from pathlib import Path
import re
import subprocess
from profiles import Profiles
import compact
from picture_links import add_frames

REF = "0b670d77b66d39459be19946c1ada50d191bc437"
HARNESS = "tests/session-choice/select.mts"
SVC = "next/crates/service/"
GUI = "next/gui/"
QUIET = "quiet_record_preserves_notices_and_recovery_text"
FOLLOW = [
    "states_and_notices_have_one_order",
    "an_open_conversation_is_sent_as_it_grows",
]


def git(*args):
    return subprocess.check_output(["git", *args]).decode(errors="replace")


@lru_cache(maxsize=512)
def source(ref, path):
    return git("show", f"{ref}:{path}")


def hunks(diff):
    for a, b, c, d in re.findall(r"^@@ -(\d+),?(\d*) \+(\d+),?(\d*) @@", diff, re.M):
        yield int(a), int(b or 1), int(c), int(d or 1)


def blocks(text, regex):
    """Named top-level declarations and line intervals (inclusive)."""
    matches = list(re.finditer(regex, text, re.M))
    starts = [text.count("\n", 0, m.start()) + 1 for m in matches] + [
        text.count("\n") + 2
    ]
    for i, match in enumerate(matches):
        yield (
            match[1],
            starts[i],
            starts[i + 1] - 1,
            text[
                match.start() : matches[i + 1].start() if i + 1 < len(matches) else None
            ],
        )


def overlaps(changes, start, end):
    return any(
        count and first <= end and first + count > start for first, count in changes
    )


def names_in(text):
    # Bare call edges only. A field named page or an object property named
    # type is not a call to the stand-in's page() or type() helper.
    return set(re.findall(r"(?<![.\w])([a-zA-Z_]\w*)\s*\(", text))


def callers(changed, helpers, cases):
    active = set(changed)
    while True:
        more = {name for name, body in helpers.items() if names_in(body) & active}
        if more <= active:
            return {case for case, body in cases.items() if names_in(body) & active}
        active.update(more)


@lru_cache(maxsize=32)
def browser_index(text):
    start = text.index("const cases:")
    end = text.index("\n};", start)
    before = text.count("\n", 0, start)
    pattern = (
        r"^  (?:async )?(\w+|\.\.\.Object\.fromEntries\((?:gaps|\(bundle))(?=[:( ]|\.)"
    )
    out = []
    for name, a, b, body in blocks(text[start:end], pattern):
        if name.startswith("..."):
            name = "@gaps" if "gaps" in name else "@bundle"
        out.append((name, a + before, b + before, body))
    helpers = list(
        blocks(text, r"^(?:(?:export )?(?:async )?function |const |class )(\w+)")
    )
    trimmed = []
    for n, a, b, body in helpers:
        if n == "cases":
            continue
        close = re.search(r"^}", body, re.M)
        if close:
            body = body[: close.end()]
            b = a + body.count("\n")
        trimmed.append((n, a, b, body))
    return out, trimmed


def browser_edit(text, changes, sample=True):
    rows, helpers = browser_index(text)
    cases = {n: body for n, _, _, body in rows}
    hit = {n for n, a, b, _ in rows if overlaps(changes, a, b)}
    dep = {n for n, a, b, _ in helpers if overlaps(changes, a, b)}
    fragment = "\n".join(
        line
        for start, count in changes
        for line in text.splitlines()[start - 1 : start - 1 + count]
    )
    flags = set(re.findall(r'offers.has\("([^"]+)"', fragment))
    hit.update(
        n
        for n, body in cases.items()
        if any('"' + flag + '"' in body for flag in flags)
    )
    # Routes are server callbacks, not helpers invoked by every browser.
    reached = callers(dep, {n: v for n, _, _, v in helpers}, cases)
    if sample and len(reached) > 6:
        # Preserve directly edited registrations. Sample fixture callers by
        # interaction, without expanding a generated matrix as one caller.
        chosen = set()
        for pattern in (r"\.reload\(", r"\bphone\s*\?", r"\bif \(phone", r"\.click\(", r"\.tap\(", r"send\("):
            options = [n for n in reached - chosen if not n.startswith("@") and re.search(pattern, cases[n])]
            if options:
                chosen.add(min(options, key=lambda n: (len(cases[n]), n)))
        reached = chosen or {min(reached)}
    return hit | reached


def rust_blocks(text):
    lines = text.splitlines()
    for i, line in enumerate(lines):
        m = re.match(r"^( *)(?:pub(?:\(\w+\))? )?(?:async )?fn (\w+)", line)
        if not m:
            continue
        j = i
        while j and lines[j - 1].strip().startswith("#["):
            j -= 1
        test = re.search(r"#\[(?:tokio::)?test\b", "\n".join(lines[j:i]))
        end = next(
            (
                k + 1
                for k in range(i, len(lines))
                if lines[k].startswith(m[1] + "}") or (k == i and line.endswith("}"))
            ),
            len(lines),
        )
        yield m[2], j + 1, end, "\n".join(lines[i:end]), bool(test)


def bun_cases(text):
    return list(blocks(text, r"""^.*?\btest(?:\.\w+)?\(\s*["'`]([^"'\n`]+)"""))


# Audited edges. The witness is the call, route, assertion or build consumer.
# No commit IDs, outcomes, fault table or class labels are inputs to selection.
def native_edges(path, symbols, plan):
    add = plan.add
    if path == SVC + "src/http.rs" and symbols & {"reply", "readable", "command"}:
        add("gate:" + QUIET, "gui_read.rs:978 calls http::reply with queue_only")
        add(
            "real:queueRows", "measure.mts:411,441 POST history -> http.rs:316 -> reply"
        )
    if path == SVC + "src/join/growing.rs":
        for name in FOLLOW:
            add(
                "gate:" + name,
                "gui_read.rs:689,742 POST follow -> reads.rs:354 -> Growing",
            )
        add(
            "real:queueRows",
            "measure.mts:363 observes /v1/transcript/follow with follow enabled",
        )
    if path == SVC + "src/join/events.rs" and symbols & {
        "follow_limit",
        "more_text",
        "follow",
    }:
        add(
            "gate:text_work_stops_at_a_control_and_at_the_received_prefix",
            "gui_read.rs:840 bounds received text",
        )
    if path.startswith(SVC + "src/join/"):
        # Same fixture inputs as the recorded paced and burst experiment.
        if symbols & {
            "follow_limit",
            "more_text",
            "sent_changes",
            "pending",
            "read_with_replies",
        }:
            add(
                "measure:queue_gap",
                "long fixture exercises received prefix, option lookups and follower reply reads",
            )
    if path == SVC + "src/join/person_send.rs":
        probes = source(REF, SVC + "src/join/person_send/browser_tests.rs")
        for test, first, _, body, is_test in rust_blocks(probes):
            for symbol in sorted(symbols):
                if is_test and f".{symbol}(" in body:
                    add(
                        "guard:join::person_send::browser_tests::" + test,
                        f"browser_tests.rs:{first} calls {symbol}",
                    )
        if "person_left" in symbols:
            for test in source(REF, SVC + "claude-guards.txt").splitlines():
                if test.startswith("join::person_send::browser_tests::browser_"):
                    add(
                        "guard:" + test,
                        "browser_tests.rs:99 binds revocation to person_left",
                    )
    if path.endswith("/join/person_send/browser_tests.rs"):
        add(
            "check:guard-inventory",
            "test-claude-open.sh filters person_send:: and compares names",
        )


class Plan:
    def __init__(self):
        self.links = defaultdict(set)
        self.unknown = {}
        self.add(
            "real:walk",
            "release invariant: real page, HTTP service, Pack and scripted Machine",
        )

    def add(self, case, evidence):
        self.links[case].add(evidence)

    def gap(self, key, group):
        self.unknown[key] = group
        self.add("group:" + group, "missing link: " + key)

    def as_dict(self):
        return dict(
            tests={k: sorted(v) for k, v in sorted(self.links.items())},
            unknown=self.unknown,
        )


@lru_cache(maxsize=1)
def imports():
    # Static module dependency (upper bound). Do not infer browser use from a Bun import.
    result = defaultdict(set)
    for line in git(
        "grep",
        "--threads=1",
        "-nE",
        r"""from ["']\.""",
        REF,
        "--",
        "next/gui/*.test.ts",
        "web/*.test.ts",
        "web/*.test.tsx",
    ).splitlines():
        _, path, num, body = line.split(":", 3)
        m = re.search(r"""from ["'](\.[^"']+)""", body)
        if m and "import type " not in body:
            import posixpath

            src = posixpath.normpath(posixpath.join(posixpath.dirname(path), m[1]))
            result[re.sub(r"\.tsx?$", "", src)].add((path, num))
    return result


def product_page(path, text, changes, plan):
    plan.add("build:page", "adapter.sh: install.ts graph + Vite page")
    plan.add("check:types", "page/adapter compiler inputs")
    for reader, num in imports()[re.sub(r"\.tsx?$", "", path)]:
        plan.add(
            "bun:" + reader,
            f"{reader}:{num} directly imports {path} (module granularity)",
        )
    # Without a per-case trace only fixture routes seen on both sides give evidence.
    lines = text.splitlines()
    body = "\n".join(
        line for a, b in changes for line in lines[max(0, a - 5) : a + b + 3]
    )
    literals = set(re.findall(r"""["'`](/(?:v1|api)/[\w./-]+)["'`]""", body))
    rows, _ = browser_index(source(REF, HARNESS))
    for name, _, _, test in rows:
        for route in literals:
            if route in test:
                plan.add(
                    "stand:" + name,
                    "literal endpoint " + route + " in " + path + " and case",
                )
    if "queue_only" in body or "/v1/transcript/follow" in body:
        plan.add(
            "real:queueRows",
            "measure.mts observes both follow and history through " + path,
        )
    plan.gap(
        path + " JS trace",
        "direct importers of " + path
        if imports()[re.sub(r"\.tsx?$", "", path)]
        else "page build + types for " + path,
    )


def rust_edit(path, text, changes, plan):
    rows = list(rust_blocks(text))
    tests = {n: v for n, _, _, v, t in rows if t}
    hit = {n for n, a, b, _, _ in rows if overlaps(changes, a, b)}
    direct = hit & tests.keys()
    helper = {n: v for n, _, _, v, t in rows if not t}
    affected = direct | callers(hit - tests.keys(), helper, tests)
    for case in affected:
        guards = [
            name
            for name in source(REF, SVC + "claude-guards.txt").splitlines()
            if name.endswith("::" + case)
        ]
        if guards:
            for name in guards:
                plan.add("guard:" + name, path + " changed guard or helper")
            continue
        if path == SVC + "tests/release_contract.rs" and case == "attachment_round_trip":
            plan.add("contract:producer:Attachments", "Rust request and generated TypeScript decoder")
            continue
        if path == SVC + "tests/join/manage.rs" and case.startswith("trash_alone_"):
            plan.add("websocket:service::host:websocket::workers::manage::" + case, "ignored host test with staged session")
            continue
        plan.add(
            ("native:" if "/tests/" in path else "gate:") + case,
            path + " test body or local helper",
        )
    # A test embedded in a production module is not a service edit.
    prod = [
        (i, n)
        for i, n in changes
        if n and not any(t and a <= i and i + n - 1 <= b for _, a, b, _, t in rows)
    ]
    if path.endswith("/join/person_send/browser_tests.rs"):
        native_edges(path, hit, plan)
    if "/tests/" in path or path in (
        SVC + "src/join/gui_read.rs",
        SVC + "src/join/person_send/browser_tests.rs",
    ):
        # join/mod.rs and join/person_send.rs compile these modules only for tests.
        if prod and not affected:
            plan.gap(path + " fixture", "native fixture " + path)
        return
    if not prod:
        return
    plan.add("build:service", "next/default.nix:32-37 Rust workspace input " + path)
    native_edges(path, hit, plan)
    # Narrow fallback even when we have no instrumentation: the test
    # declarations of this module or its fixture, never every service test.
    group = (
        "module tests " + path
        if tests
        else "service compile + local caller probe " + path
    )
    if path == SVC + "src/http.rs" and hit & {"reply", "readable"}:
        group = "HTTP reply + queueRows"
    elif path == SVC + "src/join/growing.rs":
        group = "transcript/follow + queueRows"
    else:
        for n in tests:
            plan.add("gate:" + n, "enclosing inline module " + path)
    for symbol in sorted(hit - tests.keys() or {"module"}):
        plan.gap(path + "::" + symbol + " LLVM trace", group)


def route(plan, path, text, changes):
    if not any(n for _, n in changes):
        return
    if path in (
        "tests/slow-line/README.md",
        "tests/next-release/README.md",
    ):
        return
    if path == HARNESS:
        plan.add(
            "check:harness-types",
            "tests/session-choice/tsconfig.json includes select.mts",
        )
        names = browser_edit(text, changes)
        for name in names:
            plan.add("stand:" + name, "select.mts registration or reachable helper")
        rows, helpers = browser_index(text)
        if not names or any(
            not any(
                a <= first and first + count - 1 <= b for _, a, b, _ in rows + helpers
            )
            for first, count in changes
        ):
            plan.gap(path + " shared fixture", "stand-in inventory + typecheck")
        for n, a, b, _ in helpers:
            if overlaps(changes, a, b) and not callers(
                {n}, {k: v for k, _, _, v in helpers}, {k: v for k, _, _, v in rows}
            ):
                plan.gap(path + "::" + n, "stand-in fixture declarations + typecheck")
    elif path == "tests/session-choice/draft.test.ts":
        plan.add("bun:" + path + "#typing while pictures", "two-reload composer draft fixture")
    elif path == "tests/slow-line/mixed.py":
        plan.add("real:mixedHistory", "private mixed ledger")
    elif path == "tests/slow-line/stand.sh":
        plan.add("real:mixedHistory", "private ledger copy and guest exit")
        plan.add("real:lostAnswer", "check the scripted Machine delivery")
    elif path.startswith("tests/session-choice/"):
        rows, _ = browser_index(source(REF, HARNESS))
        symbols = {
            n
            for n, a, b, _ in blocks(
                text, r"^(?:export )?(?:async )?(?:function|class|const) (\w+)"
            )
            if overlaps(changes, a, b)
        }
        hits = {n for n, _, _, v in rows if names_in(v) & symbols}
        if path.endswith("/gap.mts") and symbols & {"gap", "pending"}:
            hits.add("@gaps")
        for name in hits:
            plan.add("stand:" + name, "fixture export in " + path)
        if not hits:
            plan.gap(path, "fixture consumers " + path)
    elif path == "tests/slow-line/measure.mts":
        selected = set()
        for name, start, end, body in blocks(text, r"^async function (\w+)\("):
            if not overlaps(changes, start, min(end, start + body.split("\n}")[0].count("\n") + 1)):
                continue
            if name in ("lostAnswer", "mixedHistory"):
                selected.add(name)
            elif name in ("queueRows", "watchDelivery"):
                selected.add("queueRows")
            elif name == "releaseActions":
                selected.add("walk")
        for line, count in changes:
            for row in text.splitlines()[line - 1:line - 1 + count]:
                for name in re.findall(r'^(?:} else )?if \(chosen.includes\("(releaseWalk|lostAnswer|mixedHistory|queueRows)"\)',row):
                    selected.add("walk" if name == "releaseWalk" else name)
        for name in selected:
            plan.add("real:" + name, "edited slow-line action")
        if not selected:
            plan.gap(path + " dispatch", "slow-line near cold (dispatch control)")
    elif path.endswith((".test.ts", ".test.tsx")):
        hits = [n for n, a, b, _ in bun_cases(text) if overlaps(changes, a, b)]
        for n in hits:
            plan.add("bun:" + path + "#" + n, "edited declaration")
        if not hits:
            plan.gap(path, "Bun fixture " + path)
    elif (
        path.startswith("next/crates/")
        and path.endswith(".rs")
        and not path.endswith("/generated.rs")
    ):
        rust_edit(path, text, changes, plan)
    elif path.startswith(("next/crates/", "next/contract/")) and path.endswith(
        (".tsp", ".generated.ts", "/generated.rs", "/descriptor.json")
    ):
        plan.add(
            "check:bindings", "next/justfile bindings and generated source comparison"
        )
        plan.add("build:page", "adapter.sh copies generated client decoders")
        plan.add("build:service", "Rust generated types and descriptors")
        fields = set()
        if path.endswith(".tsp"):
            lines = text.splitlines()
            for a, b in changes:
                fields.update(
                    re.findall(
                        r"(?:model|alias|enum|union) (\w+)",
                        "\n".join(lines[a - 1 : a + b - 1]),
                    )
                )
        for field in sorted(fields or {"unresolved"}):
            plan.add(
                "contract:producer:" + field,
                "encode and validate changed messages in Rust",
            )
            plan.add(
                "contract:consumer:" + field,
                "decode same examples with generated TS reader",
            )
        plan.gap(path + " changed fields", "contract round trip " + path)
    elif path == "next/gui/fixture/claudeChain.ts":
        plan.gap(path, "offline chain fixture")
    elif path == "next/gui/fixture/forms.json":
        plan.add(
            "stand:hiddenPermission", "select.mts:57 reads forms.json for hiddenForm"
        )
    elif path.startswith(GUI + "fixture/"):
        plan.gap(path, "direct fixture callers of " + path)
    elif path.startswith((GUI, "web/")) and path.endswith((".ts", ".tsx", ".js")):
        product_page(path, text, changes, plan)
    elif path == "tests/next-release/cases.txt":
        plan.add("check:inventory", "compare cases.txt to select.mts --inventory")
    elif path == "tests/next-release/test_selection.py":
        for n, a, b, _ in blocks(text, r"^    def (test_\w+)"):
            if overlaps(changes, a, b):
                plan.add("selector:" + n, "edited test declaration")
        if not any(t.startswith("selector:") for t in plan.links):
            plan.gap(path, "selector fixture")
    elif path.startswith("tests/next-release/"):
        if path.endswith(("/selection.py", "/release.py", "/browser.py")):
            plan.add(
                "check:selector",
                "test_selection.py imports release, browser and selection",
            )
        else:
            plan.gap(path, "runner dry run " + Path(path).name)
    elif path.startswith("next/tests/claude/"):
        plan.gap(path, "offline guest " + path.split("/")[3])
    elif path in {SVC + "claude-guards.txt", SVC + "claude-extended.txt"}:
        plan.add("check:guard-inventory", "check_guards.py reads the named inventory")
        for a, b in changes:
            for name in text.splitlines()[a - 1 : a + b - 1]:
                plan.add("guard:" + name, "edited expected pass name in " + path)
    elif path.startswith(SVC) and (
        "claude" in path or path.endswith("/check_guards.py")
    ):
        plan.add("check:guard-inventory", "check_guards.py and fake-only script wiring")
        plan.gap(path, "changed guard fixture " + path)
    elif path == "next/install/stable-upload-test.py":
        for n, a, b, _ in blocks(text, r"^    def (test_\w+)"):
            if overlaps(changes, a, b):
                plan.add("installer:" + n, "changed installer test")
        if not any(t.startswith("installer:") for t in plan.links):
            plan.gap(path, "stable upload fixture")
    elif path.startswith("next/install/"):
        plan.gap(path, "installer fixture " + Path(path).name)
    elif path == "flake.nix":
        plan.gap(path, "evaluate changed Nix output and compare source closure")
    elif path in ("next/default.nix", "next/tools/release-package.nix"):
        lines = text.splitlines()
        edits = [
            line.strip()
            for first, n in changes
            for line in lines[first - 1 : first - 1 + n]
            if line.strip() and not line.lstrip().startswith("#")
        ]
        check = (
            "cargoTestFlags ",
            "preCheck ",
            "nativeCheckInputs ",
            "workspaceTests ",
            "checkPhase ",
        )
        if any(line.startswith(check) for line in edits):
            plan.add(
                "nix:workspace",
                "workspaceTests runs cargoCheckHook with these shared test inputs",
            )
        if any(not line.startswith(check) for line in edits):
            plan.add("build:service", "release-package.nix calls next/default.nix")
    else:
        plan.gap(path, "input consumer check " + path)


def load_edges(path=None, *, endpoints=None):
    """A single index or directory of JSONL shards. Never run a recorder."""
    folder = Path(__file__).resolve().parent
    index = path or folder / "links.jsonl"
    result = Profiles()
    if path is None:
        shards = sorted((folder.parent / "related-links/recorded").glob("*.json.gz"))
        if index.exists():
            shards.append(index)
        if not shards:
            return result
    elif index.is_dir():
        shards = sorted([*index.glob("*.jsonl"), *index.glob("*.json.gz")])
    else:
        shards = [index]
    for shard in shards:
        raw = shard.read_bytes()
        compressed = shard.name.endswith(".json.gz")
        if endpoints:
            import candidate
            import gzip
            trees = ({json.loads(gzip.decompress(raw))["revision"]} if compressed else
                     {json.loads(line)["tree"] for line in raw.splitlines()})
            if not candidate.recording(raw, trees, endpoints[1], endpoints[0]):
                if path is not None:
                    raise ValueError("recording is unrelated to the candidate")
                continue
        if compressed:
            result.load(shard, raw)
            continue
        for number, line in enumerate(raw.decode().splitlines(), 1):
            row = json.loads(line)
            if (
                not isinstance(row, dict)
                or not all(
                    isinstance(row.get(k), str) and row[k].strip()
                    for k in ("input", "case", "proof", "tree")
                )
                or not re.fullmatch("[a-f0-9]{40}", row["tree"])
                or type(row.get("first")) is not int
                or type(row.get("last")) is not int
                or not 1 <= row["first"] <= row["last"]
            ):
                raise ValueError(f"invalid link {shard}:{number}")
            result.append(row)
    if not result and not result.stores and (path is not None or not endpoints):
        raise ValueError(f"no recorded links in {index}")
    return result


def uncovered(ranges, records):
    """Leave uncovered fragments of a hunk for the source fallback."""
    remaining = ranges
    for row in records:
        left, right = row["first"], row["last"] + 1
        parts = []
        for first, count in remaining:
            end = first + count
            if left > first:
                parts.append((first, min(left, end) - first))
            if right < end:
                parts.append((max(first, right), end - max(first, right)))
        remaining = parts
        if not remaining:
            break
    return remaining


def route_recorded(plan, path, text, ranges, records):
    """Replace only the inferred edges in the recorded test domain."""
    static = Plan()
    route(static, path, text, ranges)
    observed = set()
    for row in records:
        case = row["case"]
        observed.add(case)
        if row.get("compressed"):
            # Only use the broad set to bound source fallback. The compact
            # recorder below supplies the positive selection for this file.
            continue
        plan.add(
            case,
            f"recorded {row['tree'][:12]} {path}:{row['first']}-{row['last']} {row['proof']}",
        )

    # Native coverage cannot describe a browser or build. JS profiles cannot
    # describe Bun importers. Preserve direct edits and independent contracts.
    native = path.endswith(".rs") and "/tests/" not in path
    page = (
        path.startswith((GUI, "web/"))
        and path.endswith((".ts", ".tsx", ".js"))
        and "/fixture/" not in path
    )
    prefixes = (
        ("native:", "gate:", "guard:", "guards:", "joined:", "websocket:")
        if native
        else ("stand:",)
        if page or path == HARNESS
        else ()
    )
    profiles = [row for row in records if row["case"].startswith(prefixes)]
    bun = [row for row in records if row["case"].startswith("bun:")]
    bun_covered = page and bun and not uncovered(ranges, bun)
    fallback = static
    if profiles:
        fallback = Plan()
        route(fallback, path, text, uncovered(ranges, profiles))
    for key, proofs in static.links.items():
        if key in observed or key == "real:walk":
            continue
        if (
            bun_covered
            and key.startswith("bun:")
            and not path.endswith((".test.ts", ".test.tsx"))
        ):
            continue
        if profiles and key.startswith(prefixes):
            if key not in fallback.links and not any(
                "test body" in proof or "changed guard" in proof for proof in proofs
            ):
                continue
        if key.startswith("group:"):
            continue
        for proof in proofs:
            plan.add(key, "source-text fallback: " + proof)
    for key, group in static.unknown.items():
        if (
            profiles
            and key.endswith((" LLVM trace", " JS trace"))
            and key not in fallback.unknown
        ):
            continue
        plan.gap(key, group)


def historical_matches(edges, rev, path, ranges):
    """Retrospective only. Transfer unchanged lines to the reference index."""
    if REF not in edges.stores or rev == REF or path not in edges.stores[REF]["files"]:
        return
    changes = list(
        hunks(git("diff", "--no-renames", "--no-textconv", "-U0", rev, REF, "--", path))
    )
    projected = []
    for start, count in ranges:
        for line in range(start, start + count):
            delta = 0
            for old, before, _, after in changes:
                if line < old + (not before):
                    break
                if line < old + before:
                    delta = None
                    break
                delta += after - before
            if delta is None:
                continue
            n = line + delta
            if (
                projected
                and projected[-1][1] == delta
                and projected[-1][0] + projected[-1][2] == n
            ):
                projected[-1][2] += 1
            else:
                projected.append([n, delta, 1])
    for first, delta, count in projected:
        for row in edges.matches(REF, path, [(first, count)]):
            a, b = row["first"], row["last"]
            yield dict(
                row,
                first=max(a, first) - delta,
                last=min(b, first + count - 1) - delta,
                tree=rev,
                proof=f"historical projection to {REF[:10]}:{a}-{b} " + row["proof"],
            )


def prefer_records(plan):
    # The opposite tree can name the same check through a source fallback.
    # Do not schedule another copy under the shorter name.
    for key in list(plan.links):
        if key.startswith("stand:") and "@" not in key:
            if any(k.startswith(key + "@") for k in plan.links):
                del plan.links[key]
        elif key.startswith(("native:", "gate:", "guard:")) and key.count(":") == 1:
            short = key.split(":")[1]
            qualified = [
                k
                for k in plan.links
                if k.startswith(("gate:", "joined:", "guards:", "websocket:"))
                and k.endswith("::" + short)
                and any(x.startswith("recorded ") for x in plan.links[k])
            ]
            if len(qualified) == 1:
                del plan.links[key]


def action_links(head, path, diff, plan):
    """Performed witnesses added after the coverage recording."""
    lines = "\n".join(line[1:] for line in diff.splitlines() if line[:1] in "+-" and not line.startswith(("---","+++")))
    if path == "web/src/draftStore.ts" and re.search(r"attachmentsInDatabase|awaitingDatabase|restoreOnce|schedulePersist", lines):
        plan.add("bun:tests/session-choice/draft.test.ts#typing while pictures", "two page loads of draftStore during restore")
    if path == "web/src/SessionList.tsx" and re.search(r"mobileDrawer|clearance|[pP]addingTop|\bpt:", lines):
        if "async listInset(" not in source(head, HARNESS):
            return
        plan.add("stand:listInset@webkit-phone", "open the drawer at scroll zero with system clearance")
    if path == GUI + "install.ts" and re.search(r"#lost|#newSide|#await|#finish", lines):
        if "async firstConnection(" not in source(head, HARNESS):
            return
        plan.add("stand:firstConnection", "first watch fails before the line opens")
    if path == SVC + "src/host/config.rs" and re.search(r"delete_permanently|\btrash:", diff):
        plan.add("websocket:service::host:websocket::workers::manage::trash_alone_never_offers_or_accepts_permanent_deletion",
                 "read projects and try erasure with only trash configured")
    if path == SVC + "src/join/queue_lease.rs" and "expires" in lines:
        plan.add("gate:service:join::queue_lease::only_the_current_page_can_extend_a_live_lease",
                 "renew immediately before, at and after expiry")
    if (path == SVC + "src/http.rs" and re.search(r"readable|queue_only|bounded", lines)
            or path == SVC + "src/join/view.rs" and re.search(r"Visible::|prompt_status|steers|dropped", lines)
            or path == GUI + "line.ts" and re.search(r"queued\b|unclear\b|Delivery unconfirmed|\.moved|inOrder", lines)):
        plan.add("real:mixedHistory", "queue_only history through HTTP, queue partition and visible actions")
    if path in (GUI + "dispatch.ts", GUI + "line.ts", SVC + "src/join/view.rs") and re.search(
        r"lookup|Lookup|promptMatches|settleRefusal|#repeat|#recover", lines
    ):
        plan.add("real:lostAnswer", "journal recovery and receipt lookup after an accepted prompt loses its answer")


def select(
    base, head, edges=(), product_only=False, *, paths=None, retrospective=False
):
    combined = Plan()
    paths = (
        paths
        if paths is not None
        else (
            git("diff", "--name-only", "--no-renames", "-z", base, head, "--")
            .strip("\0")
            .split("\0")
        )
    )
    for path in filter(None, paths):
        plan = Plan()
        if product_only and (
            path.startswith(("tests/", "next/tests/"))
            or "/tests/" in path
            or path.endswith((".test.ts", ".test.tsx"))
        ):
            continue
        diff = git(
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            "-U0",
            base,
            head,
            "--",
            path,
        )
        spans = list(hunks(diff))
        if not spans:
            combined.gap(path, "metadata or binary input " + path)
            add_frames(combined, path, diff)
            continue
        for rev, offset in ((base, 0), (head, 2)):
            ranges = [(h[offset], h[offset + 1]) for h in spans if h[offset + 1]]
            if not ranges:
                continue
            text = source(rev, path)
            if "deleted file mode" in diff and path.endswith((".test.ts", ".test.tsx")):
                plan.gap(path + " removed tests", "review missing assertions " + path)
            else:
                matches = [
                    row
                    for row in edges
                    if row["input"] == path
                    and row["tree"] == rev
                    and overlaps(ranges, row["first"], row["last"])
                ]
                if isinstance(edges, Profiles):
                    matches.extend(edges.matches(rev, path, ranges))
                    if retrospective:
                        matches.extend(historical_matches(edges, rev, path, ranges))
                route_recorded(plan, path, text, ranges, matches)
            if "deleted file mode" in diff:
                plan.gap(path + " removed", "surviving callers of " + path)
        if isinstance(edges, Profiles):
            if path == HARNESS:
                # The recorded harness block includes indirect callers. Use
                # declaration boundaries to keep direct edits and sample helpers.
                for rev, offset in ((base, 0), (head, 2)):
                    ranges = [(h[offset], h[offset+1]) for h in spans if h[offset+1]]
                    if ranges:
                        route(plan, path, source(rev, path), ranges)
            else:
                compact.apply(plan, edges, base, head, path, retrospective)
            compact.blind_spots(plan, path)
        action_links(head, path, git("diff", "-U3", base, head, "--", path) if path.endswith("/host/config.rs") else diff, plan)
        add_frames(plan, path, diff)
        for name, reasons in plan.links.items():
            combined.links[name].update(reasons)
        combined.unknown.update(plan.unknown)
    plan = combined
    for alias, prefix in [("@gaps", "gap-"), ("@bundle", "bundle-")]:
        evidence = plan.links.pop("stand:" + alias, set())
        if evidence:
            for name in source(REF, "tests/next-release/cases.txt").splitlines():
                if name.startswith(prefix):
                    plan.links["stand:" + name].update(evidence)
    prefer_records(plan)
    # Subsumption: a file group already contains these individual tests.
    for key in list(plan.links):
        if key.startswith("bun:") and "#" in key and key.split("#")[0] in plan.links:
            plan.links[key.split("#")[0]].update(plan.links.pop(key))
    return plan


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("base")
    cli.add_argument("head")
    cli.add_argument("--edges", type=Path)
    args = cli.parse_args()
    revs = [
        git("rev-parse", "--verify", "--end-of-options", r + "^{commit}").strip()
        for r in (args.base, args.head)
    ]
    edges = load_edges(args.edges)
    print(json.dumps(select(*revs, edges).as_dict(), indent=2))
