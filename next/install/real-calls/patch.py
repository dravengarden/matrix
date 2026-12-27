"""Overlay for the isolated copy of the real-program harness at 5094b0f29e."""
from pathlib import Path

def change(file, old, new):
    path = Path(file)
    body = path.read_text()
    assert body.count(old) == 1, old
    path.write_text(body.replace(old, new))

change("packages.nix", 'pkgs.lib.mkIf (suite == "codex-background")', 'pkgs.lib.mkIf true')
change("packages.nix", 'environment.etc."acp.py".source = ./acp.py;', '''
    environment.etc."trial.py".source = ./trial.py;
    environment.etc."scripted.py".source = ./scripted.py;
    environment.etc."matrix".source = "${acpWorker}/bin/matrix";
    environment.etc."case".text = builtins.getEnv "CASE";
''')
change("workspaces.nix", "fixture=/run/user/1000/story/workspace", "demo=/home/fixture/projects/demo")
change("worker.py", 'story")/provider', 'story")/"codex"')
change("worker.py", 'assert session == "n-test"', 'assert session.startswith("n-")')
change("worker.py", 'root/"test-components"', 'root/"test-components"/session')
change("worker.py", 'directory.mkdir(mode', 'directory.mkdir(parents=True, mode')
worker = Path("worker.py")
body = worker.read_text()
change("worker.py", body[body.index("background ="):body.index("assert os.environ")], '''
bound = {}
for i, (name, path) in enumerate(commands.items()):
    stub = directory/str(i)
    if entry.samefile(path):
        stub.write_text(f"#!{python}\\nimport sys; sys.path.insert(0, '/etc'); import scripted; scripted.serve({provider!r},{session!r})\\n")
        os.environ["COWBOY_PROVIDER_ENTRYPOINT"] = str(stub)
    else:
        stub.write_text("#!/bin/sh\\nexit 1\\n")
    stub.chmod(0o700)
    bound[name] = str(stub)
''')

# Keep the installed adapters. Never expose an executable vendor CLI to
# the adapter: its CLI path points only to the test peer.
change("worker.py", "    if entry.samefile(path):", r'''    steering = not Path("/etc/case").read_text().split("-", 1)[1].startswith(("calls", "approval"))
    if steering and provider == "codex" and name == "codex":
        stub.write_text(f"#!{python}\nimport runpy\nrunpy.run_path('/etc/native.py')\n")
    elif steering and entry.samefile(path):
        launcher = entry.resolve().parents[1]/"app/cowboy-launch.mjs"
        if provider == "antigravity":
            runtime = source.parent/"runtime"
            proxy = "provider_adapter-antigravity-proxy"
            private = directory/proxy/"content"
            shutil.copytree(runtime/proxy/"content", private)
            launcher = private/"app/cowboy-launch.mjs"
            cli = directory/"provider_cli-antigravity/content/antigravity"
            cli.parent.mkdir(parents=True)
            cli.write_text(f"#!{python}\nimport sys; sys.path.insert(0,'/etc'); import scripted; scripted.agy()\n")
            cli.chmod(0o700)
        assert launcher.is_file(), launcher
        args_forward = '"$@"' if provider == "codex" else "acp --cowboy-execution-mode=direct-native"
        stub.write_text(f'#!/bin/sh\nexec /etc/adapter-node "{launcher}" {args_forward} 2>>{root}/adapter.log\n')
        os.environ["COWBOY_PROVIDER_ENTRYPOINT"] = str(stub)
    elif entry.samefile(path):''')

# Reuse the app-server fixture through turn/start. Keep the turn open.
native = Path("native.py").read_text()
change("native.py", native[native.index('        if text == "one":'):native.index('    elif method.endswith("/list")')], '''
        continue
    elif method == "turn/steer":
        assert params["expectedTurnId"] == turn["id"]
        assert params["input"][0]["text"] == "more"
        action = Path("/etc/case").read_text().split("-", 1)[1]
        if action == "injected":
            send(id=ident, result=dict(turnId=turn["id"]))
        else:
            msg = {"not_delivered":"no active turn to steer",
                   "compact":"cannot steer a compact turn",
                   "unknown":"ambiguous outcome"}[action]
            send(id=ident, error=dict(code=-32603, message=msg, data=dict(details=msg)))
        continue
''')

# The stock Python relay consumes WebSocket pings. Forward the service's
# challenge on this exact connection and return the signed text unchanged.
change("guest.py", "from websockets.sync.client import connect",
       "from websockets.sync.client import connect, ClientConnection\nfrom websockets.frames import Frame, Opcode")
change("guest.py", '            with connect("ws://"+NAME', '''            class Forward(ClientConnection):
                def process_event(self, event):
                    if isinstance(event, Frame) and event.opcode == Opcode.PING:
                        peer.ping(bytes(event.data))
                    super().process_event(event)
            with connect("ws://"+NAME''')
change("guest.py", "close_timeout=.2,proxy=None", "close_timeout=.2,proxy=None,create_connection=Forward")
change("guest.py", "                            packet = json.loads(raw)", '''                            if raw.startswith("matrix.egress_facts.v1:"):
                                host.send(raw)
                                continue
                            packet = json.loads(raw)''')
