"""Run only in the test VM. Fill the shipped template with synthetic data."""
import hashlib
import json
import os
from pathlib import Path
import sys

os.umask(0o077)
share = Path(sys.argv[1])
private = Path("/etc/matrix-next")
private.mkdir(mode=0o700)
export = Path(sys.argv[2]).read_bytes()
(private / "signin-key.json").write_bytes(export)
client = json.loads(export)
text = (share / "service.example.json").read_text()
for line in (share / "digests").read_text().splitlines():
    digest, name = line.split()
    text = text.replace(f"<{name}-digest>", digest)
cfg = json.loads(text.replace("<public-name>", "service.invalid"))
cfg["signin"].update(issuer=client["issuer"], client_id=client["principal_id"],
                     owner="fixture", account_epoch=5, key_generation=3, capability_generation=2)
cfg["scope"] = "fixture"
cfg["machines"] = {"fixture": hashlib.sha256(os.urandom(32)).hexdigest()}
(private / "service.json").write_text(json.dumps(cfg))
