"""Exercise the real generators without changing a tracked file."""
from pathlib import Path
import os
import shutil
import tempfile

from stability import snapshot


def probe():
    root = Path.cwd()
    Path("target").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir="target") as tmp:
        work = Path(tmp).resolve()
        shutil.copytree("contract", work / "contract")
        (work / "node_modules").symlink_to(root / "node_modules")
        (work / "src").mkdir()
        (work / "Cargo.toml").write_text(
            '[workspace]\n[package]\nname="probe"\nversion="1.0.0"\nedition="2024"\n')
        (work / "Cargo.lock").write_text('version = 4\n[[package]]\nname = "probe"\nversion = "1.0.0"\n')
        try:
            os.chdir(work)
            library = Path("src/lib.rs")
            library.write_text("mod inner { pub fn value() -> u32 { 1 } } pub use inner::value;")
            before = snapshot()
            library.write_text("mod inner { pub fn value() -> u32 { 2 } } pub use inner::value;")
            if snapshot() != before:
                raise SystemExit("private implementation changed the public list")
            library.write_text("mod inner { pub fn value() -> u64 { 2 } } pub use inner::value;")
            after = snapshot()
            if "pub fn probe::value() -> u64" not in after or after == before:
                raise SystemExit("missed a re-exported signature change")
            contract = Path("contract/contract.tsp")
            contract.write_text(contract.read_text().replace("NonBlankText<512>", "NonBlankText<511>"))
            if snapshot() == after:
                raise SystemExit("missed a wire limit change")
        finally:
            os.chdir(root)


if __name__ == "__main__":
    probe()
