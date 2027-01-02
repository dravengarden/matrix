"""The program files of a page, and what a file of one may be."""
import json
import re
import subprocess
from pathlib import Path

HERE = Path(__file__).parent
LIMIT = 25 * 1024 * 1024
TYPES = {
    ".js": ("application/javascript", "text/javascript"),
    ".css": ("text/css",),
    ".woff": ("font/woff",),
    ".woff2": ("font/woff2",),
    ".ttf": ("font/ttf",),
}
# The other fonts are packed already.
PACKABLE = (".js", ".css", ".ttf")
PACKED = "packed"


def origin(value):
    if not re.fullmatch(r"https://[a-z0-9]+(?:[.-][a-z0-9]+)*(?::[0-9]{1,5})?", value):
        raise ValueError("expected one HTTPS origin")
    return value


def files(page):
    folder = page / "assets"
    if folder.is_symlink():
        raise ValueError("unexpected assets link")
    for file in sorted(folder.iterdir()):
        if (file.is_symlink() or not file.is_file() or file.suffix not in TYPES
                or not re.fullmatch(r"[A-Za-z0-9_@.-]+-[A-Za-z0-9_-]{8,}\.[a-z0-9]+", file.name)
                or not 0 < file.stat().st_size <= LIMIT):
            raise ValueError(f"unexpected asset or size: {file}")
        yield file


def unpacked(paths):
    """The digest of what each packed file holds, or None if nothing can be read."""
    held = subprocess.run(["node", HERE / "unpack.mjs", str(LIMIT)], text=True, check=True,
                          input="".join(f"{path}\n" for path in paths), stdout=subprocess.PIPE).stdout
    return {Path(path): digest for path, digest in json.loads(held).items()}
