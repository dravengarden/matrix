"""Select recorded blocks in both trees, without recording during release."""

from collections import Counter
from functools import lru_cache
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "related-links"))
import links as recorder  # noqa: E402


@lru_cache(maxsize=128)
def ancestor(tree, base):
    return (
        subprocess.run(
            ["git", "merge-base", "--is-ancestor", tree, base],
            stderr=subprocess.DEVNULL,
        ).returncode
        == 0
    )


def choices(edges, base, head, path, retrospective):
    # A later recording must never be used for an earlier release. When both
    # endpoints were recorded, preserve evidence from deleted as well as new code.
    exact = {base, head}.intersection(edges.indexes)
    for tree, store in edges.indexes.items():
        if (
            tree not in exact
            and not retrospective
            and (exact or not ancestor(tree, base))
        ):
            continue
        if path not in store.files and not recorder.pack_input(path):
            continue
        choice = recorder.choose(store, base, head, both=True, paths=[path])
        yield choice


def apply(plan, edges, base, head, path, retrospective):
    """Only replace compressed profile hits. Never drop explicit tests or JSONL evidence."""
    choices_for_file = list(choices(edges, base, head, path, retrospective))
    if not choices_for_file:
        return
    for choice in choices_for_file:
        store = choice.store
        chosen = choice.compact()
        for case in sorted(chosen):
            fact = store.facts.get(case, {})
            if fact.get("seconds", 0) > 0:
                edges.seconds[case] = fact["seconds"]
            roles = ""
            if case.startswith("stand:"):
                roles = (
                    " ["
                    + ", ".join(sorted(store.starts[store.cases.index(case)]))
                    + "]"
                )
            for reason in choice.why[case]:
                plan.add(
                    case, f"recorded {store.revision[:12]} compact {reason}{roles}"
                )
        if path.startswith(("next/gui/", "web/")) and not path.endswith(
            (".test.ts", ".test.tsx")
        ):
            webkit(plan, path, store, choice)
        for location, why in choice.gaps.items():
            plan.unknown.setdefault(
                location, why + " — inspect the enclosing declaration of " + path
            )


def webkit(plan, path, store, choices):
    """Cover each unsampled block with a same-fixture WebKit witness."""
    missing = set()
    for row in choices.rows:
        labels = [store.cases[i] for i in row if store.cases[i].startswith("stand:")]
        if not labels or any("@webkit-" in k and k in plan.links for k in labels):
            continue
        possible = frozenset(k for k in labels if k in plan.links and "@chromium-" in k)
        if possible:
            missing.add(possible)
    while missing:
        scores = Counter(k for row in missing for k in row)
        key = max(
            scores,
            key=lambda k: (
                scores[k],
                k.endswith("-phone"),
                -store.facts.get(k, {}).get("seconds", 0),
                k,
            ),
        )
        other = key.replace("@chromium-", "@webkit-")
        if key.split("@")[0] not in plan.links and other not in plan.links:
            plan.unknown[path + " WebKit " + other] = other
            plan.add(
                other,
                f"unrecorded WebKit counterpart of {key} for {scores[key]} block sets",
            )
        missing = {part for part in missing if key not in part}


def blind_spots(plan, path):
    if recorder.pack_input(path):
        plan.add("build:session", "Pack staging input for the real stand")
        key = path + " uninstrumented Pack"
        if any(
            " opens SESSION_FIXTURE" in proof
            for proofs in plan.links.values()
            for proof in proofs
        ):
            plan.unknown[key] = "all recorded SESSION_FIXTURE readers"
        else:
            plan.gap(key, "session Pack fixture readers")
    if path.endswith(("/off-worker.js", "/push-worker.js", "/sw.js")):
        plan.unknown[path + " service worker"] = (
            "worker installation and offline reopen"
        )
        for name in ("update", "offline"):
            plan.add(
                "stand:" + name,
                "unrecorded service worker — installation and offline reopen",
            )
    if (
        path.startswith(("next/gui/", "web/"))
        and "/fixture/" not in path
        and not path.endswith((".test.ts", ".test.tsx", ".md"))
    ):
        if not any(k.startswith("stand:") for k in plan.links):
            plan.gap(
                path + " WebKit without a browser trace",
                "WebKit opening probe for " + path,
            )
