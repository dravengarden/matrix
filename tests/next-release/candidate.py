"""Only use outputs made by this checkout in this run's private directories."""

import hashlib
import json
from pathlib import Path
import subprocess

from selection import revision

TARGETS = {
    "CONTRACT_TEST": ("service", "test", "release_contract"),
    "HOST_TEST": ("service", "test", "host"),
    "SERVICE_LIB_TEST": ("service", "lib", "service"),
    "JOINED_TEST": ("service", "test", "joined"),
    "CLI_HTTP_TEST": ("cli", "test", "http"),
}
OVERRIDES = {*TARGETS, "RETAINED_SERVICE", "RETAINED_PAGE", "RETAINED_SESSION"}
# Reviewed input. Refresh this pin together with the recorder's evidence.
RECORDINGS = {
    "cc4322ecd5e15ca99efc8dd011b6da14761ac0fcd96bf0f9102c0eda48958965": "0b670d77b66d39459be19946c1ada50d191bc437",
}


def recording(raw, trees, head, base):
    digest = hashlib.sha256(raw).hexdigest()
    tree = RECORDINGS.get(digest)
    if tree is None or trees != {tree}:
        raise ValueError("unreviewed or mislabelled recording " + digest)
    if (
        tree != head
        and tree != base
        and subprocess.run(
            ["git", "merge-base", "--is-ancestor", tree, base],
            stderr=subprocess.DEVNULL,
        ).returncode
    ):
        # Historical plans can predate all recordings. No release may consume
        # that later store. The planner discards it before routing.
        return False
    return True


def reject(env):
    forbidden = sorted(k for k in OVERRIDES if env.get(k))
    if forbidden:
        raise ValueError(
            "external candidate artifacts refused: " + ", ".join(forbidden)
        )


def package(logs, head, name):
    root = Path(logs) / "packages"
    if root.is_symlink() or (root / "commit").read_text().strip() != head:
        raise ValueError("wrong package build revision")
    path = (root / name).resolve(strict=True)
    expected = f"{name} {path}"
    if (
        path.parent != Path("/nix/store")
        or (root / "components.txt").read_text().splitlines().count(expected) != 1
        or (root / "roots" / name).resolve(strict=True) != path
    ):
        raise ValueError("unverified package " + name)
    return path


def program(env, role, stream, opened=False):
    reject(env)
    head = env["head"]
    if revision("HEAD") != head:
        raise ValueError("wrong test checkout")
    crate, kind, target = TARGETS[role]
    work = Path(env["work"])
    receipt = Path(env["logs"]) / (role + ("-open" if opened else "") + ".json")
    root = work / "candidate-tests"
    if not receipt.exists():
        args = [
            "cargo",
            "test",
            "--locked",
            "--no-run",
            "--message-format=json",
            "--target-dir",
            str(root),
            "--config",
            "build.build-dir=" + json.dumps(str(root)),
            "-p",
            crate,
        ]
        args += ["--lib"] if kind == "lib" else ["--test", target]
        if opened:
            args += ["--features", "claude-open"]
        result = subprocess.run(
            args, cwd="next", env=env, stdout=subprocess.PIPE, stderr=stream, text=True
        )
        binaries = []
        for line in result.stdout.splitlines():
            row = json.loads(line)
            if row["reason"] == "compiler-message":
                print(row["message"].get("rendered"), file=stream)
            if (
                row["reason"] == "compiler-artifact"
                and row.get("executable")
                and row["profile"]["test"]
                and kind in row["target"]["kind"]
                and row["target"]["name"] == target
            ):
                binaries.append(Path(row["executable"]).resolve(strict=True))
        result.check_returncode()
        (binary,) = binaries
        if not binary.is_relative_to(root.resolve()) or revision("HEAD") != head:
            raise ValueError(f"foreign test executable {binary} outside {root}")
        # Freeze the executable before another Cargo invocation can replace it.
        dest = work / receipt.stem
        dest.hardlink_to(binary)
        receipt.write_text(
            json.dumps(
                dict(
                    head=head,
                    program=str(dest),
                    role=role,
                    opened=opened,
                    sha256=checksum(dest),
                )
            )
        )
    data = json.loads(receipt.read_text())
    path = work / receipt.stem
    if path.is_symlink() or data != dict(
        head=head, program=str(path), role=role, opened=opened, sha256=checksum(path)
    ):
        raise ValueError("test executable identity changed")
    return str(path)


def checksum(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()
