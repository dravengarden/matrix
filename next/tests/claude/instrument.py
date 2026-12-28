"""Only the temporary library test gets the guest setting."""
from pathlib import Path
import sys

root = Path.cwd()
if root != Path(sys.argv[1]).resolve() / "source" or (root.parent / ".git").exists():
    raise SystemExit("requires disposable sources")
tests = root / "tests/claude"
provider = root / "crates/service/src/join/provider.rs"
source = provider.read_text()
pin = 'const BEFORE_CUTOVER: bool = !cfg!(feature = "claude-open");'
if source.count(pin) != 1 or source.count("!BEFORE_CUTOVER") != 2:
    raise SystemExit("review changed launch gates")
source = source.replace(pin, """
#[cfg(test)]
thread_local! {
    static GUEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
fn guest(id: &str) -> bool {
    #[cfg(test)]
    return id == "claude-code" && GUEST.with(std::cell::Cell::get);
    #[cfg(not(test))]
    { let _ = id; false }
}
""")
source = source.replace("!BEFORE_CUTOVER", "guest(id)", 1)
source = source.replace("!BEFORE_CUTOVER", "guest(&reg.provider)")
provider.write_text(source + (tests / "guest.rs").read_text())
with (root / "crates/account-authority/tests/rules.rs").open("a") as file:
    file.write((tests / "import.rs").read_text().replace('"CODEX"', '"../../../host/accounts/codex.json"'))
# Resolve against the pinned service fixture instead of duplicating its
# capability grants, actor replay data or provider manifest.
joined = (root / "crates/service/tests/joined.rs").read_text()
catalog = joined[joined.index("async fn catalog_for("):joined.index("async fn post(")]
catalog = catalog.replace('"join/replay.jsonl"', '"../../tests/join/replay.jsonl"')
with provider.open("a") as file:
    file.write((tests / "intake.rs").read_text().replace("// CATALOG", catalog))
