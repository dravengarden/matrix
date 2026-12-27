"""Guest entrypoint. Bind ACP or its native peer to the fixture, then exec the release worker."""
import json
import os
from pathlib import Path
import shutil
import sys

sys.path.insert(0, "/etc")
from provider import guest_only

guest_only()
binary, python, *args = sys.argv[1:]
if args == ["--help"]:
    os.execv(binary, [binary, *args])
provider = args[args.index("--provider")+1]
assert provider in ("codex", "antigravity")
root = Path("/run/user/1000/story")/provider
assert Path(args[args.index("--socket")+1]) == root/"broker"
session = args[args.index("--session-id")+1]
if (root/"projects").exists():
    assert session in {"n-a", "n-b"} and provider == "codex"
elif (root/"seventy").exists():
    assert provider == "codex" and session in {f"n-short-{i}" for i in range(1,71)}
else:
    assert session == "n-test"
if (root/"local-gap").exists():
    args[args.index("--socket")+1] = str(root/"peer.sock")
source = Path(os.environ["COWBOY_PROVIDER_PACKAGE_PATH"])
assert source.samefile(root/"state/plugins"/provider/"active/content/package.cowboy-provider")
# The Machine has checked the signed release. Give the worker a private
# fixture directory with the same manifest and only fake commands.
directory = root/"test-components"
directory.mkdir(mode=0o700, exist_ok=True)
package = directory/source.name
shutil.copyfile(source, package)
assert package.read_bytes() == source.read_bytes()
commands = json.loads(os.environ["COWBOY_PROVIDER_COMPONENT_COMMANDS"])
entry = Path(os.environ["COWBOY_PROVIDER_ENTRYPOINT"])
background = (root/"real-adapter").exists()
if background:
    assert provider == "codex" and set(commands) == {"codex-acp", "codex", "node"}
    assert entry.samefile(commands["codex-acp"])
    launcher = entry.resolve().parents[1]/"app/cowboy-launch.mjs"
    assert launcher.is_file()
bound = {}
for i, (name, path) in enumerate(commands.items()):
    stub = directory/str(i)
    if background and name == "codex":
        stub.write_text(f"#!{python}\nimport runpy\nrunpy.run_path('/etc/native.py')\n")
    elif background and name == "codex-acp":
        stub.write_text(f'#!/bin/sh\nexec /etc/adapter-node "{launcher}" "$@"\n')
        os.environ["COWBOY_PROVIDER_ENTRYPOINT"] = str(stub)
    elif entry.samefile(path):
        stub.write_text(f"#!{python}\nimport runpy\nrunpy.run_path('/etc/acp.py', init_globals={{'provider':'{provider}','guest_id':'{session}'}})\n")
        os.environ["COWBOY_PROVIDER_ENTRYPOINT"] = str(stub)
    else:
        stub.write_text("#!/bin/sh\nexit 1\n")
    stub.chmod(0o700)
    bound[name] = str(stub)
assert os.environ["COWBOY_PROVIDER_ENTRYPOINT"] in bound.values()
os.environ["COWBOY_PROVIDER_PACKAGE_PATH"] = str(package)
os.environ["COWBOY_PROVIDER_COMPONENT_COMMANDS"] = json.dumps(bound)
# Observe overlap without serializing or preventing either start.
for proc in Path("/proc").glob("[0-9]*"):
    try:
        if (proc/"exe").samefile(binary) and session.encode() in (proc/"cmdline").read_bytes().split(b"\0"):
            (root/"overlap").touch()
    except (FileNotFoundError, PermissionError, ProcessLookupError):
        pass
with (root/"worker-pids").open("a") as log:
    print(os.getpid(), file=log)
os.execv(binary, [binary, *args])
