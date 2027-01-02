#!/usr/bin/env python3
"""inventory.py REPO > inventory.json

List what the legacy page, CLI and Controller know, from their source:
routes with methods, who requests them, wire messages in both directions,
session fields, transcript update kinds, CLI commands, key bindings and
preference names. For each item it says how often `next/` names it. That
number is only a hint. `probe.mts` asks the running service for the answer.
"""
import json, re, sys
from collections import Counter
from pathlib import Path

root = Path(sys.argv[1])
METHODS = "get|post|put|patch|delete|any"


def files(base, ends, skip=r"\.test\.|\.stories\.|_tests?\b|/tests?/|Fixture|BrowserConformance|fixture"):
    for p in sorted((root / base).rglob("*")):
        s = str(p.relative_to(root))
        if p.suffix in ends and p.is_file() and not re.search(skip, s) and "node_modules" not in s and "/dist/" not in s:
            yield s, p.read_text(errors="replace")


def balanced(text, at):
    """The text of the parentheses which open at `at`."""
    depth, i = 0, at
    while i < len(text):
        c = text[i]
        if c == '"':
            i += 1
            while text[i] != '"':
                i += 2 if text[i] == "\\" else 1
        elif c == "(":
            depth += 1
        elif c == ")":
            depth -= 1
            if not depth:
                return text[at + 1:i]
        i += 1
    return text[at + 1:]


def shape(path):
    path = re.sub(r"\$\{(?:[^{}]|\{[^{}]*\})*\}", "{}", path)
    path = re.sub(r"\{[^}]*\}", "{}", path).split("?")[0]
    return re.sub(r"(?<=[a-z])\{\}$", "", path).rstrip("/")


routes = {}
for base in ("components", "src"):
    for name, text in files(base, {".rs"}):
        for m in re.finditer(r"\.route\(", text):
            body = balanced(text, m.end() - 1)
            p = re.match(r'\s*"(/(?:api|ws|webhooks|v1|mcp)[^"]*)"', body)
            if not p:
                continue
            kinds = re.findall(rf"(?<![A-Za-z_:])(?:axum::routing::)?({METHODS})\s*\(", body[p.end():])
            r = routes.setdefault(shape(p[1]), {"methods": set(), "file": name})
            r["methods"] |= {k.upper() for k in kinds}


def named(base, ends):
    out = {}
    for name, text in files(base, ends):
        for m in re.finditer(r"""["'`](/api/[^"'`\n]*)["'`]""", text):
            out.setdefault(shape(m[1]), set()).add(name)
    return out


page, cli = named("web/src", {".ts", ".tsx"}), named("components/cli/src", {".rs"})
new_gui = "\n".join(t for _, t in files("next/gui", {".ts", ".tsx"}))
overlay = "\n".join(t for _, t in files("next/overlay", {".ts", ".tsx", ".patch"}))
new_rust = "\n".join(t for _, t in files("next/crates", {".rs"}))
legacy_page = "\n".join(t for _, t in files("web/src", {".ts", ".tsx"}))


words = {"gui": new_gui, "overlay": overlay, "service": new_rust, "legacy_page": legacy_page}
words = {where: Counter(re.findall(r"\w+", text)) for where, text in words.items()}


def hints(word):
    return {where: count[word] for where, count in words.items()}


def match(path, known):
    want = path.split("/")
    for k in known:
        have = k.split("/")
        if len(have) == len(want) and all(a == b or "{}" in a or "{}" in b for a, b in zip(have, want)):
            return k


for path, r in routes.items():
    r["methods"] = sorted(r["methods"])
    r["page"] = bool(match(path, page))
    r["cli"] = bool(match(path, cli))
unrouted = sorted(p for p in page if not match(p, routes))


def interface(text, name):
    m = re.search(rf"export interface {name}\b[^{{]*\{{", text)
    i, depth = m.end(), 1
    start = i
    while depth:
        depth += {"{": 1, "}": -1}.get(text[i], 0)
        i += 1
    return re.findall(r"^  (?:readonly )?(\w+)\??:", text[start:i], re.M)


protocol = (root / "web/src/protocol.ts").read_text()
inbound = (root / "web/src/store/inbound.ts").read_text()
sent = set(re.findall(r'type:\s*"([a-z_]+)"', legacy_page))
client = set()
for _, text in files("components", {".rs"}):
    m = re.search(r"pub enum (?:ClientMessage|Inbound)\b[^{]*\{(.*?)\n\}", text, re.S)
    if m:
        client |= {re.sub(r"(?<!^)(?=[A-Z])", "_", v).lower() for v in re.findall(r"^    ([A-Z]\w+)", m[1], re.M)}
kinds = set(re.findall(r'sessionUpdate\s*(?:===|!==|:)\s*"([a-z_]+)"', legacy_page))
kinds |= set(re.findall(r'case "(cowboy_[a-z_]+|[a-z]+_(?:chunk|update|call|changed|removed|cleared))"', legacy_page))
clis = {}
for name, text in files("components/cli/src", {".rs"}):
    for m in re.finditer(r"^(?:pub(?:\([^)]*\))? )?enum (\w*(?:Command|Cmd|Action)\w*)\s*\{(.*?)^\}", text, re.S | re.M):
        clis[f"{name}:{m[1]}"] = re.findall(r"^    ([A-Z]\w*)", m[2], re.M)
prefs = sorted(set(re.findall(r'["`](/api/preferences/[a-z-]+)', legacy_page)))
out = {
    "routes": dict(sorted(routes.items())),
    "page_paths_without_route": unrouted,
    "inbound": {k: hints(k) for k in sorted(set(re.findall(r'case "([a-z_]+)"', inbound)))},
    "outbound": {k: hints(k) for k in sorted(client & sent or client)},
    "session_fields": {k: hints(k) for k in interface(protocol, "SessionMeta")},
    "update_kinds": {k: hints(k) for k in sorted(kinds)},
    "cli": clis,
    "preferences": prefs,
}
json.dump(out, sys.stdout, indent=1)
