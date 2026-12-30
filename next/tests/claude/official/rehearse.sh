#!/usr/bin/env bash
# Rehearse the whole run with fakes, on a build host.
#   rehearse.sh BUNDLE NODE OUT VARIANT
# NODE is an unaltered node program from its publisher. It shows that a foreign
# program finds its libraries in the guest. The official CLI has no place here.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd) bundle=$1 node=$2 out=$3 VARIANT=$4
mkdir -p "$out"
work=$(mktemp -d); trap 'rm -rf -- "$work"' EXIT
r=$work/runtime
mkdir -p "$r"/{provider_cli-claude/content/package,provider_adapter-claude/content/bin,acp_runtime-node}
install -m 755 "$here/fake.py" "$r/provider_cli-claude/content/package/claude"
install -m 755 "$here/fake.py" "$r/provider_adapter-claude/content/bin/claude-agent-acp"
install -m 755 "$node" "$r/acp_runtime-node/bin"
echo '{}' > "$r/metadata.json"
# STRICT=1 stands for the package of the new service.
[ -z "${STRICT-}" ] || install -D /dev/null "$r/provider_adapter-claude/content/app/one-turn.mjs"
# As installed: only its owner may read it.
chmod -R go-rwx "$r"
sudo env "PATH=$PATH" VARIANT="$VARIANT" CONTROL="${CONTROL-}" QUIET="${QUIET-5}" bash "$bundle/host.sh" "$bundle" "$r" "$work/scratch" "$out" "${@:5}"
