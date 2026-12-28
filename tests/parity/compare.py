"""Count changed RGB pixels at native CSS resolution, keeping raw evidence."""
import subprocess
import sys
from pathlib import Path

root = Path(sys.argv[1])
rows = []
for old in root.glob("*-old.png"):
    name = old.name[:-8]
    new = root / (name + "-new.png")
    diff = root / (name + "-diff.png")
    result = subprocess.run(["magick","compare","-metric","AE",old,new,diff],capture_output=True,text=True)
    if result.returncode not in (0,1):
        raise RuntimeError(result.stderr)
    count = int(float(result.stderr.split()[0]))
    area = int(subprocess.check_output(["magick","identify","-format","%[fx:w*h]",old]))
    rows.append((100*count/area,name,count))
table = ["# Screen comparison", "", "Changed RGB pixels, sorted by share of the viewport.", "", "| Screen | % | Pixels | Pictures |","|---|---:|---:|---|"]
for fraction,name,count in sorted(rows,reverse=True):
    links = " ".join(f"[{kind}]({root.name}/{name}-{kind}.png)" for kind in ("old","new","diff"))
    table.append(f"| {name} | {fraction:.4f} | {count} | {links} |")
root.with_suffix(".md").write_text("\n".join(table)+"\n")
print(len(rows),"pairs")
