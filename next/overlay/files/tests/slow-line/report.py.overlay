"""report.py BEFORE/rows.jsonl AFTER/rows.jsonl: medians of two runs side by side.

Each cell reads "before -> after". Times are milliseconds, the rest are counts
and bytes on the line. A case that only one of the runs has shows a dash."""

import json
import statistics
import sys

SKIP = {"line", "kind", "round", "name"}


def rows(path):
    found = {}
    with open(path, encoding="utf-8") as file:
        for text in file:
            row = json.loads(text)
            case = found.setdefault((row["line"], row["kind"], row["name"]), {})
            for field, value in row.items():
                if field not in SKIP and isinstance(value, (int, float)):
                    case.setdefault(field, []).append(value)
    return found


def middle(case, field):
    values = case.get(field)
    return "-" if not values else f"{statistics.median(values):.0f}"


def main():
    before, after = rows(sys.argv[1]), rows(sys.argv[2])
    print("| line | page | case | measured | before | after |\n|---|---|---|---|---|---|")
    for key in dict.fromkeys([*before, *after]):
        old, new = before.get(key, {}), after.get(key, {})
        for field in dict.fromkeys([*old, *new]):
            print(f"| {' | '.join(key)} | {field} | {middle(old, field)} | {middle(new, field)} |")


if __name__ == "__main__":
    main()
