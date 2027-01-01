"""Make a new signed version of a provider that sends nothing twice.

Offline. Reads an already signed Linux package of this publisher, switches off
the automatic repeats and background requests of its client, and signs the
result with the key that the operator names. It never reads an account.

    repack.py PROVIDER SOURCE_CONTENT TARGET_CONTENT SIGNING_KEY

A published version never changes, and a version must be plain SemVer. The new
one therefore counts a thousand patches above its source: 0.1.39 gives
0.1.1039, so no later version of the previous Matrix can have the same name.
"""
import base64
import hashlib
import json
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from paid_runtime import prepare
from prepare import manifest, verify
from test_paid_runtime import PI, check

PROVIDERS = ("codex-deepseek", "deepseek-harness", "grok", *PI)
CONTRACT = "sdk_version ui logic configuration host runtime authentication"
PACKAGE = "manifest component_release payload"
NAMESPACE = "cowboy-plugin-release-v1"
PROOF = ("plugin_id", "plugin_version", "package_digest", "artifact_digest",
         "publisher", "contract_fingerprint", "component_release")


def need(ok, reason):
    if not ok:
        raise ValueError(reason)


def raw(item, ordered=False):
    return json.dumps(item, separators=(",", ":"), ensure_ascii=False, sort_keys=ordered).encode()


def sha(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def nowhere(digest):
    """These bytes exist only in this package. A Machine with an address that is
    no HTTPS address refuses its whole connection, so this one is, and no host
    can ever answer it. The signature does not cover it."""
    return "https://unpublished.invalid/" + digest.removeprefix("sha256:")


def fingerprint(item, keys):
    return sha(raw({key: item[key] for key in keys.split()}, True))


def successor(version):
    major, minor, patch = map(int, version.split("."))
    need(patch < 1000, "the source is already such a version")
    return f"{major}.{minor}.{patch + 1000}"


def like(signed, wanted):
    """The wanted value in the field order of the signed document."""
    if isinstance(signed, dict) and isinstance(wanted, dict):
        return {k: like(signed.get(k), wanted[k]) for k in dict.fromkeys([*signed, *wanted]) if k in wanted}
    if isinstance(signed, list) and isinstance(wanted, list) and signed:
        return [like(signed[min(n, len(signed) - 1)], v) for n, v in enumerate(wanted)]
    return wanted


def definition(name, provider):
    """Only these two change in the signed contract, the others in the client."""
    if name not in ("codex-deepseek", "grok"):
        return
    wanted = manifest(name)

    def interface():
        return sha(raw([provider[k] for k in ("ui", "logic", "configuration", "host")]))
    need(interface() == provider["compatibility"]["ui_component_fingerprint"], "unexpected interface fingerprint")
    settings = provider["configuration"]
    settings["presets"] = like(settings["presets"], wanted["configuration_presets"])
    provider["compatibility"]["ui_component_fingerprint"] = interface()
    runtime = provider["runtime"]
    runtime["arguments"] = wanted["runtime"]["arguments"]
    if name == "grok":
        runtime["environment"] = wanted["runtime"]["environment"]
    runtime["behavior"] = like(runtime["behavior"], wanted["runtime"]["behavior"])
    # The signed document keeps this map in the order of its keys.
    preferences = runtime["behavior"]["default_preferences"]
    runtime["behavior"]["default_preferences"] = dict(sorted(preferences.items()))
    verify(name, provider)


def client(name, source, target, release):
    """Copy the runtime. A patched client gets a new archive and a new digest."""
    meta = json.loads((source / "runtime/metadata.json").read_bytes())
    linux, = [p for p in release["runtime_artifacts"] if (p["os"], p["architecture"]) == ("linux", "x86_64")]
    (target / "runtime").mkdir()
    for component in linux["components"]:
        info = meta["commands"][component["command"]]
        folder = Path(info["artifact"]).parent
        if component["command"] not in ("dsh", "matrix-pi-acp"):
            shutil.copytree(source / folder, target / folder, symlinks=True)
            continue
        content = target / folder / "content"
        content.parent.mkdir()
        shutil.copytree(source / folder / "content", content, symlinks=True)
        subprocess.run(["chmod", "-R", "u+w", content], check=True)
        prepare(name, content)
        archive = target / info["artifact"]
        subprocess.run(["tar", "--sort=name", "--mtime=@1", "--owner=0", "--group=0", "--numeric-owner",
                        "-I", "gzip -n", "-cf", archive, *sorted(p.name for p in content.iterdir())],
                       cwd=content, check=True)
        info["artifact_digest"] = component["artifact_digest"] = sha(archive.read_bytes())
        component["artifact_url"] = nowhere(component["artifact_digest"])
        check(name, content)
    # Only the Linux client was changed, so nothing else may be offered.
    release["runtime_artifacts"] = [linux]
    release["supported_platforms"] = [p for p in release["supported_platforms"] if p["os"] == "linux"]
    (target / "runtime/metadata.json").write_bytes(raw(meta))


def repack(name, source, target, key):
    source, target, key = Path(source), Path(target), Path(key)
    need(name in PROVIDERS, "unsupported provider")
    need(key.is_absolute() and target.is_absolute(), "use absolute paths")
    release = json.loads((source / "plugin-release.json").read_bytes())
    package = json.loads((source / "package.cowboy-plugin").read_bytes())
    bundle = json.loads((source / "plugin-hostbundle.json").read_bytes())
    contract = package["payload"]["contract"]
    provider = contract["manifest"]
    need(release["plugin_id"] == provider["id"] == name, "another provider")
    need(sha((source / "package.cowboy-plugin").read_bytes()) == release["package_digest"]
         and sha((source / "plugin-hostbundle.json").read_bytes()) == release["host_bundle_digest"]
         and fingerprint(provider, CONTRACT) == contract["contract_fingerprint"]
         and fingerprint(package, PACKAGE) == package["contract_fingerprint"], "damaged source package")
    version = successor(release["plugin_version"])
    target.mkdir()
    client(name, source, target, release)
    definition(name, provider)
    release["plugin_version"] = package["manifest"]["version"] = provider["version"] = bundle["plugin_version"] = version
    contract["contract_fingerprint"] = fingerprint(provider, CONTRACT)
    package["contract_fingerprint"] = release["contract_fingerprint"] = fingerprint(package, PACKAGE)
    release["package_digest"] = bundle["package_digest"] = sha(raw(package))
    release["host_bundle_digest"] = sha(raw(bundle))
    release["artifact_url"] = nowhere(release["package_digest"])
    (target / "package.cowboy-plugin").write_bytes(raw(package))
    (target / "package.cowboy-provider").write_bytes(raw(contract))
    (target / "plugin-hostbundle.json").write_bytes(raw(bundle))
    shutil.copytree(source / "host", target / "host", symlinks=True)

    unsigned = {k: v for k, v in release.items() if k not in ("signature", "artifact_digest", "artifact_url")}
    release["artifact_digest"] = sha(raw(unsigned, True))
    proof = (NAMESPACE + "\n").encode()
    for field in PROOF:
        value = release[field].encode()
        proof += str(len(value)).encode() + b":" + value + b"\n"
    public = subprocess.run(["ssh-keygen", "-y", "-f", key], check=True, capture_output=True, text=True).stdout
    (target / "publisher.pub").write_text(" ".join(public.split()[:2]) + "\n")
    signature = subprocess.run(["ssh-keygen", "-q", "-Y", "sign", "-f", key, "-n", NAMESPACE],
                               input=proof, check=True, capture_output=True).stdout
    release["signature"] = base64.b64encode(signature).decode()
    (target / "plugin-release.json").write_bytes(raw(release))
    return version, release["artifact_digest"]


if __name__ == "__main__":
    print(*repack(*sys.argv[1:]))
