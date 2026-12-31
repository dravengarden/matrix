"""Replay path selection at actual repair commits. Does not execute old code."""
from collections import Counter
import sys
from selection import git, plan_for, revision

# Browser case names or suite names with a known regression assertion.
FIXES = {
    "3fef83f4b4": "adapter inspectorResult",
    "3dbe68be79": "adapter inspectorResult",
    "87ef03f18f": "adapter inspectorResult",
    "0e8aa778b0": "calls callsReload wholeCard adapter sendingLabel",
    "eb5051cbe1": "websocket",
    "0349ea3610": "offlineTakeBack",
    "72f867c744": "long-conversation",
    "5b3a4aafe2": "long-conversation",
    "7ec68e69e6": "adapter takeBackAfterHandoff",
    "f20cdfb3da": "lateSignedOut lateLedgerFile lateApproval",
    "53689de0f1": "lateFrozen adapter",
    "032ff1fd2d": "adapter",
    "5d82b8b12a": "gate websocket",
    "6448748ef1": "websocket",
    "8a55228ad4": "wayBack",
    "ff13a3ad51": "offersLate",
    "be0142a834": "rvLateIdentity",
    "f3e0e12559": "adapter",
    "007671769a": "createLateAloneMarked createLateReload",
    "c056f863c6": "ended startOtherTab",
}

if __name__ == "__main__":
    if len(sys.argv) > 1:
        ref = revision(sys.argv[1])
        for options in ([], ["--no-merges"]):
            counts = Counter()
            for head in git("rev-list", "-60", *options, ref).decode().splitlines():
                _, plan = plan_for(revision(head+"^"), head)
                counts[plan.tier] += 1
                print(head, plan.tier)
            print(ref, options, dict(counts))
        sys.exit(0)
    for change, checks in FIXES.items():
        _, plan = plan_for(revision(change+"^"), revision(change))
        missing = set(checks.split()) - plan.cases - set(plan.checks)
        if missing:
            raise SystemExit(f"{change}: missing {missing}")
        print(change, plan.tier, checks)
