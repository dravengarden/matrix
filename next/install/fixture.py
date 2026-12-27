"""Run only in the test VM. Fill the shipped template with synthetic data."""
import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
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
text = text.replace("<service-id>", "svc-" + os.urandom(16).hex())
cfg = json.loads(text.replace("<public-name>", "service.invalid"))
assert cfg["signin"]["session_seconds"] == 43200
cfg["signin"].update(issuer=client["issuer"], client_id=client["principal_id"],
                     owner="fixture", account_epoch=5, key_generation=3, capability_generation=2)
cfg["scope"] = "fixture"
token = os.urandom(32).hex()
cfg["machines"] = {"fixture": hashlib.sha256(token.encode()).hexdigest()}
subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "", "-f", "/run/test-key"],
               check=True)
Path("/run/enroll.json").write_text(json.dumps({
    "token": token,
    "public_key": Path("/run/test-key.pub").read_text().strip(),
    "encryption_public_key": base64.b64encode(os.urandom(32)).decode(),
}))
(private / "service.json").write_text(json.dumps(cfg))
