"""Keep one list per generation, so a page never accumulates its entire ancestry."""
import json
import shutil

from .publish import files

HISTORY = ".bundle-history"


def retain(output, earlier):
    current = sorted(file.name for file in files(output))
    generations = [current]
    for page in earlier:
        if len(generations) >= 31:
            break
        source = {file.name: file for file in files(page)}
        index = page / HISTORY
        # Before this switch a page had no index. Keep its whole set once.
        older = json.loads(index.read_text()) if index.exists() else [sorted(source)]
        for names in older:
            if len(generations) >= 31:
                break
            for name in names:
                file = source[name]
                target = output / "assets" / name
                if not target.exists():
                    shutil.copyfile(file, target)
                elif file.read_bytes() != target.read_bytes():
                    raise ValueError(f"two contents for {name}")
            if names not in generations:
                generations.append(names)
    output.chmod(0o755)
    (output / HISTORY).write_text(json.dumps(generations, separators=(",", ":")))
