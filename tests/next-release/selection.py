"""Conservative release selection. Only known leaves can reduce coverage."""
from dataclasses import dataclass
import json
from pathlib import Path
import re
import subprocess

HERE = Path(__file__).resolve().parent
CASES = frozenset((HERE / "cases.txt").read_text().splitlines())
LAYOUTS = ("chromium-desktop", "webkit-phone", "chromium-phone", "webkit-desktop")
PAIRED = frozenset((HERE.parent / "session-choice/paired.txt").read_text().splitlines())


def layouts_for(case, layouts):
    return tuple(l for l in layouts if case not in PAIRED or l in LAYOUTS[:2])


CORE = frozenset("""
legacyPrompt slowReceipt queuedEnd trash finishedDialog offlineTakeBack reload
gap-codex-1-5-reload wholeCard answers signInSteps expired ended
""".split())
# Eligibility is only a ceiling. Both Git trees must prove isolation.
PAGE_CASES = {"next/gui/diagnostics.test.ts": {"observeSessions", "evaluate"}}
SERVICE = {"next/crates/service/src/host/translation/answer.rs"}
# Shared entry points, tools, contracts and paths outside these areas stay E.
GUI = set("""
accounts activity approval approvalRecovery checks checkout checkouts create dashboard
delivery diagnostics dispatch documents explain folders holds library line maintenance
missingWorker names pageLedger pageQueue paid pressed push queue queueLease resend
reviews reviewState reviewSubmit selection selectionProbes service sessionLogin skills
skillDraft startPage takeBack waiting waitingStore wire
""".split())
MANIFESTS = {"next/packs/session/manifest.json", "next/plugins/codex/manifest.json",
             "next/plugins/antigravity/manifest.json"}


def git(*args):
    return subprocess.check_output(["git", *args])


def revision(ref):
    return git("rev-parse", "--verify", "--end-of-options", ref + "^{commit}").decode().strip()


def changed(base, head):
    # Both ends of moves, including moves out of an unknown directory.
    return [p.decode(errors="surrogateescape") for p in
            git("diff", "--no-renames", "--name-only", "-z", base, head, "--").split(b"\0") if p]


def version_only(old, new):
    # Require a single textual version edit. Parsing alone hides duplicate keys.
    pattern = rb'(?m)^  "version": "([0-9]+(?:\.[0-9]+)*)",$'
    a, b = re.findall(pattern, old), re.findall(pattern, new)
    if len(a) != 1 or len(b) != 1 or a == b or re.sub(pattern, b"", old) != re.sub(pattern, b"", new):
        return False
    try:
        return all(json.loads(data)["version"].encode() == version
                   for data, version in [(old, a[0]), (new, b[0])])
    except (ValueError, KeyError, TypeError, AttributeError):
        return False


# Compare both additions and removals, including D. Protect entire ownership
# modules even if the changed line itself only contains a number or a boolean.
SENSITIVE = re.compile(
    rb"claude|anthropic|right|grant|permission|privilege|machine_program|cutover|"
    rb"person_only|person_send|authori[sz]|admi(?:t|ssion)|protected|handover|"
    rb"allow_|access|default|credential|account_hold|policy|vendor|sign[_-]?in", re.I)
OWNERS = re.compile(
    r"claude|anthropic|/account-authority/|/signin/|/provider-plugins/|/machine-floor/|"
    r"/(?:protected|floor|config|account|login|provider|person_send|permissions|defaults|"
    r"rights|generated|policy)(?:/|\.rs$)|/[^/]*_defaults\.rs$", re.I)
PAGE_RISK = re.compile(
    rb"login|sign[_-]?(?:in|out)|auth|role|account|socket|deliver|folder|route|"
    rb"prompt|queue|steer|stop|take[_-]?back|send|outbox|dispatch|ledger", re.I)


def classify(path, eligible):
    if path in MANIFESTS:
        return "b" if path in eligible else "e"
    if OWNERS.search(path):
        return "e"
    if path in PAGE_CASES and path in eligible:
        return "a"
    if path in SERVICE and path in eligible:
        return "c"
    if re.fullmatch(r"next/packs/session/(core|session|identity|index|view)\.ts", path):
        return "d"
    if re.fullmatch(r"next/crates/(ledger|machine-link|machine-wire|session-core|"
                    r"provider-signals|pack-host|transcript|push|service)/(src|tests)/.+\.rs", path):
        return "d"
    match = re.fullmatch(r"next/gui/([A-Za-z]+)(?:\.test)?\.ts", path)
    return "d" if match and match[1] in GUI else "e"


def readers(rev, path):
    """Reverse edges into a possible leaf. Search all JS/TS readers, including
    tests, type imports, aliases retaining the basename and lazy imports.
    Even a non-import mention counts. Unknown GUI loaders also block A.
    """
    globs = ["*." + suffix for suffix in ("ts", "tsx", "js", "jsx", "mts", "mjs", "cts", "cjs")]
    # Include resolution metadata. A reader can use a different spelling via
    # a paths alias, an import map or a package export.
    globs += ["*.json", "*.jsonc", "*.toml"]

    def sources(pattern, scope):
        try:
            found = git("grep", "--threads=2", "-lzE", pattern, rev, "--", *scope)
        except subprocess.CalledProcessError as exc:
            if exc.returncode != 1:
                raise
            return set()
        return {p.decode(errors="surrogateescape").removeprefix(rev + ":")
                for p in found.split(b"\0") if p}

    name = re.escape(Path(path).stem)
    uncertain = r"""(import|require)[[:space:]]*\([[:space:]]*([^'"[:space:]]|$)|import\.meta\.glob"""
    return sources(name, globs) | sources(uncertain, ["next/gui", "next/packs"])


def standalone_decoder(source):
    # Limit C to the reviewed external namespaces and local generic helper.
    # pub(super) controls visibility, and does not import anything.
    if re.search(rb"\b(?:super|crate|self)\s*::|\b(?:mod|include|extern|macro_rules)\b", source):
        return False
    if re.search(rb"\buse\s+(?!(?:anyhow|serde)::)", source):
        return False
    return set(re.findall(rb"(\w+)\s*::", source)) <= {
        b"serde", b"serde_json", b"anyhow", b"std", b"mem", b"str", b"Option", b"again"}


@dataclass(frozen=True)
class Plan:
    tier: str
    checks: tuple
    cases: frozenset
    layouts: tuple
    components: tuple
    inventory: frozenset = CASES
    assignments: dict | None = None


def packages(paths, tier):
    # next/default.nix includes plugins but excludes the page and session
    # Pack. The installer consumes the manifests, page and staged Pack.
    if tier == "e":
        return ("service", "web", "page", "session", "installer", "workers", "isolated-worker", "machine")
    inputs = {"installer"} if tier == "d" else set()
    for path in paths:
        if path.startswith(("web/", "next/gui/")):
            inputs.update(("web", "page"))
        elif path.startswith("next/packs/"):
            inputs.update(("session", "installer"))
        elif path.startswith("next/plugins/"):
            inputs.update(("service", "installer"))
        elif path.startswith("next/crates/session-core/"):
            inputs.update(("service", "session", "installer"))
        else:
            inputs.add("service")
    return tuple(name for name in ("service", "web", "page", "session", "installer") if name in inputs)


def select(paths, eligible=(), full=False):
    classes = {classify(path, eligible) for path in paths}
    actors = {"/".join(path.split("/")[:3]) for path in paths if classify(path, eligible) == "b"}
    tier = next(iter(classes)) if len(classes) == 1 and len(actors) <= 1 and not full else "e"
    cases = set(CORE)
    checks = ["packages", "types", "claude-guards", "adapter", "stop", "browser"]
    if tier in "ade":
        checks += ["web", "parity"]
    if tier in "bde":
        checks += ["exchange"]
    if tier == "b":
        checks += ["stories", "replay"]
        cases.update(["sessionUpdate", "automaticUpdates", "sessionTools", "sessionLogin"])
    if tier in "cde":
        checks += ["bindings", "gate", "joined", "websocket"]
        # Included by the staged joined run.
        checks.remove("stop")
    if tier == "a":
        for path in paths:
            cases.update(PAGE_CASES[path])
    if tier in "cde":
        checks += ["rollback", "long-conversation"]
    if tier in "de":
        checks += ["claude-extended", "seeds", "pictures"]
        cases = CASES
    if tier == "e":
        checks += ["rehearsal"]
    if not CORE <= cases <= CASES:
        raise ValueError(f"invalid case selection {cases - CASES}")
    return Plan(tier, tuple(checks), frozenset(cases), LAYOUTS if tier in "de" else LAYOUTS[:2],
                packages(paths, tier))


def plan_for(base, head, full=False):
    paths = changed(base, head)
    eligible = set()
    for path in paths:
        if full or classify(path, {path}) == "e":
            return paths, select(paths, full=True)
        if not all(git("ls-tree", rev, "--", path).startswith(b"100644 ") for rev in (base, head)):
            return paths, select(paths, full=True)
        diff = git("diff", "--no-ext-diff", "--no-textconv", "--no-color", "-U4", base, head, "--", path)
        edits = b"\n".join(line[1:] for line in diff.splitlines() if line.startswith((b"+", b"-")))
        # Context includes multiline defaults and policy expressions. Manifest
        # equality below already excludes every other byte changing.
        region = edits if path in MANIFESTS else diff
        if b"Binary files " in diff or SENSITIVE.search(region):
            return paths, select(paths, full=True)
        if path not in MANIFESTS | SERVICE | PAGE_CASES.keys():
            continue
        old, new = (git("show", f"{rev}:{path}") for rev in (base, head))
        if path in MANIFESTS:
            if version_only(old, new):
                eligible.add(path)
            continue
        if re.search(rb"\b(import|export|require|include|mod|use)\b", edits):
            return paths, select(paths, full=True)
        if path in SERVICE:
            if all(standalone_decoder(text) for text in (old, new)) and not re.search(
                    rb"::|\b(?:super|crate|self)\b|[!#]", edits):
                eligible.add(path)
        elif not any(SENSITIVE.search(text) or PAGE_RISK.search(text) for text in (old, new)):
            # No direct reader means no transitive path from any D module.
            if all(not readers(rev, path) for rev in (base, head)):
                eligible.add(path)
    return paths, select(paths, eligible, full)
