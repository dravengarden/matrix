"""Use complete exposure for repairs, compact representatives for new work."""

from collections import defaultdict
import json
from pathlib import Path
import re

from selection import LAYOUTS, layouts_for
import related

LIMIT = 100
BRANCH = re.compile(
    r"\b(?:if|while)\s*\([^\n)]*\b(?:phone|mobile|desktop|webkit|chromium|engine)\b|\b(?:phone|mobile|desktop)\s*\?|matchMedia\(|userAgent|innerWidth|\.isMobile\b|browserType\(|@media",
    re.I,
)
GEOMETRY = re.compile(
    r"getBoundingClientRect|elementFromPoint|\.boundingBox\(|\.scrollTop\b|\.getClientRects\("
)


def subjects(head):
    rows, functions = related.browser_index(related.source(head, related.HARNESS))
    helpers = {name: body for name, _, _, body in functions}
    for name, _, _, body in rows:
        # The case and its own action helper, excluding general setup.
        yield (
            name,
            body
            + "\n"
            + "\n".join(helpers.get(n, "") for n in sorted(related.names_in(body))),
        )


def family(key):
    return (
        key.split("@")[0]
        if key.startswith("stand:")
        else key.split("#")[0]
        if key.startswith("bun:")
        else key
    )


def expand(
    base, head, paths, edges, prior, links, files, gaps, add, previous_targets=None
):
    stale = set()
    bodies = dict(subjects(head))
    layout_files = set()
    engine_files = set()
    provider = set()
    old = defaultdict(set)
    for key in prior:
        old[family(key)].add(key)
    for path in paths:
        diff = related.git("diff", "--no-renames", "-U0", base, head, "--", path)
        if any(
            re.search(r"\b(provider|codex|claude|antigravity)\b", line, re.I)
            for line in diff.splitlines()
            if line.startswith(("+", "-"))
        ):
            provider.add(path)
        if path != related.HARNESS and (
            path.endswith(".css")
            or any(
                BRANCH.search(line)
                for line in diff.splitlines()
                if line.startswith(("+", "-"))
            )
        ):
            layout_files.add(path)
            if re.search(r"webkit|chromium|userAgent|browserType", diff, re.I):
                engine_files.add(path)
        for choice in related.compact.choices(edges, base, head, path, False):
            for key, reasons in choice.why.items():
                group = family(key)
                if (
                    path != related.HARNESS
                    and key.startswith("stand:")
                    and GEOMETRY.search(bodies.get(group[6:], ""))
                ):
                    add(key, path, "geometry assertion reaches " + min(reasons))
                for earlier in old.get(group, ()):
                    stale.add(earlier)
                    add(earlier, path, "previous coverage intersects " + min(reasons))
        if path == related.HARNESS and prior:
            for rev, offset in ((base, 0), (head, 2)):
                ranges = [
                    (r[offset], r[offset + 1])
                    for r in related.hunks(diff)
                    if r[offset + 1]
                ]
                if ranges:
                    for name in related.browser_edit(
                        related.source(rev, path), ranges, sample=False
                    ):
                        for earlier in old.get("stand:" + name, ()):
                            stale.add(earlier)
                            add(earlier, path, "previous caller of changed fixture")
    for key in list(links):
        for earlier in old.get(family(key), ()):
            if earlier == key or family(key) == key:
                stale.add(earlier)
    if not prior:
        # Preserve every distinct changed block, duration and offline reload
        # path. Never sample edited gap tests or stale assignments.
        rows = {}
        for key in links:
            if (
                key.startswith("stand:gap-")
                and key not in stale
                and not provider.intersection(files[key])
                and not any(p.startswith("tests/") for p in files[key])
                and all(proof.startswith("recorded ") for proof in links[key])
            ):
                name = family(key)
                rows[key] = {
                    (tuple(name.split("-")[-2:]), proof) for proof in links[key]
                }
        todo = set().union(*rows.values())
        while todo:
            key = max(
                rows, key=lambda k: (len(rows[k] & todo), -edges.seconds.get(k, 0), k)
            )
            todo -= rows.pop(key)
        for key in rows:
            del links[key]
    targets = {}
    by_case = defaultdict(list)
    for key in links:
        if key.startswith("stand:"):
            by_case[family(key)].append(key)
    for generic, keys in by_case.items():
        name = generic[6:]
        origins = set.union(*(files[k] for k in keys))
        evidence = set.union(*(links[k] for k in keys))
        layouts = {k.split("@")[1] for k in keys if "@" in k}
        if layouts - set(LAYOUTS):
            raise ValueError("invalid browser layout")
        mandatory = {k.split("@")[1] for k in keys if k in stale and "@" in k}
        if generic in stale:
            mandatory.update((previous_targets or {}).get(name, LAYOUTS))
        body = bodies.get(name, "")
        paired = bool(
            layout_files & origins or BRANCH.search(body) or GEOMETRY.search(body)
        )
        # Prefer observed assignments. An inferred WebKit witness replaces
        # the same viewport when no engine-specific branch is involved.
        chosen = set(mandatory)
        for key in keys:
            if key in gaps.values() and "@webkit-" in key:
                chosen.add(key.split("@")[1])
        if any("WebKit session opening" in proof for proof in evidence):
            chosen.add("webkit-phone")
        if origins & engine_files or re.search(
            r"browserType\(|userAgent|\bengine\s*===|isWebKit", body, re.I
        ):
            chosen.update(("chromium-desktop", "webkit-phone"))
        if not paths and layouts:
            chosen = layouts
            paired = False
        if not chosen or paired:
            for width in ("desktop", "phone") if paired else ("",):
                if any(l.endswith(width) for l in chosen):
                    continue
                options = [l for l in LAYOUTS if l.endswith(width)]
                chosen.add(next((l for l in options if l in layouts), options[0]))
        for k in keys:
            links.pop(k)
        if chosen - set(layouts_for(name, LAYOUTS)):
            chosen = set(layouts_for(name, LAYOUTS))
        targets[name] = sorted(chosen)
        for key in (
            [generic]
            if generic in keys
            else [generic + "@" + l for l in sorted(chosen)]
        ):
            files[key].update(origins)
            links[key].update(evidence)
            links[key].add(
                "repair overlap"
                if mandatory
                else "layout or geometry branch"
                if paired
                else "one representative layout"
            )
        for location, value in list(gaps.items()):
            if value in keys and value not in links and " WebKit " in location:
                # The sampled WebKit check remains explicit if required.
                if not any(l.startswith("webkit") for l in chosen):
                    gaps[location] = "unsampled WebKit branch for " + name
                else:
                    gaps[location] = (
                        generic
                        if generic in links
                        else generic
                        + "@"
                        + next(l for l in sorted(chosen) if l.startswith("webkit"))
                    )
    return targets, sorted(stale)


def width(receipt, args):
    count = receipt["browser_results"]
    why = (args.wide_reason or "").strip()
    blocked = not args.full and count > LIMIT
    if why:
        inputs = {
            Path(p).name for row in receipt["groups"].values() for p in row["files"]
        }
        if not any(len(n) > 3 and n in why for n in inputs) or len(why.split()) < 6:
            raise ValueError(
                "--wide-reason must name a selected input and explain the breadth"
            )
    receipt.update(
        browser_limit=LIMIT,
        wide_reason=why or None,
        needs_wide_reason=blocked and not why,
    )
    if blocked and not why and not args.plan:
        raise ValueError(
            f"{count} browser runs exceed {LIMIT}. Review --plan and supply --wide-reason naming the shared input"
        )


def decisions(receipt, args):
    signed = {}
    if args.sign_off:
        rows = json.loads(args.sign_off.read_text())
        if not isinstance(rows, list):
            raise ValueError("expected a list of gap decisions")
        for row in rows:
            key = row["gap"]
            if (
                key in signed
                or row["head"] != receipt["head"]
                or key not in receipt["unknown"]
                or row["finding"] != receipt["unknown"][key]
                or not re.fullmatch(r"[\w .'-]{2,80}", row["person"].strip())
                or not any(c.isalpha() for c in row["person"])
                or row["person"].strip().casefold()
                in {"unknown", "none", "someone", "nobody", "owner", "reviewer"}
                or len(row["reason"].strip().split()) < 4
            ):
                raise ValueError("invalid or stale gap decision for " + key)
            signed[key] = row
    receipt["signed_off"] = signed
    receipt["gap_checks"] = {}
    for key, finding in receipt["unknown"].items():
        candidates = (finding, "group:" + finding)
        check = next(
            (
                n
                for n in candidates
                if n in receipt["checks"] or n in receipt["carried"]
            ),
            None,
        )
        # Inspecting the mapping cannot prove an unmapped screen.
        receipt["gap_checks"][key] = (
            None if finding.startswith("screen mapping for ") else check
        )
    receipt["open_gaps"] = sorted(set(receipt["unknown"]) - signed.keys())
