"""Conservative release selection. Only known leaves can reduce coverage."""
from dataclasses import dataclass
import json
from pathlib import Path
import re
import subprocess

HERE = Path(__file__).resolve().parent
CASES = frozenset((HERE / "cases.txt").read_text().splitlines())
LAYOUTS = ("chromium-desktop", "webkit-phone", "chromium-phone", "webkit-desktop")
CORE = frozenset("""
legacyPrompt slowReceipt queuedEnd trash finishedDialog offlineTakeBack reload
gap-codex-1-5-reload wholeCard answers signInSteps expired ended
""".split())
# Each entry lists files, then cases. Keep shared stores, transport, auth,
# delivery, CSS, build inputs and unclassified files out of this table.
LEAVES = {
    "folders": "folders legacyFolder legacyTrashFolder oneFolder emptyFolders empties settings legacyCreate",
    "selection selectionProbes reviewState reviews explain":
        "inspectorResult calls callsReload combinedTasks reviews explain checks changes repository",
    "checks checkouts checkout": "checks checkout reviews pulls repository changes workArea",
    "documents": "workArea livePages presentedEnglish presentedBilingual links linkKinds",
    "skills skillDraft library": "sessionTools sessionToolsOpening settings workArea slash",
    "activity": "liveActivity combinedTasks queuedEnd workArea callsReload",
    "names": "rename legacyList legacyNavigate legacyInfo info",
    "diagnostics maintenance": "observeSessions maintain evaluate fleetRelease endAll settings",
}
PAGE = {
    "SessionFolderUi": "folders", "FolderDefaultsSheet": "folders",
    "FolderDefaultsEditor": "folders", "FolderCreationDefaults": "folders",
    "ReviewDirectoryPicker": "reviews", "ReviewDirectorySetting": "reviews",
}
SERVICE = {"activity", "documents", "folder_defaults", "folders", "search"}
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


def classify(path, versions):
    if path in MANIFESTS:
        return "b" if path in versions else "d"
    if path == "next/packs/session/view.ts":
        return "b"
    if re.fullmatch(r"next/packs/session/(core|session|identity|index)\.ts", path):
        return "d"
    if re.fullmatch(r"next/crates/(account-authority|ledger|signin|machine-link|machine-wire|"
                    r"machine-floor|session-core|provider-plugins|provider-signals|pack-host|"
                    r"transcript|push|service)/(src|tests)/.+\.rs", path):
        if path in {f"next/crates/service/src/join/{name}.rs" for name in SERVICE}:
            return "c"
        return "d"
    if re.fullmatch(r"next/gui/[A-Za-z]+(?:\.test)?\.ts", path):
        leaf = path.split("/")[-1].split(".")[0]
    elif path in {f"web/src/{name}.tsx" for name in PAGE}:
        leaf = PAGE[Path(path).stem]
    else:
        return "e"
    for names in LEAVES:
        if leaf in names.split():
            return "a"
    return "d" if leaf in {
        "reviewSubmit", "dashboard", "dispatch", "line", "delivery", "waiting", "waitingStore", "pageQueue", "queue", "resend",
        "startPage", "sessionLogin", "accounts", "push", "create",
        "approvalRecovery", "missingWorker", "paid", "service", "wire", "claudeResend",
        "pageLedger", "pressed", "holds", "takeBack", "queueLease", "approval",
    } else "e"


@dataclass(frozen=True)
class Plan:
    tier: str
    checks: tuple
    cases: frozenset
    layouts: tuple
    components: tuple


def packages(paths, tier):
    # next/default.nix includes plugins but excludes the page and session
    # Pack. The installer consumes the manifests, page and staged Pack.
    if tier == "e":
        return ("service", "web", "page", "session", "installer", "workers", "isolated-worker", "machine")
    inputs = set()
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


def select(paths, versions=(), full=False):
    classes = {classify(path, versions) for path in paths}
    actors = {"/".join(path.split("/")[:3]) for path in paths if classify(path, versions) == "b"}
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
            name = Path(path).name.split(".")[0]
            for group, extra in LEAVES.items():
                if PAGE.get(name, name) in group.split():
                    cases.update(extra.split())
                    if "reviews" in extra.split():
                        cases.update(c for c in CASES if c.startswith("review"))
    if tier in "de":
        checks += ["rollback", "seeds", "pictures", "long-conversation"]
        cases = CASES
    if tier == "e":
        checks += ["rehearsal"]
    if not CORE <= cases <= CASES:
        raise ValueError(f"invalid case selection {cases - CASES}")
    return Plan(tier, tuple(checks), frozenset(cases), LAYOUTS if tier in "de" else LAYOUTS[:2],
                packages(paths, tier))


def plan_for(base, head, full=False):
    paths = changed(base, head)
    versions = set()
    for path in set(paths) & MANIFESTS:
        if all(git("ls-tree", rev, "--", path).startswith(b"100644 ") for rev in (base, head)):
            if version_only(*(git("show", f"{rev}:{path}") for rev in (base, head))):
                versions.add(path)
    if full or any(classify(p, versions) == "e" for p in paths):
        return paths, select(paths, versions, True)
    # A leaf gaining a new dependency or changing type needs fresh review.
    for path in paths:
        if not all(git("ls-tree", rev, "--", path).startswith(b"100644 ") for rev in (base, head)):
            full = True
        if classify(path, versions) == "d":
            continue
        diff = git("diff", "--no-ext-diff", "--no-textconv", "-U0", base, head, "--", path)
        if b"Binary files " in diff or re.search(
            rb"(?im)^[+-].*(claude|anthropic|\b(import|require|include|mod|use|requested_rights)\b)", diff
        ):
            full = True
    return paths, select(paths, versions, full)
