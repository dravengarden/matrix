"""Use both pinned packages in the guest test fixture. Leave service sources intact."""
from pathlib import Path

assert Path(".guest-copy").is_file()
path = Path("crates/service/tests/join/websocket.rs")
text = path.read_text()
for old, new in [
    ("auth.close().unwrap();", 'auth.hold("fixture", "guest hold").unwrap(); auth.close().unwrap();'),
    ("native::package(root)?", "native::named(root, provider)?"),
    ('let digest = if provider == "codex"', 'let digest = if matches!(provider, "codex" | "antigravity")'),
    ('prepare_for(&std::env::current_dir()?, &provider)?;',
     'setup_account(&std::env::current_dir()?, &provider, provider == "codex")?;'),
]:
    assert text.count(old) == 1, old
    text = text.replace(old, new)
path.write_text(text)
# The account API releases holds. Seed one through the authority with
# exclusive access to the disposable guest's ledger while the host is down.
with path.open("a") as out:
    out.write("""
#[test]
#[ignore = "disposable guest only"]
fn guest_hold() -> Result<()> {
    ensure!(Path::new("/run/real-program-guest").is_file());
    let root = std::env::current_dir()?;
    let db = Journal::open(&root.join("ledger"), &root.join("witness"))?;
    let auth = Authority::new(db, Time);
    auth.open("google", policy(), &[], None).unwrap();
    auth.hold("google", "guest pause").unwrap();
    auth.close().unwrap();
    Ok(())
}
""")
