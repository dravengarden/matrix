"""On ovh, as root: does a sign-in run? A restart drops a started one, which lives in the memory of the service.
The service keeps its connection to the issuer for 90 s after each start or finish. Ends with 1 while there is one."""
import json
import re
import socket
import subprocess
import sys
from urllib.parse import urlsplit


def main():
    with open("/etc/matrix-next/service.json") as config:
        signin = json.load(config)["signin"]
    issuer = signin["v1_profile"]["issuer"] if signin.get("protocol") == "v1" else signin["issuer"]
    there = {a[4][0] for a in socket.getaddrinfo(urlsplit(issuer).hostname, 443, type=socket.SOCK_STREAM)}
    group = subprocess.check_output(["systemctl", "show", "matrix-next", "-p", "ControlGroup", "--value"], text=True).strip()
    ours = set(open(f"/sys/fs/cgroup{group}/cgroup.procs").read().split())
    for line in subprocess.check_output(["ss", "-tnpH", "state", "established"], text=True).splitlines():
        peer = line.split()[3].rsplit(":", 1)[0].strip("[]").removeprefix("::ffff:")
        if peer in there and ours & set(re.findall(r"pid=(\d+)", line)):
            print("a sign-in was started or finished in the last 90 s")
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
