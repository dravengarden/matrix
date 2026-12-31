"""Translate recordings made before the browser cases were combined."""
import re

MERGED = {
    "createLateAlone": ("createLateAloneMarked", "createLateReload"),
    "createLateTab": ("createLateTabMarked", "createLateReload"),
    "hiddenPermission": ("hiddenVisited",),
    "presentedEnglish": ("presentedBilingual",),
    "slower": ("slow", "uneven", "startSlow"),
    "textLate": ("textSilent",),
    "textStyle": ("textSilent", "textRefused"),
}


def replacements(name, inventory):
    if name in inventory:
        return (name,)
    if m := re.fullmatch(r"gap-(codex|claude-code|antigravity)-[138]-(5|30|180)-(open|reload)", name):
        provider, seconds, mode = m.groups()
        # Keep the duration and reload witnesses as well as the provider.
        cases = {"gap-codex-3-30-" + mode}
        if seconds == "5":
            cases.add("gap-codex-1-5-" + mode)
        if seconds == "180":
            cases.add("gap-codex-8-180-open")
        if provider == "antigravity":
            cases.add("gap-antigravity-3-30-reload")
        elif provider == "claude-code":
            cases.add("gap-claude-code-3-30-" + mode)
        return sorted(cases)
    return MERGED.get(name, (name,))


def translate(links, files, inventory):
    for key in list(links):
        if not key.startswith("stand:"):
            continue
        name, sep, layout = key[6:].partition("@")
        if name in inventory:
            continue
        proofs = links.pop(key)
        for witness in replacements(name, inventory):
            target = "stand:" + witness + sep + layout
            files[target].update(files[key])
            links[target].update(f"{proof} (merged from {name})" for proof in proofs)
