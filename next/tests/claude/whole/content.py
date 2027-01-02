"""Build a signed package whose programs are all fakes, in an unused directory.

The manifest is the reviewed one of this service. Only the programs behind it
and the signing key are synthetic. `shared` restores only the empty-stream retry,
which the request counter must catch. `earlier` is the
package of the sign-in, which stays installed beside the present one.
"""
import gzip
import hashlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tarfile

here = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(here.parents[2] / "plugins/claude-code"))
import source

URL = "https://fixture.invalid/"
EARLIER = "3.20.0"


def digest(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def archive(name, body):
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode="w") as tar:
        info = tarfile.TarInfo("bin/" + name)
        info.size, info.mode = len(body), 0o755
        tar.addfile(info, io.BytesIO(body))
    return gzip.compress(out.getvalue(), mtime=0)


def build(pack, target, kind, write=source.write, fake=here / "fake.py"):
    target = Path(target)
    target.mkdir()
    work = target / "work"
    work.mkdir()
    write(work / "source")
    if kind == "earlier":
        for name in ("plugin.json", "provider.json"):
            data = json.loads((work / "source" / name).read_text())
            data["version"] = EARLIER
            (work / "source" / name).write_text(json.dumps(data))
    provider = json.loads((work / "source/provider.json").read_text())
    if kind == "shared":
        rule, = [r for r in provider["runtime"]["behavior"]["error_rules"]
                 if r.get("classification") == "provider-empty-stream"]
        assert rule["retry_once_without_visible_update"] is False
        rule["retry_once_without_visible_update"] = True
        (work / "source/provider.json").write_text(json.dumps(provider))
    content = target / "content"
    content.mkdir()
    artifact = content / "package.cowboy-plugin"
    subprocess.run([pack, "build", work / "source", artifact, URL + "package"], check=True)
    release = content / "package.release.json"
    bundle = content / "package.hostbundle.json"

    fake = Path(fake).read_bytes()
    platforms, commands = [], {}
    for platform in provider["runtime"]["platforms"]:
        parts = []
        for part in platform["private_components"]:
            name = part["command"]
            raw = part["kind"] == "acp_runtime"
            data = fake if raw else archive(name, fake)
            version, = [d["version"] for d in provider["runtime"]["dependencies"]
                        if d["id"] == part["dependency"]]
            kind_name = part["kind"].replace("provider_", "agent_")
            parts.append(dict(part, kind=kind_name, version=version, artifact_url=URL + digest(data)[7:],
                              artifact_digest=digest(data), artifact_format="raw" if raw else "tar_gz",
                              probe=dict(args=["--version"], timeout_ms=30000)))
            if not raw:
                parts[-1]["entrypoint"] = "bin/" + name
            place = content / "runtime" / f"{part['kind']}-{part['slot']}"
            place.mkdir(parents=True, exist_ok=True)
            file = place / ("bin" if raw else "artifact.tar.gz")
            file.write_bytes(data)
            program = file
            if raw:
                file.chmod(0o755)
            else:
                program = place / "content/bin" / name
                program.parent.mkdir(parents=True, exist_ok=True)
                program.write_bytes(fake)
                program.chmod(0o755)
            commands[name] = dict(executable=str(program.relative_to(content)),
                                  artifact=str(file.relative_to(content)), artifact_digest=digest(data))
        platforms.append(dict(os=platform["os"], architecture=platform["architecture"], components=parts))
    (work / "runtime.json").write_text(json.dumps(platforms))
    (content / "runtime/metadata.json").write_text(json.dumps(dict(schema_version=2, commands=commands)))
    subprocess.run([pack, "bind-runtime", artifact, release, work / "runtime.json"], check=True)
    # This key lives only in the scratch directory and signs nothing else.
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "fixture", "-f", work / "key"], check=True)
    subprocess.run([pack, "sign", artifact, release, work / "key", bundle], check=True)
    subprocess.run([pack, "verify", artifact, release, work / "key.pub", bundle], check=True)
    release.rename(content / "plugin-release.json")
    bundle.rename(content / "plugin-hostbundle.json")
    (content / "publisher.pub").write_text((work / "key.pub").read_text())
    package = json.loads(artifact.read_text())
    rules = package["payload"]["contract"]["manifest"]["runtime"]["behavior"]["error_rules"]
    retries = [r["classification"] for r in rules if r.get("retry_once_without_visible_update")]
    assert retries == (["provider-empty-stream"] if kind == "shared" else [])
    (content / "package.cowboy-provider").write_text(json.dumps(
        package["payload"]["contract"], separators=(",", ":"), ensure_ascii=False))


if __name__ == "__main__":
    build(Path(sys.argv[1]).resolve(), sys.argv[2], sys.argv[3])
