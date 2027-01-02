"""Each case runs the real check in a tiny throwaway repository. No builds."""
from pathlib import Path
import subprocess
import tempfile
import unittest

CHECK = Path(__file__).with_name("check-isolation").resolve()


class Isolation(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir="target")
        self.addCleanup(tmp.cleanup)
        self.repo = Path(tmp.name).resolve()
        self.root = self.repo / "next"
        subprocess.run(["git", "init", "-q"], cwd=self.repo, check=True)
        self.package("next", "demo")
        self.put("next/local.rs", "")
        self.put("next/local.ts", "")

    def put(self, path, text):
        file = self.repo / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text)

    def package(self, folder, name, extra=""):
        self.put(folder + "/Cargo.toml", f'''[workspace]
[package]
name = "{name}"
version = "0.1.0"
edition = "2024"
{extra}
''')
        self.put(folder + "/src/lib.rs", "")

    def verify(self, reason=None):
        subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=self.root, check=True,
                       capture_output=True)
        run = subprocess.run([CHECK], cwd=self.root, capture_output=True, text=True)
        if reason is None:
            self.assertEqual(run.returncode, 0, run.stderr)
        else:
            self.assertNotEqual(run.returncode, 0)
            self.assertIn(reason, run.stderr)

    def test_local(self):
        self.put("Cargo.toml", '[workspace]\nexclude = ["next"]')
        self.put("next/src/lib.rs", '#[path = "../local.rs"] mod local;')
        self.put("next/test.ts", 'export * from "./local.ts"')
        (self.root / "link").symlink_to("local.rs")
        self.verify()

    def test_a_skill_has_one_text(self):
        self.put("src/cowboy_skills_catalog/review/SKILL.md", "text")
        self.verify("different text")
        self.put("next/crates/service-core/src/join/skills/review.md", "text")
        self.verify()

    def test_a_package_inside_names_its_own_imports(self):
        self.put("next/package.json", '{"dependencies":{"outer":"1"}}')
        self.put("next/part/package.json", '{"dependencies":{"inner":"1"}}')
        self.put("next/part/deep/a.ts", 'import "inner/x"')
        self.verify()
        self.put("next/part/deep/a.ts", 'import "outer"')
        self.verify("undeclared import")
        self.put("next/part/deep/a.ts", "")
        self.put("next/local.ts", 'import "inner"')
        self.verify("undeclared import")

    def test_external_dependency(self):
        self.package("old", "outside")
        self.package("next", "demo", '[dependencies]\noutside = {path="../old"}')
        self.verify("outside package")

    def test_shared_configuration(self):
        use = '[dependencies]\nmatrix-config = {path="../%s"}'
        self.package("components/config", "matrix-config")
        self.package("next", "demo", use % "components/config")
        self.verify()
        self.package("components/other", "matrix-config")
        self.package("next", "demo", use % "components/other")
        self.verify("outside package")
        self.package("components/other", "outside")
        self.package("components/config", "matrix-config",
                     '[dependencies]\noutside = {path="../other"}')
        self.package("next", "demo", use % "components/config")
        self.verify("outside package")

    def test_reserved_names(self):
        for name in ("cowboy", "cowboy-test", "matrix-test"):
            with self.subTest(name=name):
                self.package("next", name)
                self.verify("reserved package")

    def test_links(self):
        for path, target in [("next/link", "../outside"), ("link", "next/local.ts")]:
            with self.subTest(path=path):
                link = self.repo / path
                link.symlink_to(target)
                self.verify("symlink:")
                link.unlink()

    def test_crossing(self):
        for path, data, reason in [
            ("next/src/a.rs", '#[path = "../../x.rs"] mod x;', "crossing source"),
            ("next/src/a.rs", 'include!("../../x.rs");', "crossing source"),
            ("next/src/a.rs", 'include_str!(r#"../../x"#);', "crossing source"),
            ("next/src/a.rs", 'include_bytes!("../../x");', "crossing source"),
            ("next/src/a.rs", 'include!(concat!("..","/x"));', "computed include"),
            ("next/a.ts", 'import "../x";', "crossing source"),
            ("next/a.ts", 'import type {X} from "../x";', "crossing source"),
            ("next/a.ts", 'export * from "../x";', "crossing source"),
            ("next/a.ts", 'await import("../x");', "crossing source"),
            ("next/a.ts", 'require("../x");', "crossing source"),
            ("next/a.ts", 'import "outer";', "undeclared import"),
            ("next/a.ts", 'import(path);', "computed import"),
            ("a.ts", 'import "actor-contract";', "reverse import"),
            ("next/a.ts", 'import "matrix-test";', "reserved import"),
            ("next/package.json", '{"dependencies":{"x":"file:../old"}}', "outside dependency"),
            ("next/tsconfig.json", '{"extends":"../tsconfig.json"}', "outside dependency"),
            ("Cargo.toml", '[dependencies]\nx = { path = "next" }', "reverse build"),
            ("package.json", '{"workspaces":["next/*"]}', "reverse build"),
            ("src/a.rs", 'include!("../next/local.rs");', "crossing source"),
            ("a.ts", 'export * from "./next/local.ts";', "crossing source"),
            ("build.rs", 'println!("cargo:rerun-if-changed=next/local.rs");', "reverse build"),
            ("justfile", 'build:\n    cd next && cargo build', "reverse build"),
            ("flake.nix", 'src = ./next;', "reverse build"),
        ]:
            with self.subTest(data=data):
                self.put(path, data)
                try:
                    self.verify(reason)
                finally:
                    (self.repo / path).unlink()


if __name__ == "__main__":
    Path("target").mkdir(exist_ok=True)
    unittest.main()
