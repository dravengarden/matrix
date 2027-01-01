"""Read public, already signed fixtures only. No provider runs."""
import json
from dataclasses import replace
from pathlib import Path
import sys

from provider_pieces import Grant, verify


def fixture(root):
    release = json.loads((root / "plugin-release.json").read_bytes())
    # The guest's immutable fixture plays the part of an independent grant.
    key = " ".join((root / "publisher.pub").read_text().split()[:2])
    return Grant("test-machine", "test-account", release["plugin_id"], release["publisher"],
                 key, release["artifact_digest"], "linux", "x86_64"), release


def refused(fn):
    try:
        fn()
    except ValueError:
        return
    raise AssertionError("unexpected acceptance")


def check(root):
    grant, release = fixture(root)

    def plan(item=release, trust=grant, account="test-account"):
        return verify(trust, "test-machine", account, json.dumps(item).encode(),
                      (root / "package.cowboy-plugin").read_bytes(),
                      (root / "plugin-hostbundle.json").read_bytes())

    assert len(plan()) >= 2
    refused(lambda: plan(account="other"))
    refused(lambda: plan(trust=replace(grant, architecture="unknown")))
    refused(lambda: plan(trust=replace(grant, digest="sha256:" + "0" * 64)))
    refused(lambda: plan(dict(release, signature="AAAA")))
    changed = json.loads(json.dumps(release))
    changed["runtime_artifacts"][0]["components"][0]["artifact_digest"] = "sha256:" + "1" * 64
    refused(lambda: plan(changed))
    print(grant.provider, "verified, wrong account, platform, digest, signature and changed pieces refused")


if __name__ == "__main__":
    if len(sys.argv) == 1:
        sys.exit("provide at least one signed provider fixture directory")
    for location in sys.argv[1:]:
        check(Path(location))
