"""Print the release digests using pack-host Directory::read framing."""
import hashlib
import pathlib
import sys

for name in ("session", "provider", "provider-codex-deepseek", "provider-deepseek-harness", "provider-matrix-pi-openai", "provider-matrix-pi-anthropic", "provider-grok", "provider-antigravity", "provider-claude"):
    directory = pathlib.Path(sys.argv[1]) / name
    if name == "provider-claude" and not directory.is_dir():
        continue
    digest = hashlib.sha256()
    for path in sorted(directory.iterdir()):
        for data in (path.name.encode(), path.read_bytes()):
            digest.update(len(data).to_bytes(8, "big"))
            digest.update(data)
    print(digest.hexdigest(), name)
