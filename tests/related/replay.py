"""Retrospective selection with a frozen release-16 inventory and cost model."""

from collections import defaultdict
import json
from pathlib import Path
import re
import sys
from picture_links import SCREENS, drawing
from related import REF, git, load_edges, select

# Separate scoring data. Never read by the selector. Alternatives are individual
# assertions, not suite names. A Bun file import selects its declarations.
FAULTS = [
    ("queue gap", "5b3a4aafe2 72f867c744", "measure:queue_gap"),
    ("offline Take back", "0349ea3610", "stand:offlineTakeBack"),
    ("reviewer on card", "0e8aa778b0", "stand:wholeCard"),
    ("definite refusal", "eb5051cbe1", "native:rv_selection_gate"),
    ("idle acknowledgement", "0e8aa778b0", "queue.test.ts#idle model acknowledgement"),
    ("early warning", "0e8aa778b0", "queue.test.ts#a watch ahead"),
    ("verdict after prose", "87ef03f18f", "stand:inspectorResult"),
    (
        "competing verdict",
        "3dbe68be79",
        "selectionProbes.test.ts#Inspector retains plain text for competing",
    ),
    (
        "fenced verdict",
        "3fef83f4b4",
        "selectionProbes.test.ts#Inspector retains plain text for inlineFence",
    ),
    ("own sender takeover", "7ec68e69e6", "takeBack.test.ts#a reconnect joins"),
    ("first-tab withdrawal", "7ec68e69e6", "stand:takeBackAfterHandoff"),
    ("frozen sender", "53689de0f1", "dispatch.test.ts#a frozen lock holder"),
    ("reload before writes", "f20cdfb3da", "stand:lateLedgerFile"),
    ("editable approval", "f20cdfb3da", "stand:lateApproval"),
    ("notice order", "032ff1fd2d", "link.test.ts#a joined notice already knows"),
    ("stale deletion lookup", "032ff1fd2d", "rows.test.ts#a deletion lookup"),
    (
        "reserved starts",
        "5d82b8b12a",
        "native:agent_child_cannot_spend_a_persons_last_five_starts",
    ),
    (
        "dead worker",
        "6448748ef1",
        "native:one_resume_ends_a_dead_worker_and_sends_what_waits_once",
    ),
    ("offer lookup", "ff13a3ad51", "stand:offersLate"),
    ("prior service loop", "8a55228ad4", "stand:wayBack"),
    ("sign-out push", "c056f863c6 be0142a834", "stand:rvLateIdentity"),
    ("late creation", "007671769a", "stand:createLateAlone"),
    (
        "database never opens",
        "f3e0e12559",
        "dispatch.test.ts#a database that never opens",
    ),
]


class Costs:
    def __init__(self, logs):
        self.mins = {}
        self.bun = defaultdict(dict)
        self.kinds = {}
        for lane, root in [("adapter", "next/"), ("web", "web/")]:
            path = ""
            for line in (logs / (lane + ".log")).read_text().splitlines():
                if line.endswith((".ts:", ".tsx:")):
                    path = root + line[:-1]
                m = re.match(r"^\(pass\) (.+?) \[([\d.]+)ms\]", line)
                if m:
                    self.bun[path][m[1]] = float(m[2]) / 1000
        for lane, count in [("joined", 231), ("websocket", 327), ("claude-guards", 43)]:
            sec = json.loads((logs / (lane + ".json")).read_text())["seconds"] / count
            for name in re.findall(
                r"^test (\S+) \.\.\. ok$", (logs / (lane + ".log")).read_text(), re.M
            ):
                self.mins[name.split("::")[-1]] = sec
                self.kinds[name.split("::")[-1]] = name
        for cost, name in re.findall(
            r"PASS \[ *([\d.]+)s\] \(.*?\) \S+ (\S+)", (logs / "gate.log").read_text()
        ):
            self.mins[name.split("::")[-1]] = float(cost)
            self.kinds[name.split("::")[-1]] = name
        self.browsers = set()
        self.gaps = defaultdict(list)
        for file in logs.glob("*/result.json"):
            for label in json.loads(file.read_text())["labels"]:
                self.browsers.add(label.split()[1])
                if " gap-" in label:
                    self.gaps[label.split()[1]].append(
                        json.loads(file.read_text())["seconds"]
                    )

    def cost(self, tests, durations):
        seconds = 0
        missing = []
        waits = []
        for test in tests:
            kind, _, name = test.partition(":")
            if test in durations:
                seconds += durations[test]
            elif kind == "stand" and name in self.gaps:
                waits.extend(self.gaps[name])
            elif kind == "stand" and name in self.browsers:
                seconds += (
                    380.35 / 16
                    if name.startswith(("bundle-", "updateInstalled"))
                    else 3104.73 / 254
                )
            elif (
                kind in ("native", "gate", "guard")
                and name.split("::")[-1] in self.mins
            ):
                seconds += self.mins[name.split("::")[-1]]
            elif kind == "bun":
                file, _, prefix = name.partition("#")
                if prefix and "bun:" + file in tests:
                    continue
                times = [n for t, n in self.bun[file].items() if t.startswith(prefix)]
                if times:
                    seconds += sum(times)
                else:
                    missing.append(test)
            elif kind == "picture":
                seconds += 270.32 / 148
            elif test == "real:walk":
                seconds += 26.265
            elif test == "build:service":
                seconds += 112  # R16 cargoBuildHook only
            elif test == "nix:workspace":
                seconds += 112 + 166 + 40.07
            elif test in (
                "check:types",
                "check:bindings",
                "measure:queue_gap",
                "real:queueRows",
            ):
                seconds += {
                    "check:types": 4.08,
                    "check:bindings": 1.08,
                    "measure:queue_gap": 221.10,
                    "real:queueRows": 36.15 * 4,
                }[test]
            else:
                missing.append(test)
        if waits:
            seconds += max(max(waits), sum(waits) / 8)
        return dict(minutes=round(seconds / 60, 3), unpriced=missing)

    def selected(self, tests, witness):
        if "#" not in witness:
            kind, case = witness.split(":")
            known = (
                case in self.browsers
                if kind == "stand"
                else case in self.kinds or kind == "measure"
            )
            return known and (
                witness in tests
                or any(
                    t.startswith(witness + "@")
                    if kind == "stand"
                    else kind in ("gate", "native", "guard")
                    and t.startswith(("gate:", "guards:", "websocket:", "joined:"))
                    and t.endswith("::" + case)
                    for t in tests
                )
            )
        file, prefix = witness.split("#")
        path = "next/gui/" + file
        return any(t.startswith(prefix) for t in self.bun[path]) and any(
            t == "bun:" + path or t.startswith("bun:" + path + "#" + prefix)
            for t in tests
        )


def run(logs, out, index=None):
    edges = load_edges(index)
    model = Costs(logs)
    out.mkdir(exist_ok=True)
    (out / "picture-links.json").write_text(
        json.dumps({label: drawing(label) for label in sorted(SCREENS)}, indent=2)
        + "\n"
    )
    picture_rows = []
    cache = {}

    def replay(head, base=None, product=False):
        rev = git("rev-parse", head).strip()
        if not base:
            base = git("rev-parse", rev + "^1").strip()
        if (base, rev, product) not in cache:
            info = select(
                base, rev, edges, product_only=product, retrospective=True
            ).as_dict()
            info.update(
                model.cost(info["tests"], edges.seconds),
                base=base,
                head=rev,
                product_only=product,
            )
            cache[base, rev, product] = info
        return cache[base, rev, product]

    sample = replay(REF, git("rev-parse", "d9f818d31e").strip())
    (out / "example.json").write_text(json.dumps(sample, indent=2) + "\n")
    table = [
        "# Last 60 commits against first parent",
        "",
        "All rows include the real walk. B counts stand-in case names, with each explicitly recorded layout counted separately. R counts Rust tests. J counts JS files or filtered declarations. U counts named missing links. Minutes cover priced tests only. See plans.json for each selection, reason and unpriced item.",
        "",
        "P counts individual baseline pairs. P? counts unresolved or absent screen mappings. Estimates include a mean of 270.32/148 seconds per selected pair, excluding setup. No images were captured in the replay.",
        "",
        "|Commit|Subject|B|R|J|P|P?|Other selections|U|Min + unknown|",
        "|---|---|---:|---:|---:|---:|---:|---|---:|---:|",
    ]
    for row in git("log", "-60", "--format=%H %s", REF).splitlines():
        rev, title = row.split(" ", 1)
        info = replay(rev)
        labels = info["tests"]
        b, r, j = [
            sum(t.startswith(k) for t in labels)
            for k in (
                "stand:",
                ("gate:", "native:", "joined:", "websocket:", "guards:"),
                "bun:",
            )
        ]
        pictures = sum(k.startswith("picture:") for k in labels)
        picture_rows.append(
            dict(
                head=rev,
                pairs={k[8:]: v for k, v in labels.items() if k.startswith("picture:")},
                gaps={
                    k: v
                    for k, v in info["unknown"].items()
                    if v.startswith("screen mapping for ")
                },
            )
        )
        unmapped = sum(k.startswith("group:screen mapping for ") for k in labels)
        other = ", ".join(
            k
            for k in labels
            if not k.startswith(
                (
                    "gate:",
                    "native:",
                    "joined:",
                    "websocket:",
                    "guards:",
                    "stand:",
                    "picture:",
                    "bun:",
                    "group:",
                    "real:walk",
                    "guard:",
                    "selector:",
                    "contract:",
                )
            )
        )
        for kind in ["guard", "selector", "contract"]:
            n = sum(k.startswith(kind + ":") for k in labels)
            if n:
                other += f" {kind}×{n}"
        title = title.replace("|", "/").replace("\n", " ")
        cost = f"{info['minutes']:.3f} + ?" if info["minutes"] else "untimed"
        table.append(
            f"|{rev[:10]}|{title}|{b}|{r}|{j}|{pictures}|{unmapped}|{other or '—'}|{len(info['unknown'])}|{cost}|"
        )
    (out / "pictures-60.json").write_text(json.dumps(picture_rows, indent=2) + "\n")
    (out / "60.md").write_text("\n".join(table) + "\n")
    faults = [
        "# Historical witnesses",
        "",
        "A hit means the plan schedules this assertion on the reference inventory. It does not establish detection on an older revision. Each revision scored separately.",
        "",
        "|#|Fault|Witness|Selected at|Missed at|Missed excluding test files|",
        "|---|---|---|---|---|---|",
    ]
    for i, (title, revs, w) in enumerate(FAULTS, 1):
        hits, misses = [], []
        for rev in revs.split():
            (hits if model.selected(replay(rev)["tests"], w) else misses).append(rev)
        blind = [
            r
            for r in revs.split()
            if not model.selected(replay(r, product=True)["tests"], w)
        ]
        faults.append(
            f"|{i}|{title}|`{w}`|{' '.join(hits) or '—'}|{' '.join(misses) or '—'}|{' '.join(blind) or '—'}|"
        )
    (out / "faults.md").write_text("\n".join(faults) + "\n")
    (out / "plans.json").write_text(json.dumps(list(cache.values()), indent=2) + "\n")


if __name__ == "__main__":
    run(*map(Path, sys.argv[1:]))
