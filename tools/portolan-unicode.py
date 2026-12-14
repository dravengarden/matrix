"""Generate NFC quick checks without changing the retained worker dependency lock."""
import unicodedata as u
from pathlib import Path

with Path("src/portolan/compiler/nfc.txt").open("w") as out:
    print("# Unicode", u.unidata_version, file=out)
    composed = set()
    marks = set()
    pairs = set()
    for i in range(0x110000):
        c = chr(i)
        if u.normalize("NFC", c) != c:
            print(i, file=out)
        elif u.combining(c):
            print(i, u.combining(c), file=out)
        pair = u.decomposition(c).split()
        if len(pair) == 2 and not pair[0].startswith("<"):
            a, b = (int(v, 16) for v in pair)
            if u.normalize("NFC", chr(a) + chr(b)) == c:
                pairs.add((a, b))
                composed.add(i)
                marks.add(b)
    # A lower combining class may compose with the base inside an
    # already composed starter, e.g. e-acute followed by dot below.
    for a in composed:
        for b in marks:
            text = chr(a) + chr(b)
            if u.normalize("NFC", text) != text:
                pairs.add((a, b))
    for a, b in sorted(pairs):
        print(a, b, 0, file=out)
