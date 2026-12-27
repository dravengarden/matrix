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
