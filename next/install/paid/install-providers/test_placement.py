"""Run from the checkout with python3 -B next/install/paid/install-providers/test_placement.py."""
import unittest

from fixture import initial, options
from placement import target


class Placement(unittest.TestCase):
    def setUp(self):
        self.cfg = initial()
        self.args = options("matrix-pi-openai")
        self.machine = self.args["machine"]

    def refused(self, **changes):
        with self.assertRaises(ValueError):
            target(self.cfg, **(self.args | changes))

    def test_exact_machine(self):
        self.assertEqual(target(self.cfg, **self.args), {
            "machine": self.machine, "network": "paid-network", "exit": "paid-exit"})
        self.refused(machine="primary", cwd="/original")
        self.refused(machine="unknown")
        self.refused(generation="")
        self.refused(cwd="/original")
        self.refused(cwd="/projects/../original")
        self.refused(exit_id="")
        self.refused(network=" ")
        self.cfg["machines"][self.machine] = self.cfg["machines"]["primary"]
        self.refused()

    def test_only_the_isolated_deepseek_gateway(self):
        import json
        from pathlib import Path
        from config import gateway_contract
        root = Path.cwd()
        spec = json.loads((root/"plugins/claude-deepseek/provider.json").read_text())
        gateway_contract(root, spec)
        with self.assertRaises(ValueError):
            gateway_contract(root, dict(spec, authentication=json.loads(
                (root/"plugins/claude-code/provider.json").read_text())["authentication"]))
        spec["runtime"]["environment"]["DISABLE_LOGIN_COMMAND"] = "0"
        with self.assertRaises(ValueError):
            gateway_contract(root, spec)

    def test_secondary_even_when_closed(self):
        self.cfg["accounts"] = {"other": dict(self.cfg["account"], admitted=False,
                                               place={"machine": self.machine})}
        self.refused()

    def test_alternate(self):
        self.cfg["account"]["plugin"]["places"] = [{"machine": self.machine}]
        self.refused()

    def test_shared_roles(self):
        for item in (dict(execution=dict(code=self.machine)),
                     dict(execution=dict(worker=self.machine)),
                     dict(memory_home=self.machine),
                     dict(floors={self.machine: dict(anthropic=True)})):
            with self.subTest(item=item):
                self.cfg = initial() | item
                self.refused()


if __name__ == "__main__":
    unittest.main()
