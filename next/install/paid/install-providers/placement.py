"""Offline checks on the reviewed service configuration, before grant creation."""
import re


def target(cfg, machine, cwd, generation, exit_id, network):
    def require(ok, reason):
        if not ok:
            raise ValueError(reason)

    for value in (machine, generation, exit_id, network):
        require(isinstance(value, str) and re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.:-]{0,127}", value),
                "invalid placement identifier")
    require(cwd.startswith("/") and len(cwd.encode()) <= 4096 and cwd.isprintable()
            and all(part not in ("", ".", "..") for part in cwd[1:].split("/")),
            "expected an absolute project folder")
    machines = cfg["machines"]
    require(machine in machines and re.fullmatch("[a-f0-9]{64}", machines[machine])
            and list(machines.values()).count(machines[machine]) == 1,
            "unknown Machine or ambiguous enrollment")
    require(any(p["machine"] == machine and p["source_path"] == cwd
                for p in cfg.get("projects", [])), "project not registered on selected Machine")
    execution = cfg.get("execution") or {}
    require(machine not in (execution.get("worker"), execution.get("code"), cfg.get("memory_home"))
            and not cfg.get("floors", {}).get(machine, {}).get("anthropic"),
            "Machine has another service role")

    # Even a closed account can have existing credentials or a retained worker.
    # Reserve one dedicated Machine per paid account, including alternate places.
    for account in [cfg["account"], *cfg.get("accounts", {}).values()]:
        require(account["place"]["machine"] != machine, "Machine already assigned")
        for policy in (account["policy"], account["plugin"]):
            require(all(place["machine"] != machine for place in policy.get("places") or []),
                    "Machine allowed by another account")
    return dict(machine=machine, exit=exit_id, network=network)
