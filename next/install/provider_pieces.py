"""Preload approved public artifacts. Only the normal installer may activate them."""
import base64
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import tempfile

NAMESPACE = "cowboy-plugin-release-v1"
LIMIT = 1024 ** 3


@dataclass(frozen=True)
class Grant:
    machine: str
    account: str
    provider: str
    publisher: str
    public_key: str
    digest: str
    os: str
    architecture: str


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def digest(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def unique(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), "duplicate release field")
    return result


def signature(release, key):
    # PluginRelease::proof and verify_namespaced. The key comes from the host grant.
    require(re.fullmatch(r"ssh-ed25519 [A-Za-z0-9+/]+=*", key), "bad publisher key")
    proof = bytearray((NAMESPACE + "\n").encode())
    for name in ("plugin_id", "plugin_version", "package_digest", "artifact_digest",
                 "publisher", "contract_fingerprint", "component_release"):
        value = release[name].encode()
        proof.extend(str(len(value)).encode() + b":" + value + b"\n")
    with tempfile.TemporaryDirectory() as tmp:
        allowed, sig = Path(tmp) / "allowed", Path(tmp) / "signature"
        allowed.write_text("machine " + key + "\n")
        sig.write_bytes(base64.b64decode(release["signature"], validate=True))
        result = subprocess.run(["ssh-keygen", "-Y", "verify", "-f", allowed, "-I", "machine",
                                 "-n", NAMESPACE, "-s", sig], input=proof, capture_output=True,
                                timeout=15)
        require(result.returncode == 0, "release signature rejected")


def verify(grant, machine, account, manifest, package, host):
    require(machine and account and machine == grant.machine and account == grant.account,
            "wrong placement")
    require(max(map(len, (manifest, package, host))) <= 2 * 1024 ** 2, "oversized release")
    release = json.loads(manifest, object_pairs_hook=unique)
    require(release["release_schema"] == 4 and release["plugin_kind"] == "agent_provider"
            and release["plugin_id"] == grant.provider and release["publisher"] == grant.publisher
            and release["artifact_digest"] == grant.digest
            and release["package_digest"] == digest(package)
            and release["host_bundle_digest"] == digest(host), "wrong release")
    identity = {k: v for k, v in release.items()
                if k not in ("signature", "artifact_digest", "artifact_url")}
    data = json.dumps(identity, ensure_ascii=False, sort_keys=True, allow_nan=False,
                      separators=(",", ":")).encode()
    require(digest(data) == grant.digest, "release contents changed")
    signature(release, grant.public_key)
    platform = {"os": grant.os, "architecture": grant.architecture}
    sets = [s for s in release["runtime_artifacts"] if platform.items() <= s.items()]
    require(platform in release["supported_platforms"] and len(sets) == 1, "unsupported platform")
    components = sets[0]["components"]
    require(0 < len(components) <= 64, "invalid runtime")
    hashes = tuple(dict.fromkeys(c["artifact_digest"] for c in components))
    require(all(re.fullmatch("sha256:[0-9a-f]{64}", h) for h in hashes), "bad artifact digest")
    return hashes


def cached(path, expected):
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    except FileNotFoundError:
        return False
    with os.fdopen(fd, "rb") as stream:
        meta = os.fstat(fd)
        require(stat.S_ISREG(meta.st_mode) and meta.st_size <= LIMIT
                and meta.st_uid == os.geteuid() and stat.S_IMODE(meta.st_mode) in (0o400, 0o500),
                "invalid cache file")
        require("sha256:" + hashlib.file_digest(stream, "sha256").hexdigest() == expected,
                "damaged cache file")
    return True


def preload(state, resident, grant, machine, account, manifest, package, host, retained, fetch):
    """Resolve immutable local pieces first. Fetch only by digest, never by release URL."""
    hashes = verify(grant, machine, account, manifest, package, host)
    cache = state / "artifact-cache"
    require(state.resolve(strict=True) == state and state.is_dir()
            and not cache.is_symlink(), "invalid Machine state")
    fetched = {}
    for sha in hashes:
        path = cache / sha[7:]
        if cached(path, sha):
            continue
        source = retained(sha)
        if source is None:
            source = fetch(sha)
            fetched[sha] = source.lstat().st_size
        subprocess.run([resident, "--state-dir", state, "--cache-runtime-artifact", source,
                        "--artifact-sha256", sha], check=True, timeout=120, capture_output=True)
        require(cached(path, sha), "missing cache receipt")
    return fetched
