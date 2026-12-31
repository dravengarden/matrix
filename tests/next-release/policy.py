"""Build a release receipt from positive links. No implicit all-tests route."""

from collections import defaultdict
import json
from pathlib import Path
import re
import sys

from merged import translate
from selection import layouts_for, HERE, LAYOUTS, Plan, changed, git, revision, select

sys.path.insert(0, str(HERE.parent / "related"))
import related
import scope
from picture_links import SCREENS, page_input, shared_kind

NIGHTLY_REASON = "Nightly integration baseline measures interactions across all components and refreshes coverage for every test."
WALK = "real:walk"
# Seconds from the reference round. Other figures below are planning allowances.
PHASE = dict(
    packages=155.93,
    types=4.08,
    bindings=1.08,
    parity=0.22,
    web=21.84,
    adapter=63.80,
    gate=211.84,
    joined=157.64,
    websocket=716.03,
    exchange=7.87,
    rollback=38.15,
    seeds=234.31,
    browser=3116,
    pictures=270.32,
    **{"claude-guards": 344.75, "claude-extended": 969.92, "long-conversation": 221.10},
)
COST = {
    "build:service": 112,
    "nix:workspace": 318.07,  # separate derivation, includes its own build
    "real:queueRows": 144.6,
    "real:mixedHistory": 6.66,
    "real:lostAnswer": 2.83,
    "measure:queue_gap": 221.1,
    "check:types": 4.08,
    "check:bindings": 1.08,
    **PHASE,
}
ALLOWANCE = {
    "build:page": 1,
    "rehearsal": 30,
    "check:harness-types": 0.1,
    "check:selector": 0.1,
    "check:inventory": 0.1,
}


def estimate(name):
    kind, _, case = name.partition(":")
    if kind == "stand":
        case = case.split("@")[0]
    if name == WALK:
        return round(
            26.265 / 60, 3
        ), "offline desktop Chromium, five seeded conversations, excludes fixture build"
    if name in COST:
        return round(COST[name] / 60, 3), "reference phase or proxy"
    if kind == "stand":
        if case.startswith("gap-"):
            return round(
                (int(case.split("-")[-2]) + 15) / 60, 3
            ), "offline duration plus startup allowance"
        if case.startswith("bundle-") or case == "updateInstalled":
            return round(380.35 / 16 / 60, 3), "bundle mean"
        return round(3104.73 / 254 / 60, 3), "ordinary mean across concurrent layouts"
    if kind == "picture":
        return round(270.32 / 148 / 60, 3), "picture mean excluding cold start"
    if kind == "gate":
        return round(211.84 / 920 / 60, 3), "workspace mean excluding rebuild"
    if kind == "native":
        return round(
            (157.64 + 716.03) / 558 / 60, 3
        ), "integration mean excluding rebuild"
    return ALLOWANCE.get(name, 1), "unmeasured allowance"


def reason_for(args, paths, base, head):
    why = (args.reason or "").strip()
    if args.nightly:
        if not args.full or args.repair or base != head or why != NIGHTLY_REASON:
            raise ValueError(
                "nightly requires its fixed reason and one integrated revision"
            )
    elif args.full:
        if args.repair:
            raise ValueError("a repair uses only the changes since its last receipt")
        # Require both a concrete shared input and a statement of universal impact.
        lower = why.casefold()
        subject = any(
            Path(p).name.casefold() in lower for p in paths if len(Path(p).name) > 3
        )
        subject = subject or re.search(
            r"\b(toolchain|compiler|runtime|abi|schema|protocol|lockfile|harness|build system|shared layout|dependency graph|test runner)\b",
            lower,
        )
        scope = re.search(r"\b(all|every|each|entire|whole)\b", lower)
        if (
            not subject
            or not scope
            or why == NIGHTLY_REASON
            or re.search(
                r"\b(to be safe|just in case|unclear|unknown|not sure)\b", lower
            )
        ):
            raise ValueError(
                "--full requires --reason naming the shared change and why it reaches every check"
            )
    elif args.reason is not None:
        raise ValueError("--reason applies only to --full")
    return why


def repair_state(path, base, head):
    if not path:
        return base, base, {}
    prior = json.loads(path.read_text())
    if prior.get("kind") != "release" or prior.get("schema") != 1:
        raise ValueError("a repair requires a release receipt, never nightly evidence")
    last = revision(prior["head"])
    original = revision(prior["release_base"])
    if base not in (original, last) or last != prior["head"]:
        raise ValueError("repair must advance the tested head of this release")
    git("merge-base", "--is-ancestor", last, head)
    if last == head and (
        prior.get("passed") is not False or prior.get("tier") != "related"
    ):
        raise ValueError("same-head runner repair requires a failed selective release")
    previous = prior["results"]
    if not previous or set(previous) != set(prior["checks"]) | set(prior["carried"]):
        raise ValueError("incomplete repair receipt")
    for name, row in previous.items():
        if type(row.get("passed")) is not bool or not re.fullmatch(
            "[a-f0-9]{40}", row["tested_at"]
        ):
            raise ValueError("invalid test receipt for " + name)
        if row["tested_at"] != last:
            git("merge-base", "--is-ancestor", row["tested_at"], last)
    if prior.get("passed") is not (
        all(row["passed"] for row in previous.values()) and not prior.get("open_gaps")
    ):
        raise ValueError("inconsistent previous verdict")
    if "browser" in previous and "cases_passed" in previous["browser"]:
        batch = previous.pop("browser")
        for case in prior["cases"]:
            previous["stand:" + case] = dict(
                passed=case in batch["cases_passed"],
                tested_at=batch["tested_at"],
                receipt=str(path),
            )
    if "pictures" in previous and "screens_passed" in previous["pictures"]:
        batch = previous.pop("pictures")
        green = set(batch["screens_passed"])
        if not green <= SCREENS or batch["passed"] != (green == SCREENS):
            raise ValueError("invalid picture receipt")
        for screen in SCREENS:
            previous["picture:" + screen] = dict(
                passed=screen in green, tested_at=batch["tested_at"], receipt=str(path)
            )
    return last, original, previous


def group(files, links, name):
    minutes, basis = estimate(name)
    return dict(
        files=sorted(files),
        links=sorted(links),
        estimated_minutes=minutes,
        estimate_basis=basis,
    )


def build(args):
    head = revision(args.head)
    base, original, prior = repair_state(args.repair, revision(args.base), head)
    paths = changed(base, head)
    why = reason_for(args, paths, base, head)
    files = defaultdict(set)
    links = defaultdict(set)
    gaps = {}
    targets, stale = {}, []
    legacy = False
    if args.repair:
        previous = json.loads(args.repair.read_text())
        legacy = previous.get("candidate_build") != previous["head"]
        if legacy and not args.plan:
            raise ValueError(
                "legacy receipt has no verified build origin. Plan from the last verified base"
            )
        for key in previous.get("open_gaps", previous.get("unknown", {})):
            gaps[key] = previous["unknown"][key]

    def add(key, path, proof):
        files[key].add(path)
        links[key].add(proof)

    edges = related.load_edges(args.edges, endpoints=(base, head))
    # New named cases are discoverable before the first recording. Runtime
    # still checks the complete inventory, including generated scenario names.
    registrations, _ = related.browser_index(related.source(head, related.HARNESS))
    ledger = "tests/next-release/cases.txt"
    revision_with_cases = head if git("ls-tree", head, "--", ledger) else related.REF
    expected = frozenset(related.source(revision_with_cases, ledger).splitlines()) | frozenset(n for n, *_ in registrations if not n.startswith("@"))
    if args.full:
        inventory = select([], full=True)
        for name in inventory.checks:
            if name != "pictures":
                for path in paths or ["integrated revision " + head]:
                    add(name, path, why)
        for path in paths or ["integrated revision " + head]:
            add("nix:workspace", path, why)
        components = inventory.components
        cases = expected
    else:
        if args.repair and base == head:
            # A fixture or reporting repair leaves the candidate byte-identical.
            previous = json.loads(args.repair.read_text())
            for key, row in prior.items():
                if row["passed"]:
                    continue
                if key not in previous["groups"] or not key.startswith(
                    ("stand:", "group:")
                ):
                    raise ValueError(
                        "same-head repair needs a focused fixture or summary failure: "
                        + key
                    )
                reason = previous["groups"][key]
                files[key].update(reason["files"])
                links[key].update(reason["links"])
                links[key].add("failed fixture or summary in " + str(args.repair))

        for path in paths:
            one = related.select(base, head, edges, paths=[path])
            for key, finding in one.unknown.items():
                if key in gaps and gaps[key] != finding:
                    gaps[key + " at " + head] = finding
                else:
                    gaps[key] = finding
            for key, proofs in one.links.items():
                if key == WALK:
                    continue
                if key in PHASE or key == "rehearsal":
                    raise ValueError("recorded links must name a focused case: " + key)
                for proof in proofs:
                    add(key, path, proof)
        translate(links, files, expected)
        # Generated files carry the source contract's identity only when
        # regeneration is itself checked and the sole source edit is the alias.
        spec = "next/crates/service/contract.tsp"
        if (
            spec in paths
            and "check:bindings" in links
            and "contract:producer:Attachments" in links
        ):
            delta = related.git("diff", "-U0", base, head, "--", spec)
            changed_lines = [
                line[1:].strip()
                for line in delta.splitlines()
                if line.startswith(("+", "-")) and not line.startswith(("+++", "---"))
            ]
            if changed_lines and all(
                re.fullmatch(r"alias Attachments = List<UploadPart, \d+>;", line)
                for line in changed_lines
            ):
                for side in ("producer", "consumer"):
                    target = f"contract:{side}:Attachments"
                    source = f"contract:{side}:unresolved"
                    if source in links and all(
                        re.fullmatch(
                            r"next/crates/service/(contract\.part\d+\.generated\.ts|contract\.generated\.ts|descriptor\.json|src/generated\.rs)",
                            path,
                        )
                        for path in files[source]
                    ):
                        files[target].update(files[source])
                        links[target].update(links.pop(source))
                        links[target].add(
                            "generated from the sole changed alias, verified by check:bindings"
                        )
        for key in list(links):
            if key.startswith("group:WebKit opening probe for "):
                for path in files[key]:
                    add(
                        "stand:legacyNavigate@webkit-phone",
                        path,
                        "WebKit session opening and navigation probe",
                    )
            if key.startswith("gate:") and key.count(":") == 1:
                candidates = [
                    n
                    for n in links
                    if n.startswith("gate:service:") and n.endswith("::" + key[5:])
                ]
                if len(candidates) == 1:
                    files[candidates[0]].update(files[key])
                    links[candidates[0]].update(links.pop(key))
        targets, stale = scope.expand(
            base,
            head,
            paths,
            edges,
            prior,
            links,
            files,
            gaps,
            add,
            previous.get("assignments") if args.repair else None,
        )
        components = tuple(
            c
            for c, k in [
                ("service", "build:service"),
                ("web", "build:page"),
                ("page", "build:page"),
                ("session", "build:session"),
                ("installer", "build:installer"),
            ]
            if k in links
        )
        for key in list(links):
            if key.startswith("bun:") and "#" in key:
                # A separate product edit can already require this file.
                # Retain the edited declaration's provenance without running twice.
                file = key.split("#", 1)[0]
                if file in links:
                    files[file].update(files[key])
                    links[file].update(
                        key + " — " + reason for reason in links.pop(key)
                    )
            if key.startswith("stand:") and "@" in key:
                generic, layout = key.split("@", 1)
                if layout not in LAYOUTS:
                    raise ValueError("invalid recorded layout " + layout)
                if generic in links:
                    files[generic].update(files[key])
                    links[generic].update(links.pop(key))
        cases = frozenset(k[6:].split("@")[0] for k in links if k.startswith("stand:"))
        if cases - expected:
            raise ValueError(
                "unregistered browser label " + str(sorted(cases - expected))
            )
        if cases >= expected:
            raise ValueError(
                "links cover the entire browser inventory. Review the shared input before a full run"
            )
    page = [p for p in paths if page_input(p)]
    picture_reason = (args.pictures_reason or "").strip()
    if args.full:
        for path in page:
            one = related.select(base, head, edges, paths=[path])
            for key, proofs in one.links.items():
                if key.startswith(("picture:", "group:screen mapping for ")):
                    for proof in proofs:
                        add(key, path, proof)
            gaps.update(
                {
                    k: v
                    for k, v in one.unknown.items()
                    if v.startswith("screen mapping for ")
                }
            )
    for path in page:
        if not args.full:
            add("build:page", path, "page assembly input for the release comparison")
            components = tuple(dict.fromkeys((*components, "web", "page")))
    screens = [k for k in links if k.startswith("picture:")]
    if screens and (
        not page
        or any(not files[key].issubset(page) for key in screens)
        or (len(screens) >= len(SCREENS) and not picture_reason)
        or any(k[8:] not in SCREENS for k in screens)
    ):
        raise ValueError(
            "pictures require a changed page and individual baseline screens"
        )
    if picture_reason:
        shared = {path: shared_kind(path) for path in page if shared_kind(path)}
        if not shared or not any(
            re.search(
                r"\b" + re.escape(kind.rstrip("s")) + r"s?\b", picture_reason, re.I
            )
            for kind in shared.values()
        ):
            raise ValueError(
                "all pictures require a matching shared UI input and a written reason"
            )
        for key in screens:
            del links[key]
        for path in page:
            links.pop("group:screen mapping for " + path, None)
        for key, value in list(gaps.items()):
            if (
                value.startswith("screen mapping for ")
                and value.removeprefix("screen mapping for ") in page
            ):
                gaps[key] = "pictures"
        for path in shared:
            add("pictures", path, picture_reason)
    elif any(shared_kind(p) for p in page):
        if not args.plan:
            raise ValueError(
                "shared UI input requires a written --pictures-reason before capture"
            )
    # Some fallback labels describe the same two prerequisite checks.
    # Schedule the checks once, retaining each reason in the plan.
    for key in (
        "group:stand-in inventory + typecheck",
        "group:stand-in fixture declarations + typecheck",
    ):
        for path in tuple(files.get(key, ())):
            if args.repair and base == head:
                continue
            add("check:inventory", path, "fixture registration in " + key)
            add("check:harness-types", path, "fixture declarations in " + key)
    if not args.nightly and (
        WALK not in prior
        or prior[WALK].get("skipped")
        or page
        or any(
            p.startswith("tests/slow-line/") and not p.endswith(".md") for p in paths
        )
        or any(k.startswith(("build:", "contract:")) for k in links)
    ):
        for path in paths or ["candidate " + head]:
            add(
                WALK,
                path,
                "one release walk on the real page and service with a scripted Machine",
            )
    needed = set(components)
    if not args.full:
        if (
            WALK in links
            or any(k.startswith("real:") for k in links)
            or any(k.startswith("group:slow-line") for k in links)
        ):
            needed.update(("service", "page", "web", "session"))
        if any(
            k.startswith(
                (
                    "joined:",
                    "websocket:",
                    "guards:",
                    "gate:service::host:",
                    "gate:service::joined:",
                )
            )
            for k in links
        ):
            needed.add("session")
        if "installer" in needed:
            needed.update(("service", "page", "web", "session"))
        components = tuple(sorted(needed))
    if "pictures" in links:
        prior = {k: v for k, v in prior.items() if not k.startswith("picture:")}
    for key in list(prior):
        if not key.startswith("stand:"):
            continue
        generic = key.split("@")[0]
        if generic in links and generic != key:
            del prior[key]
        elif generic == key and any(key + "@" + layout in links for layout in LAYOUTS):
            value = prior.pop(key)
            for layout in previous.get("assignments", {}).get(generic[6:], layouts_for(generic[6:], LAYOUTS)):
                prior[key + "@" + layout] = value
    carried = {k: v for k, v in prior.items() if k not in links}
    # Keep a passing aggregate only for the portion outside this delta.
    for name, prefix in [
        ("gate", "gate:"),
        ("adapter", "bun:next/"),
        ("web", "bun:web/"),
        ("packages", "build:"),
        ("pictures", "picture:"),
    ]:
        touched = sorted(k for k in links if k.startswith(prefix))
        if touched and name in carried and carried[name]["passed"]:
            carried[name] = dict(
                carried[name],
                except_groups=sorted(
                    set(touched + carried[name].get("except_groups", []))
                ),
            )
    checks = sorted(links, key=lambda n: (not n.startswith(("build:", "packages")), n))
    choices = {k: group(files[k], links[k], k) for k in checks}
    for key, row in choices.items():
        if key in edges.seconds:
            row.update(
                estimated_minutes=max(0.001, round(edges.seconds[key] / 60, 3)),
                estimate_basis="recorded case seconds",
            )
    omitted = sorted(set(PHASE) | {"nix:workspace", "rehearsal", WALK})
    omitted = [k for k in omitted if k not in links]
    receipt = dict(
        reason=why or None,
        pictures_reason=picture_reason or None,
        schema=1,
        kind="nightly" if args.nightly else "release",
        release_base=original,
        base=base,
        head=head,
        paths=paths,
        tier="e" if args.full else "related",
        checks=checks,
        groups=choices,
        unknown=gaps,
        evidence=dict(
            selection="compact both sides",
            unrecorded_head="map insertions between surviving lines to the recorded enclosing block",
            records_loaded=len(edges)
            + sum(len(data["cases"]) for data in edges.stores.values()),
            compact_revisions=sorted(edges.stores),
            compact_endpoints=sorted(set(edges.stores) & {base, head}),
            jsonl_at_endpoints=sum(row["tree"] in (base, head) for row in edges),
            fallback="source-text links only where no matching record exists in that domain",
        ),
        components=components,
        cases=sorted(cases),
        layouts=LAYOUTS if cases else (),
        omitted=dict(
            whole_lanes=omitted,
            browser_cases=sorted(expected - cases),
            unselected_layouts=sorted(
                case + "@" + layout
                for case in cases
                for layout in LAYOUTS
                if layout not in layouts_for(case, LAYOUTS) or (not args.full and layout not in targets[case])
            ),
            screens=[]
            if picture_reason
            else sorted(SCREENS - {k[8:] for k in screens}),
            policy="All other tests lack a recorded link to this delta.",
        ),
        assignments=targets,
        stale=stale,
        stale_count=len(stale),
        legacy_plan_only=legacy,
        carried=carried,
        previous_receipt=str(args.repair) if args.repair else None,
        wait_jobs=args.wait_jobs,
        shards=args.shards,
    )
    return receipt, Plan(
        receipt["tier"],
        tuple(checks),
        cases,
        receipt["layouts"],
        components,
        expected,
        targets,
    )
