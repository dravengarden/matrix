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
cat >>"$f" <<'RUST'

#[test]
#[ignore = "disposable guest only"]
fn guest_setup() -> Result<()> {
    ensure!(Path::new("/run/real-program-guest").is_file());
    prepare(&std::env::current_dir()?)?;
    Ok(())
}
RUST
cargo test --offline --locked -p service --test host --no-run --message-format=json >artifacts
cp target/debug/service "$out/service"
python3 - "$out" <<'PYTHON'
import json,sys,shutil
rows=(json.loads(line) for line in open('artifacts'))
exe, = [r['executable'] for r in rows if r.get('executable') and r['target']['name']=='host']
shutil.copy(exe, sys.argv[1]+'/prepare')
PYTHON
echo "$ref" > "$out/ref"
