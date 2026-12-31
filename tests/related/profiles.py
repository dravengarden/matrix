"""Read the compact related-links store without importing another checkout."""

import gzip
import json
import re
from compact import recorder


class Profiles(list):
    """Keep compact ranges compressed until they intersect a changed line."""

    def __init__(self):
        super().__init__()
        self.stores = {}
        self.indexes = {}
        self.seconds = {}

    def load(self, path, raw=None):
        data = json.loads(gzip.decompress(path.read_bytes() if raw is None else raw))
        tree = data["revision"]
        if not re.fullmatch("[0-9a-f]{40}", tree) or tree in self.stores:
            raise ValueError(f"invalid or duplicate profile revision in {path}")
        if not data["files"] or not data["cases"]:
            raise ValueError(f"empty profile in {path}")
        self.stores[tree] = data
        self.indexes[tree] = recorder.decode(data)

    def cases_for(self, tree, index):
        data = self.stores[tree]
        cases = data["cases"]
        result = []
        last = -1
        if index < 0 or index >= len(data["sets"]):
            raise ValueError("invalid profile set")
        for token in data["sets"][index].split():
            run = token.startswith("x")
            n = int(token.removeprefix("x"))
            if n < 1 or last + n >= len(cases):
                raise ValueError("invalid profile case index")
            result.extend(cases[last + 1 : last + n + 1] if run else [cases[last + n]])
            last += n
        return result

    def matches(self, tree, path, ranges):
        data = self.stores.get(tree)
        if not data:
            return
        rows = data["files"].get(path, ())
        # Nested JS functions belong to their own cases. On a declaration
        # boundary include the enclosing function as well.
        touched = set()
        for start, count in ranges:
            for line in range(start, start + count):
                for row in sorted(
                    (r for r in rows if r[0] <= line <= r[0] + r[1]), key=lambda r: r[1]
                ):
                    touched.add(tuple(row))
                    if row[0] < line < row[0] + row[1]:
                        break
        for first, width, index, *title in sorted(touched):
            for case in self.cases_for(tree, index):
                seconds = data.get("facts", {}).get(case, {}).get("seconds")
                if isinstance(seconds, (float, int)) and seconds > 0:
                    self.seconds[case] = seconds
                yield dict(
                    compressed=True,
                    input=path,
                    tree=tree,
                    first=first,
                    last=first + width,
                    case=case,
                    proof="related-links execution " + " ".join(title),
                )
