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
