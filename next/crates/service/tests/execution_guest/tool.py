"""Called by the harness ACP double during its first synthetic turn."""
import base64
import json
import os
from pathlib import Path
from websockets.sync.client import connect

assert __debug__ and Path("/run/real-program-guest").is_file()
descriptor = json.loads(Path(os.environ["COWBOY_EXECUTION_DESCRIPTOR"]).read_bytes())
cwd = Path(descriptor["binding"]["workspace"]["cwd"])
headers = {"Authorization": "Bearer " + descriptor["bearer_token"]}
with connect(descriptor["endpoint"], additional_headers=headers, proxy=None) as ws:
    exited = []
    def call(i, method, **params):
        ws.send(json.dumps(dict(id=i, method=method, params=params)))
        for _ in range(64):
            frame = json.loads(ws.recv(timeout=15))
            if frame.get("method") == "process/exited":
                exited.append(frame["params"]["exitCode"])
            if frame.get("id") == i:
                assert "result" in frame, (method, frame.get("error"))
                return frame["result"]
        raise AssertionError(method)
    call(0, "initialize")
    call(1, "process/start", processId="probe", argv=["/bin/sh", "-c", "printf once >>proof"],
         cwd=cwd.as_uri()+"/", env={}, tty=False, pipeStdin=False, arg0=None,
         envPolicy=dict(inherit="all", ignoreDefaultExcludes=False, exclude=[], set={}, includeOnly=[]))
    for _ in range(64):
        if exited:
            break
        frame = json.loads(ws.recv(timeout=10))
        if frame.get("method") == "process/exited":
            exited.append(frame["params"]["exitCode"])
    assert exited == [0]
    result = call(2, "fs/readFile", path=(cwd/"proof").as_uri())
    assert base64.b64decode(result["dataBase64"]) == b"once"
