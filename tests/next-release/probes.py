"""Local group runners. A successful compiler alone cannot cover a missing caller."""

import json
from pathlib import Path
import re
import subprocess

import candidate


def program_test(binary, exact, flags, env, stream, opened=False):
    path = candidate.program(env, binary, stream, opened)
    cwd = "next/crates/cli" if binary == "CLI_HTTP_TEST" else "next/crates/service"
    if "::" not in exact and binary == "SERVICE_LIB_TEST":
        # A local module fallback names the function. Resolve it only within
        # the candidate binary and require a unique name before executing.
        listing = subprocess.check_output([path, "--list"], env=env, cwd=cwd, text=True)
        matches = [
            n
            for n in re.findall(r"^(\S+): test$", listing, re.M)
            if n.split("::")[-1] == exact
        ]
        if len(matches) != 1:
            raise ValueError("missing or ambiguous service declaration " + exact)
        exact = matches[0]
    args = [path, *flags, "--exact", exact]
    if binary == "CONTRACT_TEST":
        args.append("--nocapture")
    result = subprocess.run(
        args,
        env=env,
        cwd=cwd,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    stream.write(result.stdout)
    result.check_returncode()
    if result.stdout.splitlines().count(f"test {exact} ... ok") != 1:
        raise RuntimeError("no exact service test pass")
    return result.stdout


def contract(env, stream):
    wire = program_test(
        "CONTRACT_TEST", "attachment_round_trip", ["--ignored"], env, stream
    )
    (encoded,) = re.findall(r"^REQUEST (.+)$", wire, re.M)
    script = """
        import {decodeRequest, Refusal} from "./next/crates/service/contract.generated.ts";
        const input = JSON.parse(await Bun.stdin.text());
        const output = decodeRequest(input);
        if (output instanceof Refusal) throw Error("generated reader refused the Rust prompt");
        const nine = {...input, content: [...input.content, input.content[0]]};
        if (!(decodeRequest(nine) instanceof Refusal)) throw Error("accepted nine images");
        console.log(JSON.stringify(output));
    """
    result = subprocess.run(
        ["bun", "-e", script],
        input=encoded,
        text=True,
        stdout=subprocess.PIPE,
        stderr=stream,
        check=True,
        env=env,
    )
    stream.write(result.stdout)
    if json.loads(result.stdout) != json.loads(encoded):
        raise ValueError("request changed in browser decoder")


def screen(path, args, stream):
    from selection import git
    from picture_links import select_frames

    diff = git(
        "diff",
        "--no-renames",
        "-U0",
        args.base_revision,
        args.head_revision,
        "--",
        path,
    )
    if not diff:
        raise ValueError("missing page delta " + path)
    frames, missing = select_frames(path, diff.decode(errors="replace"))
    print(json.dumps(dict(path=path, frames=frames, missing=missing)), file=stream)
    if frames and not all("picture:" + label in args.selection for label in frames):
        raise RuntimeError("screen missing from execution plan")
    # An unmapped surface stays an open gap even after successful inspection.


def dependencies(plan, selection):
    result = {}
    for key in plan.checks:
        if key.startswith(
            ("group:module tests ", "group:service compile + local caller probe ")
        ):
            path = key.split()[-1]
            witnesses = [
                n
                for n, row in selection.items()
                if path in row["files"]
                and n.startswith(
                    ("gate:", "joined:", "websocket:", "guards:", "guard:")
                )
            ]
            if key.startswith("group:module tests "):
                # Require the actual local declarations even when an unrelated
                # integration test also went through the changed lines.
                from related import rust_blocks

                names = {
                    n
                    for n, _, _, _, test in rust_blocks(Path(path).read_text())
                    if test
                }
                covered = {n.split(":")[-1] for n in witnesses}
                if not names or not names <= covered:
                    witnesses = []
            result[key] = ["build:service", *witnesses] if witnesses else []
        elif key.startswith("group:WebKit opening probe for "):
            result[key] = ["stand:legacyNavigate@webkit-phone"]
        elif key in (
            "group:installer fixture assemble.py",
            "group:installer fixture prompt-guard.ts",
        ):
            result[key] = ["build:page", "real:walk"]
        elif key.startswith("group:contract round trip "):
            result[key] = [
                "check:bindings",
                "contract:producer:Attachments",
                "contract:consumer:Attachments",
            ]
        elif key == "contract:consumer:Attachments":
            result[key] = ["contract:producer:Attachments"]
    return result
