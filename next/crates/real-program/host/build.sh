# From the repository root in the development shell. No host process runs here.
set -euo pipefail
ref=$(git rev-parse "$1^{commit}")
out=$(realpath "$2")
p=$PWD/next/crates/real-program
work=$(mktemp -d -p "$(bash tools/gate-tmpdir.sh)")
trap 'rm -rf "$work"' EXIT
git archive "$ref" next | tar -x -C "$work"
touch "$work/next/.guest-copy"
python3 "$p/instrument.py" "$work/next"
cd "$work/next"
# Reuse the host's own synthetic account, catalog and person setup.
f=crates/service/tests/join/websocket.rs
sed -i 's/Command::new(BIN)/Command::new("\/etc\/as-service")/;s/day_ms \/ 1000 + 300/day_ms \/ 1000 + 1800/;s/"cwd":"\/"/"cwd":"\/run\/user\/1000\/story\/workspace"/;s/"generation":"build"/"generation":"fixture"/' "$f"
sed -i 's/"service.invalid"/"svc-11111111111111111111111111111111"/' crates/service/tests/host.rs
# Keep the signed Machine generation separate from the host catalog pin.
python3 - "$f" <<'PYTHON'
from pathlib import Path
import sys
path = Path(sys.argv[1])
text = path.read_text()
marker = '    let manifest = dir.join("manifest.json");'
assert text.count(marker) == 1
setup = []
for provider in ("codex", "antigravity"):
    setup.append(f'    if provider == "{provider}" {{')
    source = f'../../../../plugins/{provider}/manifest.json'
    setup.append(f'        fs::write(dir.join("manifest.json"), include_bytes!("{source}"))?;')
    setup.append('        cfg["plugins"][1]["effects"] = json!({"start_worker":"lookup","login":"never_repeat"});')
    setup.append('    }')
text = text.replace('    fs::write(manifest, plugin.to_string())?;', '    if provider == "fixture" { fs::write(manifest, plugin.to_string())?; }')
path.write_text(text.replace(marker, "\n".join([*setup,marker])))
PYTHON
cat >>"$f" <<'RUST'

#[test]
#[ignore = "disposable guest only"]
fn guest_setup() -> Result<()> {
    ensure!(Path::new("/run/real-program-guest").is_file());
    let provider = std::env::var("GUEST_PROVIDER").unwrap_or_else(|_| "fixture".into());
    ensure!(matches!(provider.as_str(), "fixture" | "codex" | "antigravity"));
    prepare_for(&std::env::current_dir()?, &provider)?;
    Ok(())
}
RUST
cargo test --offline --locked -p service --test host --no-run --message-format=json-render-diagnostics >artifacts
cp target/debug/service "$out/service"
python3 - "$out" <<'PYTHON'
import json,sys,shutil
rows=(json.loads(line) for line in open('artifacts'))
exe, = [r['executable'] for r in rows if r.get('executable') and r['target']['name']=='host']
shutil.copy(exe, sys.argv[1]+'/prepare')
PYTHON
echo "$ref" > "$out/ref"
