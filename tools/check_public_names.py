#!/usr/bin/env python3
"""Keep private deployment details out of this public repository.

Two parts:
- Always: an IP address in documentation comes from a documentation, private,
  loopback or other special-purpose range.
- With MATRIX_PRIVATE_NAMES (a file with one regular expression per line, kept
  in the operator's private deployment repository): no document or code file
  has more matches than tools/public-names-allow.json permits. The output names
  the file, line and pattern number, never the matched text. An address counts
  too when it is written as a list of numbers, such as Ipv4Addr::new(a, b, c, d)
  or a byte array, or as an IPv6 text with leading zeros.

--update lowers or removes allowances. It never raises one: a new allowance is
a reviewed edit of the JSON file.
"""

import argparse
import ipaddress
import json
import os
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
ALLOW = "tools/public-names-allow.json"
# Inventories that only repeat paths and identifiers of other tracked files.
INVENTORIES = {ALLOW, "ops/namespace-baseline.jsonl"}
IPV4 = re.compile(r"(?<![\w.])(?:\d{1,3}\.){3}\d{1,3}(?![\w.]|\.\d)")
IPV6 = re.compile(r"(?<![\w:.])(?:[0-9a-f]{1,4}:){2,}[0-9a-f:]*(?![\w:])", re.I)
NUMBER = r"(?:0x[0-9a-f]{1,4}|[0-9]{1,5})"
# Lookahead, so that an address inside a longer list is found as well.
IPV4_LIST = re.compile(rf"(?<![\w.])(?=({NUMBER}(?:\s*,\s*{NUMBER}){{3}})(?![\w.]))", re.I)
IPV6_LIST = re.compile(rf"(?<![\w.])(?=({NUMBER}(?:\s*,\s*{NUMBER}){{7}})(?![\w.]))", re.I)
# Public resolvers and well-known examples that identify nobody.
PUBLIC = {ipaddress.ip_address(a) for a in ("1.1.1.1", "8.8.8.8", "1.2.3.4")}
EXAMPLE_NETS = [ipaddress.ip_network(n) for n in ("2001:db8::/32", "3fff::/20")]


def addresses(text):
    """Yield the globally routable addresses in one line."""
    for match in [*IPV4.finditer(text), *IPV6.finditer(text)]:
        try:
            address = ipaddress.ip_address(match.group())
        except ValueError:
            continue
        if not address.is_global or address.is_multicast or address in PUBLIC:
            continue
        if not any(address in net for net in EXAMPLE_NETS if net.version == address.version):
            yield address


def parse(number):
    return int(number, 16 if number[:2].lower() == "0x" else 10)


def rewritten_addresses(text):
    """Yield (line, usual text) of the addresses written in another way."""
    for form, size, kind in [(IPV4_LIST, 1, ipaddress.IPv4Address), (IPV6_LIST, 2, ipaddress.IPv6Address)]:
        for match in form.finditer(text):
            numbers = [parse(n.strip()) for n in match.group(1).split(",")]
            if all(number < 256**size for number in numbers):
                packed = b"".join(number.to_bytes(size, "big") for number in numbers)
                yield text.count("\n", 0, match.start()) + 1, str(kind(packed))
    for match in IPV6.finditer(text):
        try:
            usual = str(ipaddress.IPv6Address(match.group()))
        except ValueError:
            continue
        if usual != match.group().lower():
            yield text.count("\n", 0, match.start()) + 1, usual


def is_document(name):
    return name.endswith(".md") or name.startswith(("docs/", "specs/"))


def files(documents_only):
    listing = subprocess.check_output(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=ROOT)
    for raw in sorted(set(listing.split(b"\0")) - {b""}):
        name = os.fsdecode(raw)
        path = ROOT / name
        if name in INVENTORIES or path.is_symlink() or not path.is_file():
            continue
        if documents_only and not is_document(name):
            continue
        data = path.read_bytes()
        if b"\0" not in data[:8192]:
            yield name, data.decode("utf-8", "replace")


def read_patterns(path):
    rows = [row.strip() for row in Path(path).read_text().splitlines()]
    return [re.compile(row, re.I) for row in rows if row and not row.startswith("#")]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--update", action="store_true", help="lower allowances to the current counts")
    parser.add_argument("--list", action="store_true", help="print every location, allowed or not")
    args = parser.parse_args()

    source = os.environ.get("MATRIX_PRIVATE_NAMES")
    patterns = read_patterns(source) if source else []
    if source and not patterns:
        sys.exit("MATRIX_PRIVATE_NAMES names a file without patterns")
    allowed = json.loads((ROOT / ALLOW).read_text())
    errors, counts = [], {}
    for name, text in files(documents_only=not patterns):
        found = []
        present = any(pattern.search(text) for pattern in patterns)
        for number, line in enumerate(text.split("\n") if present or is_document(name) else (), 1):
            if is_document(name) and any(addresses(line)):
                errors.append(f"{name}:{number}: address outside the documentation ranges")
            for index, pattern in enumerate(patterns, 1):
                found += [f"{name}:{number}: private name (pattern {index})"] * len(pattern.findall(line))
        for number, address in rewritten_addresses(text) if patterns else ():
            for index, pattern in enumerate(patterns, 1):
                if pattern.search(address):
                    found.append(f"{name}:{number}: private name (pattern {index}), rewritten address")
        if any(pattern.search(name) for pattern in patterns):
            found.append(f"{name}: private name in the path")
        if found:
            counts[name] = len(found)
            if args.list:
                print("\n".join(found))
            if len(found) > allowed.get(name, 0):
                errors += found
                errors.append(f"{name}: {len(found)} matches, {allowed.get(name, 0)} allowed")

    if args.update:
        if not patterns:
            sys.exit("--update needs MATRIX_PRIVATE_NAMES")
        lowered = {name: min(n, counts[name]) for name, n in allowed.items() if name in counts}
        (ROOT / ALLOW).write_text(json.dumps(lowered, indent=2, sort_keys=True) + "\n")
    if errors:
        sys.exit("\n".join(errors))
    if not patterns:
        print("addresses in documents: ok; private names: SKIPPED, MATRIX_PRIVATE_NAMES is not set")
        return
    print(f"addresses in documents: ok; private names: ok ({len(counts)} files with allowances)")


if __name__ == "__main__":
    main()
