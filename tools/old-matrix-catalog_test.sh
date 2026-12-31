#!/usr/bin/env bash
set -euo pipefail
base=444e09200ad6c651fee9cdd347ff187a660f1a10
# Run in the pinned shell with the absolute path to the built plugin packer.
pack=${1:?expected plugin packer}
extension=$(bun -e 'import {PLUGIN_PACKAGE_EXTENSION} from "./tools/publish-plugin-release.ts"; console.log(PLUGIN_PACKAGE_EXTENSION)')
publisher=$PWD/tools/publish-plugin-release.ts
t=$(mktemp -d -p "$(bash tools/gate-tmpdir.sh)")
trap 'rm -rf -- "$t"' EXIT
merged=$(git rev-parse HEAD)
git clone -q --shared --bare . "$t/origin"
git -C "$t/origin" update-ref refs/heads/release/old-matrix "$base"
git clone -q --shared --no-checkout "$t/origin" "$t/work"
git -C "$t/work" checkout -q --detach "$base"
ssh-keygen -q -t ed25519 -N '' -f "$t/key"
fail=0
for rev in "$base" HEAD; do
  mkdir "$t/$rev"
  git archive "$rev" plugins | tar xf - -C "$t/$rev"
  for id in evals-cache claude-code claude-deepseek matrix-pi-anthropic; do
    out=$t/$rev/$id
    file=$out$extension
    "$pack" build "$t/$rev/plugins/$id" "$file"
    hash=$(sha256sum "$file" | cut -d' ' -f1)
    "$pack" set-artifact-url "$file" "$out.release.json" "https://example.org/plugin-artifacts/$hash/${file##*/}"
    host=()
    if [[ -e $out.hostbundle.json ]]; then
      host=("$out.hostbundle.json")
      python3 - "$t/$rev" "$id" <<'PY'
import hashlib, json, pathlib, sys
root, name = pathlib.Path(sys.argv[1]), sys.argv[2]
runtime = json.loads((root / "plugins" / name / "provider.json").read_text())["runtime"]
versions = {d["id"]: d["version"] for d in runtime["dependencies"]}
targets = []
for p in runtime["platforms"]:
    target = {key:p[key] for key in ("os","architecture")}
    target["components"] = []
    for component in p["private_components"]:
        cmd = component["command"]
        component["kind"] = component["kind"].replace("provider_", "agent_")
        path = root / "runtime" / (p["os"] + "-" + p["architecture"]) / cmd
        path.parent.mkdir(exist_ok=True, parents=True)
        path.write_bytes(b"inert test component")
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        target["components"].append(dict(component, version=versions[component["dependency"]],
            artifact_url=f"https://example.org/plugin-artifacts/{digest}/{cmd}",
            artifact_digest="sha256:"+digest, artifact_format="raw", probe={"args":[],"timeout_ms":1000}))
    targets.append(target)
(root / "bindings.json").write_text(json.dumps(targets))
PY
      "$pack" bind-runtime "$file" "$out.release.json" "$t/$rev/bindings.json"
    fi
    "$pack" sign "$file" "$out.release.json" "$t/key" "${host[@]}"
    "$pack" verify "$file" "$out.release.json" "$t/key.pub" "${host[@]}"
    for src in old merged; do
      catdir=$t/catalog-$rev-$id-$src
      if [[ $src == old && $id == evals-cache ]]; then
        # The old cross-root positive case still publishes a matching digest.
        catdir=$catdir/plugins/catalog
        legacy=$(dirname "$(dirname "$catdir")")/plugin-catalog
        mkdir -p "$legacy"
        cp "$out.release.json" "$legacy/$id-$(jq -r '.plugin_version + "-" + (.artifact_digest | split(":")[1])' "$out.release.json").release.json"
      fi
      cwd=$t/work
      if [[ $src == merged ]]; then git -C "$t/work" checkout -q --detach "$merged"; fi
      if (cd "$cwd" && bun "$publisher" "$id" "$catdir" "$t/key.pub" "$t/$rev") >"$t/log" 2>&1; then
        if [[ $src == merged || $id != evals-cache ]]; then
          echo "FAIL accepted $src/$rev/$id"; fail=1
        else test -f "$(find "$catdir" -name '*.release.json' -print -quit)"; echo "PASS allowed $src/$rev/$id"; fi
      elif [[ $src == old && $id == evals-cache ]] || ! grep -q 'release/old-matrix' "$t/log" || [[ -e $catdir ]]; then
        cat "$t/log"; exit 1
      else echo "PASS refused $src/$rev/$id"; fi
      git -C "$t/work" checkout -q --detach "$base"
    done
  done
done
# Check the whole allowlist against the frozen tree, independently of the
# publication code. Do not regenerate pins during a publication.
mkdir "$t/identities"
for descriptor in "$t/$base"/plugins/*/plugin.json; do
  id=$(basename "$(dirname "$descriptor")")
  "$pack" build "$(dirname "$descriptor")" "$t/identities/$id$extension"
done
python3 - "$t/identities" <<'PY'
import hashlib, json, pathlib, sys
actual = {}
for path in pathlib.Path(sys.argv[1]).glob("*.release.json"):
    record = json.loads(path.read_text())
    del record["artifact_url"], record["signature"]
    data = json.dumps(record, separators=(",", ":"), ensure_ascii=False).encode()
    actual[record["plugin_id"]] = hashlib.sha256(data).hexdigest()
if actual != json.loads(pathlib.Path("tools/old-matrix-releases.json").read_text()):
    sys.exit("legacy release inventory differs from the protected source")
print(f"{len(actual)} release identities verified")
PY

# Exercise the same source gate used before OVH transfer, without a host.
guard=$PWD/tools/old-matrix-source.sh
(cd "$t/work" && bash "$guard" "$base")
git -C "$t/origin" update-ref refs/heads/release/old-matrix "$merged"
for candidate in "$merged" "$base"; do
  if (cd "$t/work" && bash "$guard" "$candidate"); then
    echo "accepted a contaminated branch" >&2
    exit 1
  fi
done
git -C "$t/origin" update-ref -d refs/heads/release/old-matrix
if (cd "$t/work" && bash "$guard" "$base"); then
  echo "accepted a missing branch" >&2
  exit 1
fi
exit "$fail"
