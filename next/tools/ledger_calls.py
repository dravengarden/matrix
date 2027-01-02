#!/usr/bin/env python3
"""No send may wait for the ledger longer than one short commit. This check
finds work in a ledger call that can take long, and whole tables read at once.

What is known is in ledger-calls.txt with its reason. A new line there is a
decision for the review, which treats it as blocking. A line that is no longer
found must go, so the list only gets shorter by itself."""
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parent.parent
KNOWN = ROOT / "tools/ledger-calls.txt"
CRATES = ("account-authority", "ledger", "machine-link", "push", "service", "service-core", "service-mcp", "signin", "transcript")

# A closure given to one of these runs with the turn to write or a snapshot.
CALL = re.compile(r"\.(?:read|write|secure_write|still|erase|decide|settle|command|accept|backup)_with(?:::<[^;{]*?>)?\(")
# A function that gets the open change runs in one, too.
INSIDE = re.compile(r"\bfn\s+(\w+)[^;{]*?&(?:'\w+\s+)?(?:mut\s+)?(?:rusqlite::)?Transaction\b[^;{]*\{", re.S)
SLOW = {
    "await": r"\.await\b",
    "file": r"\b(?:std::)?fs::\w+\(|\bFile::\w+\(|\bOpenOptions\b|\.sync_(?:all|data)\(",
    "sleep": r"\bsleep\(|\brecv(?:_timeout)?\(|\.join\(\)\s*(?:\.unwrap|\?|\.expect)|\bblock_on\(",
    "network": r"\b(?:Tcp|Unix)Stream\b|\breqwest\b|\bhyper\b",
    "process": r"\bCommand::new\(",
    "compression": r"\bzstd\b|\bflate2\b|\bGz\w+::|\bcompress\w*\(",
    "lock": r"\.(?:lock|blocking_lock|blocking_read|blocking_write)\(\)",
    "signing": r"\.sign\(|\bSigningKey\b|\.try_sign\(",
}
SLOW = {name: re.compile(rule) for name, rule in SLOW.items()}
TEXT = re.compile(r'r#"(.*?)"#|"((?:[^"\\]|\\.)*)"', re.S)
WHOLE = re.compile(r"(?<!EXISTS\()(?<!EXISTS \()\bSELECT\b(?!\s+EXISTS\b)", re.I)
# The wait for a lock of std holds the network thread. `aside::Mutex` leaves it.
PLAIN = re.compile(r"\bstd::sync::(?:\{[^;]*?)?\bMutex\b(?!Guard)|\buse std::\{[^;]*?(?<!tokio::)\bsync::(?:\{[^;]*?)?\bMutex\b(?!Guard)")
GUARD = re.compile(r"\blet\s+(?:Ok\(|Some\()?(?:mut\s+)?(\w+)\)?\s*(?::[^=;{]+)?=\s*([^;{]*?\.(?:lock|try_lock)\(\)[^;{]*?)(?:;|\belse\b)")
# What may follow `lock()` while the value still is the guard.
SAME = re.compile(r"\.(?:unwrap|expect|unwrap_or_else|map_err|context|ok|await|ok_or\w*)\b(?:\((?:[^()]|\((?:[^()]|\([^()]*\))*\))*\))?|\?|\s")
LEDGER = re.compile(CALL.pattern + r"|\b(?:db|journal)\s*\.\s*(?!clone\b|needs_review\b|strain\b)\w+\(")
# Each of these opens the database without the crate and its rules.
OPEN = re.compile(r"\bConnection::open\w*\(")


def blank(match):
    return re.sub(r"[^\n]", " ", match[0])


def plain(text):
    """Comments gone, every line where it was."""
    return re.sub(r"(?m)(?<![:\"])//[^\n]*", blank, text)


def without_tests(text):
    """Test modules and test functions gone."""
    for start in re.finditer(r"#\[(?:cfg\(test\)|(?:tokio::)?test\b[^\]]*)\]", text):
        if text[start.start():start.start() + 2] != "#[":
            continue
        brace = re.compile(r"[{;]").search(text, start.end())
        if not brace:
            continue
        end = close(text, brace.start()) if brace[0] == "{" else brace.end()
        text = text[:start.start()] + re.sub(r"[^\n]", " ", text[start.start():end]) + text[end:]
    return text


def close(text, at):
    """The place after the bracket that closes the one at `at`."""
    pairs, depth, i = {"(": ")", "{": "}", "[": "]"}, 0, at
    while i < len(text):
        sign = text[i]
        if sign == '"' or text.startswith('r#"', i):
            found = TEXT.match(text, i)
            if found:
                i = found.end()
                continue
        elif sign == "'":
            quoted = re.compile(r"'(?:\\.[^']*|[^\\'])'").match(text, i)
            if quoted:
                i = quoted.end()
                continue
        if sign in pairs:
            depth += 1
        elif sign in pairs.values():
            depth -= 1
            if depth == 0:
                return i + 1
        i += 1
    return len(text)


def block_end(text, at):
    depth = 0
    for i in range(at, len(text)):
        depth += (text[i] in "([{") - (text[i] in ")]}")
        if depth < 0:
            return i
    return len(text)


def name_at(text, at):
    names = re.findall(r"\bfn\s+(\w+)", text[:at])
    return names[-1] if names else "-"


def whole_table(sql):
    """Reads a table from end to end, as far as the text tells."""
    if not WHOLE.search(sql) or not re.search(r"\bFROM\b", sql, re.I):
        return False
    return not re.search(r"\b(?:WHERE|LIMIT|USING|ON|max|min|json_each|temp|pragma_\w+|sqlite_\w+)\b", sql, re.I)


def found_in(text, name):
    """(kind, function) for every find of one file."""
    text = without_tests(plain(text))
    spans = []
    for call in CALL.finditer(text):
        spans.append((call.end() - 1, close(text, call.end() - 1)))
    # Only who is given the change itself, not who takes a closure for it.
    for function in INSIDE.finditer(re.sub(r"\bFn(?:Once|Mut)?\([^()]*\)", blank, text)):
        spans.append((function.end() - 1, close(text, function.end() - 1)))
    finds = set()
    bare = TEXT.sub(blank, text)
    # One call deeper, for the free functions of the same file.
    slow = {}
    for function in re.finditer(r"\bfn\s+(\w+)[^;{]*\{", bare):
        body = bare[function.end() - 1:close(text, function.end() - 1)]
        slow[function[1]] = {kind for kind, rule in SLOW.items() if rule.search(body)}
    for start, end in spans:
        body = bare[start:end]
        for call in re.finditer(r"(?:\bself\.|\bSelf::|(?<![.:\w]))([a-z_]\w*)\(", body):
            # A closure that the function got or made under this name.
            own = text[text.rfind("fn ", 0, start + call.start()):start + call.start()]
            if re.search(r"\b(?:let\s+(?:mut\s+)?" + call[1] + r"\b|" + call[1] + r"\s*:)", own):
                continue
            for kind in slow.get(call[1], ()):
                finds.add((kind, name_at(text, start + call.start())))
        for kind, rule in SLOW.items():
            for hit in rule.finditer(body):
                finds.add((kind, name_at(text, start + hit.start())))
    # Who needs this lock waits as long as its holder does. Only what the block
    # itself says is seen, not what a function that it calls does.
    for guard in GUARD.finditer(bare):
        if SAME.sub("", re.split(r"\.(?:lock|try_lock)\(\)", guard[2], maxsplit=1)[1]):
            continue
        rest = bare[guard.end():block_end(bare, guard.end())]
        rest = re.split(r"\bdrop\(\s*" + guard[1] + r"\s*\)", rest, maxsplit=1)[0]
        if LEDGER.search(rest) or any(SLOW[k].search(rest) for k in SLOW if k != "lock"):
            finds.add(("held", name_at(text, guard.start())))
    if not name.startswith("crates/ledger/"):
        for lock in PLAIN.finditer(text):
            finds.add(("plain-lock", name_at(text, lock.start())))
    for sql in TEXT.finditer(text):
        if whole_table(sql[1] or sql[2] or ""):
            finds.add(("whole-table", name_at(text, sql.start())))
    for opened in OPEN.finditer(text):
        finds.add(("open", name_at(text, opened.start())))
    if name.endswith("service/src/main.rs") and "new_current_thread" in text:
        finds.add(("one-thread", "main"))
    return finds


def sources():
    for crate in CRATES:
        for path in sorted((ROOT / "crates" / crate / "src").rglob("*.rs")):
            name = path.relative_to(ROOT).as_posix()
            if re.search(r"(?:^|[/_])(?:tests?|fake|fixture)(?:[/_.]|$)", name.split("/src/")[1]):
                continue
            yield name, path.read_text()


def known():
    lines = {}
    for line in KNOWN.read_text().splitlines():
        if line and not line.startswith("#"):
            key, _, why = line.partition("  ")
            if not why.strip():
                sys.exit(f"ledger-calls.txt: no reason for {key}")
            lines[key] = why.strip()
    return lines


def main():
    now = {f"{kind} {name} {function}" for name, text in sources() for kind, function in found_in(text, name)}
    if sys.argv[1:] == ["list"]:
        print("\n".join(sorted(now)))
        return
    old = known()
    bad = [f"new: {key}" for key in sorted(now - set(old))]
    bad += [f"gone, take it out of the list: {key}" for key in sorted(set(old) - now)]
    if bad:
        print("\n".join(bad), file=sys.stderr)
        sys.exit("A ledger call may not wait, work on files or read without a bound. See crates/AGENTS.md and tools/ledger_calls.py.")


if __name__ == "__main__":
    main()
