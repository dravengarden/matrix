"""Write the Provider source for this service into an unused directory.

Two settings of the shared package repeat a request without a person. Its
background work ends with a turn that nobody asked for. Its
usage collector asks the provider beside the official program. The service
cannot switch these off, because each launch must equal the signed package.
So this service needs a package of its own. Everything else, including the
pinned official programs, stays as in the shared package.
"""
import json
from pathlib import Path
import sys

here = Path(__file__).resolve().parent
shared = here.parents[2] / "plugins/claude-code"


def strict(provider):
    """Remove both repeats. Refuse a source which no longer has them."""
    environment = provider["runtime"]["environment"]
    # The documented switch. The runtime keeps to it for its own tools as well.
    if environment.setdefault("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1") != "1":
        raise SystemExit("review changed background setting")
    if environment.pop("CLAUDE_CODE_RETRY_WATCHDOG", None) != "1":
        raise SystemExit("review changed retry setting")
    repeats = [rule for rule in provider["runtime"]["behavior"]["error_rules"]
               if rule.get("retry_once_without_visible_update")]
    if [rule["classification"] for rule in repeats] != ["provider-empty-stream"]:
        raise SystemExit("review changed repeat rules")
    for rule in repeats:
        rule["retry_once_without_visible_update"] = False
    return provider


def quiet(host):
    """Without a collector no request leaves except from the official program."""
    if host.pop("usage", {}).get("collector") != "command":
        raise SystemExit("review changed usage collector")
    return host


def write(target):
    target = Path(target)
    version = json.loads((here / "manifest.json").read_text())["version"]
    # Tests, builders, caches and the collector are not part of this source.
    target.mkdir()
    host = json.loads((shared / "host.json").read_text())
    (target / "host.json").write_text(json.dumps(quiet(host), indent=2, ensure_ascii=False) + "\n")
    for name in ("plugin.json", "provider.json"):
        data = json.loads((shared / name).read_text())
        old = [int(part) for part in data["version"].split(".")]
        if [int(part) for part in version.split(".")] <= old:
            raise SystemExit("this package needs a version of its own")
        data["version"] = version
        if name == "provider.json":
            strict(data)
        (target / name).write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n")


if __name__ == "__main__":
    write(sys.argv[1])
