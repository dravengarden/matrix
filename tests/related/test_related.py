from pathlib import Path
import unittest
from record import ranges
from related import HARNESS, REF, Plan, browser_index, git, route, select, source

BASE = "d9f818d31e7f5c1b4f4d3a117ef42de86a321470"


class Related(unittest.TestCase):
    def test_acceptance(self):
        plan = select(BASE, REF)
        self.assertEqual(
            {t[6:] for t in plan.links if t.startswith("stand:")},
            {
                "returnUnderLong",
                "returnUnderShort",
                "deliveryRecovery",
                "automaticUpdates",
                "lunaTools",
                "tierTools",
                "workArea",
            },
        )
        self.assertTrue(
            {
                "build:service",
                "real:queueRows",
                "real:walk",
                "gate:quiet_record_preserves_notices_and_recovery_text",
                "gate:an_open_conversation_is_sent_as_it_grows",
                "gate:states_and_notices_have_one_order",
            }
            <= plan.links.keys()
        )
        self.assertNotIn("build:page", plan.links)
        self.assertFalse(any(t.startswith("guard:") for t in plan.links))

    def test_service_is_not_in_the_page_fixture(self):
        plan = select(BASE, REF, product_only=True)
        self.assertFalse(any(t.startswith("stand:") for t in plan.links))
        self.assertIn("real:queueRows", plan.links)
        self.assertFalse(
            git(
                "diff",
                "--name-only",
                BASE,
                REF,
                "--",
                "next/gui",
                "web",
                "next/install",
                "next/crates/service/*.ts",
                "next/contract",
            )
        )
        harness = source(REF, HARNESS)
        for token in [
            "createSecureServer(",
            "=> serve(new URL(ask.url",
            'server.listen(0, "127.0.0.1"',
            "await run(context, url, phone)",
            "function page(id: string)",
        ]:
            self.assertIn(token, harness)

    def test_inventory(self):
        names = {n for n, *_ in browser_index(source(REF, HARNESS))[0]}
        for prefix in ["gap", "bundle"]:
            names.remove("@gaps" if prefix == "gap" else "@bundle")
            names.update(
                n
                for n in source(REF, "tests/next-release/cases.txt").splitlines()
                if n.startswith(prefix + "-")
            )
        self.assertEqual(
            names, set(source(REF, "tests/next-release/cases.txt").splitlines())
        )

    def test_helper_and_single_case(self):
        for rev, count in [("2732c3c584", 2), ("d00910ec9d", 5), ("d9f818d31e", 1)]:
            plan = select(rev + "^", rev)
            self.assertEqual(sum(t.startswith("stand:") for t in plan.links), count)
        plan = Plan()
        route(
            plan,
            "next/gui/example.test.ts",
            'test("a", () => {});\ntest("b", () => {});',
            [(2, 1)],
        )
        self.assertEqual(
            set(plan.links), {"real:walk", "bun:next/gui/example.test.ts#b"}
        )

    def test_contract(self):
        plan = Plan()
        route(
            plan,
            "next/crates/service/contract.tsp",
            "model Item { count: Count; }",
            [(1, 1)],
        )
        self.assertTrue(
            {"contract:consumer:Item", "contract:producer:Item", "check:bindings"}
            <= plan.links.keys()
        )

    def test_guard_needs_a_link(self):
        plan = Plan()
        route(
            plan,
            "next/crates/service/src/join/person_send.rs",
            "pub fn person_left() {}",
            [(1, 1)],
        )
        self.assertIn(
            "guard:join::person_send::browser_tests::browser_revocation_blocks_between_polls",
            plan.links,
        )
        self.assertNotIn(
            "guard:person_send::one_send_is_one_turn_and_nothing_queues", plan.links
        )

    def test_group(self):
        plan = Plan()
        route(plan, "unseen/new.kind", "body", [(1, 1)])
        self.assertIn("unseen/new.kind", plan.unknown)
        self.assertIn("group:" + plan.unknown["unseen/new.kind"], plan.links)
        self.assertEqual(len(plan.links), 2)

    def test_recorded_link_replaces_only_matching_fallback(self):
        from related import route_recorded, uncovered

        path = "next/crates/service/src/http.rs"
        source = "fn reply() {\n    run();\n}"
        edge = dict(
            tree=REF,
            input=path,
            case="native:sample",
            first=1,
            last=3,
            proof="synthetic",
        )
        whole = Plan()
        route_recorded(whole, path, source, [(1, 3)], [edge])
        self.assertIn("native:sample", whole.links)
        self.assertIn("real:queueRows", whole.links)
        self.assertIn("build:service", whole.links)
        self.assertFalse(whole.unknown)
        self.assertTrue(
            all(x.startswith("recorded ") for x in whole.links["native:sample"])
        )
        partial = Plan()
        route_recorded(partial, path, source, [(1, 3)], [dict(edge, last=1)])
        inferred = "gate:quiet_record_preserves_notices_and_recovery_text"
        self.assertNotIn(inferred, whole.links)
        self.assertTrue(partial.unknown)
        self.assertTrue(
            all(x.startswith("source-text fallback: ") for x in partial.links[inferred])
        )
        self.assertEqual(
            uncovered(
                [(1, 9)], [dict(edge, first=4, last=6), dict(edge, first=3, last=5)]
            ),
            [(1, 2), (7, 3)],
        )

    def test_js_profile_and_picture_are_independent(self):
        from related import route_recorded

        path = "next/gui/selection.ts"
        edge = dict(
            tree=REF,
            input=path,
            case="stand:wholeCard",
            first=1,
            last=1,
            proof="synthetic",
        )
        for row in [edge, dict(edge, case="picture:desktop-light-approval")]:
            plan = Plan()
            route_recorded(plan, path, "const a = 1", [(1, 1)], [row])
            self.assertIn(row["case"], plan.links)
            self.assertIn("build:page", plan.links)
            self.assertEqual(bool(plan.unknown), row["case"].startswith("picture:"))

    def test_link_shards_and_invalid_data(self):
        import json
        from tempfile import TemporaryDirectory
        from related import load_edges

        row = dict(
            tree=REF,
            input="a.rs",
            case="native:sample",
            first=1,
            last=3,
            proof="synthetic",
        )
        with TemporaryDirectory() as tmp:
            index = Path(tmp)
            with self.assertRaises(ValueError):
                load_edges(index)
            for name in ["one", "two"]:
                (index / (name + ".jsonl")).write_text(json.dumps(row))
            self.assertEqual(load_edges(index), [row, row])
            (index / "broken.jsonl").write_text(json.dumps(dict(row, first=0)))
            with self.assertRaises(ValueError):
                load_edges(index)

    def test_short_fallback_is_not_a_second_execution(self):
        from related import prefer_records

        plan = Plan()
        for case in ("stand:wholeCard", "gate:states_and_notices_have_one_order"):
            plan.add(case, "source-text fallback: example")
        for case in (
            "stand:wholeCard@webkit-phone",
            "gate:service:join::gui_read::states_and_notices_have_one_order",
        ):
            plan.add(case, "recorded example")
        prefer_records(plan)
        self.assertEqual(
            set(plan.links),
            {
                "real:walk",
                "stand:wholeCard@webkit-phone",
                "gate:service:join::gui_read::states_and_notices_have_one_order",
            },
        )

    def test_worker_and_uncovered_webkit_are_named(self):
        import compact

        plan = Plan()
        compact.blind_spots(plan, "next/gui/off-worker.js")
        self.assertIn("stand:update", plan.links)
        self.assertIn("stand:offline", plan.links)
        self.assertTrue(any("service worker" in k for k in plan.unknown))
        page = Plan()
        compact.blind_spots(page, "next/gui/new-module.ts")
        self.assertTrue(any("WebKit" in k for k in page.unknown))
        self.assertNotIn("browser", page.links)

    def test_projection_is_retrospective_only(self):
        from profiles import Profiles
        from related import historical_matches
        from unittest.mock import patch

        edges = Profiles()
        edges.stores[REF] = dict(
            files={"a.rs": [[1, 6, 0]]}, sets=["x1"], cases=["gate:service:one"]
        )
        with patch("related.git", return_value="@@ -1,1 +1,2 @@\n"):
            self.assertFalse(list(edges.matches(BASE, "a.rs", [(1, 3)])))
            rows = list(historical_matches(edges, BASE, "a.rs", [(1, 3)]))
            self.assertEqual([(r["first"], r["last"]) for r in rows], [(2, 3)])
            self.assertIn("historical projection", rows[0]["proof"])

    def test_positive_segments_and_revision(self):
        root = Path.cwd()
        path = "next/crates/service/src/http.rs"
        data = {
            "data": [
                {
                    "files": [
                        dict(
                            filename=str(root / path),
                            segments=[
                                [445, 1, 1, True, True, False],
                                [446, 1, 0, True, True, False],
                                [478, 1, 0, False, False, False],
                            ],
                        )
                    ]
                }
            ]
        }
        self.assertEqual(ranges(data, root), [(path, 445, 445)])
        edge = dict(
            tree=REF,
            input=path,
            first=445,
            last=445,
            case="native:probe",
            proof="test trace",
        )
        plan = select(
            BASE,
            REF,
            [
                edge,
                dict(edge, tree="stale", case="native:stale"),
                dict(edge, first=40, last=40, case="native:other"),
            ],
        )
        self.assertEqual(
            {k for k in plan.links if k.startswith("native:")}, {"native:probe"}
        )


if __name__ == "__main__":
    unittest.main()
