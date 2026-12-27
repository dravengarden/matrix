"""Select exactly the installed Google package in a guest-only test build."""
from pathlib import Path

assert Path(".guest-copy").is_file()
root = Path("crates/service")
def change(name, pairs):
    path = root/name
    text = path.read_text()
    for old, new in pairs:
        assert text.count(old) == 1, old
        text = text.replace(old, new)
    path.write_text(text)


change("src/host/storage.rs", [
    ('self.provider == "codex"', 'self.provider == "antigravity" && std::path::Path::new("/run/real-program-guest").is_file()'),
    ('k == join::ProviderKind::Codex', 'k == join::ProviderKind::Antigravity'),
])
change("src/host/login.rs", [('r.plugin_id == "codex"', 'r.plugin_id == "antigravity"')])
change("src/host/login/records.rs", [('"chatgpt-subscription"', '"google-subscription"')])
change("tests/join/websocket.rs", [
    ('let digest = if provider == "codex"', 'let digest = if provider == "antigravity"'),
    ('"account_id":UUID,"method":"chatgpt-subscription"', '"account_id":UUID,"method":"google-subscription"'),
])
native = root/"tests/join/native.rs"
native.write_text(native.read_text().replace("codex", "antigravity"))
