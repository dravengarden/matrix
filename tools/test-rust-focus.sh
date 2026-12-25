#!/usr/bin/env bash
# test-rust-focus.sh <packages> [nextest filters and options], called by
#   just test-rust-focus runtime -E 'test(/session_actor::/)'
#   just test-rust-focus store,runtime inventory
# Like `just test-rust-filter`, but it builds the test programs of the named
# packages only. The compiled crates are those of the full graph, so nothing is
# compiled twice, whichever of the two runs first.
# Packages: names of the graph, or without "matrix-" / "matrix-server-"
# (store, runtime, machine, accounts ...), separated by commas.
# Every part of the filter must select a test in these packages, else it stops
# with exit 3 and runs nothing (FOCUS_PARTIAL=1: only says so). 0 tests is an
# error. The waiting ("clock") tests run on their own with 48 threads, as in the gate.
# Cargo prints "ignoring `resolver.feature-unification`" once: that is the metadata
# call of nextest, not the build.
set -euo pipefail
die() { echo "focus: $*" >&2; exit 3; }
[ $# -ge 1 ] && [[ $1 != -* ]] || die "usage: focus <package,package..> [nextest filters and options]"
top=$(git rev-parse --show-toplevel); cd "$top"
want=$1; shift
read -ra graph <<<"$(just --evaluate rust_test_args)"
read -ra run_env <<<"$(just --evaluate rust_test_env)"
clock=$(just --evaluate rust_clock_tests)
all=() rest=()
for ((i = 0; i < ${#graph[@]}; i++)); do
  if [ "${graph[i]}" = -p ]; then i=$((i + 1)); all+=("${graph[i]}"); else rest+=("${graph[i]}"); fi
done
pkgs=()
for w in ${want//,/ }; do
  hit=
  for n in "$w" "matrix-$w" "matrix-server-$w"; do
    for a in "${all[@]}"; do [ "$a" != "$n" ] || { hit=$a; break 2; }; done
  done
  [ -n "$hit" ] || die "no package \"$w\" in the test graph: ${all[*]}"
  pkgs+=("$hit")
done

# Split the arguments: filtersets, name filters, options.
sets=() names=() opts=() after=()
while (($#)); do
  case $1 in
    --) shift; after=("$@"); break ;;
    -E | --filterset | --filter-expr) [ $# -ge 2 ] || die "$1 needs a value"; sets+=("$2"); shift ;;
    --filterset=* | --filter-expr=*) sets+=("${1#*=}") ;;
    -E*) sets+=("${1#-E}") ;;
    -p | --package | -p?* | --package=* | --workspace | --all | --exclude | --exclude=* | --lib | --bins | --bin | --bin=* | --test | --test=* | --tests | --examples | --example | --example=* | --benches | --bench | --bench=* | --all-targets | -F | --features | --features=* | --all-features | --no-default-features | --release | -r | --cargo-profile | --cargo-profile=* | --target | --target=* | --target-dir | --target-dir=* | --no-run | --no-tests | --no-tests=* | --ignore-default-filter)
      die "$1 is not possible here: the packages are the first argument, the rest of the selection is the graph's" ;;
    -j | --test-threads | --retries | -P | --profile | --max-fail | --run-ignored | --status-level | --final-status-level | --failure-output | --success-output | --partition | --color | --stress-count | --stress-duration | --config-file | --flaky-result | --show-progress)
      [ $# -ge 2 ] || die "$1 needs a value"; opts+=("$1" "$2"); shift ;;
    -*) opts+=("$1") ;;
    *) names+=("$1") ;;
  esac
  shift
done
for a in "${after[@]}"; do [[ $a != -* ]] || die "no options after --: $a"; names+=("$a"); done
ignored=()
for ((i = 0; i < ${#opts[@]}; i++)); do
  case ${opts[i]} in --run-ignored) ignored=(--run-ignored "${opts[i + 1]}") ;; --run-ignored=*) ignored=("${opts[i]}") ;; esac
done

tmp=$(mktemp -d -p "${TMPDIR:-/tmp}" focus.XXXXXX); trap 'rm -rf -- "$tmp"' EXIT
sel=(-Z feature-unification --config 'resolver.feature-unification="workspace"')
for p in "${pkgs[@]}"; do sel+=(-p "$p"); done
sel+=("${rest[@]}")
nextest() { "${run_env[@]}" cargo nextest "$@"; }
count() { # count <list arguments>: how many tests they select (this also builds)
  nextest list --message-format json "${sel[@]}" "${ignored[@]}" "$@" >"$tmp/list.json" 2>"$tmp/err" || { cat "$tmp/err" >&2; return 1; }
  jq '[."rust-suites"[].testcases[]? | select(."filter-match".status == "matches")] | length' "$tmp/list.json"
}
s=$SECONDS
nextest list --message-format json "${sel[@]}" "${ignored[@]}" >"$tmp/built.json" || die "the build failed"
echo "focus: built ${pkgs[*]} in $((SECONDS - s))s" >&2

# Every part of the filter has to select something that was built.
python3 -I - "$tmp" "${#sets[@]}" "${sets[@]}" "${names[@]}" <<'P' >"$tmp/atoms"
import sys
n = int(sys.argv[2])
kinds = {"test", "package", "binary", "binary_id", "kind", "deps", "rdeps", "group", "platform"}
def atoms(s):
    i, out = 0, []
    while i < len(s):
        if s[i].isalpha() and (i == 0 or not (s[i - 1].isalnum() or s[i - 1] == "_")):
            j = i
            while j < len(s) and (s[j].isalnum() or s[j] == "_"): j += 1
            k = j
            while k < len(s) and s[k].isspace(): k += 1
            if s[i:j] in kinds and k < len(s) and s[k] == "(":
                k += 1
                while k < len(s) and s[k].isspace(): k += 1
                if k < len(s) and s[k] == "/":  # regex: ends at an unescaped slash
                    k += 1
                    while k < len(s) and s[k] != "/": k += 2 if s[k] == "\\" else 1
                while k < len(s) and s[k] != ")": k += 2 if s[k] == "\\" else 1
                out.append(" ".join(s[i:k + 1].split())); i = k + 1; continue
            i = j; continue
        i += 1
    return out
seen = []
for a in sys.argv[3:3 + n]:
    for x in atoms(a): seen.append("E\t" + x)
for a in sys.argv[3 + n:]: seen.append("N\t" + a)
print("\n".join(dict.fromkeys(seen)))
P
missing=0
while IFS=$'\t' read -r kind atom; do
  [ -n "$atom" ] || continue
  if [ "$kind" = E ]; then c=$(count -E "$atom" 2>"$tmp/e2") || c=error; else c=$(count -- "$atom" 2>"$tmp/e2") || c=error; fi
  if [ "$c" = error ]; then cat "$tmp/e2" >&2; c=0; fi
  if [ "$c" = 0 ]; then missing=1; echo "focus: NOTHING in ${pkgs[*]} matches: $atom" >&2; fi
done <"$tmp/atoms"
# The same names in packages that were not built: these tests do not run.
python3 -I - "$tmp/atoms" "${pkgs[*]}" "${all[*]}" <<'P' >&2
import json, os, re, subprocess, sys
built, every = set(sys.argv[2].split()), sys.argv[3].split()
rows = [l.rstrip("\n").split("\t", 1) for l in open(sys.argv[1]) if "\t" in l]
pats = []
for k, a in rows:
    if k == "E":
        m = re.fullmatch(r"test\s*\(\s*(.*?)\s*\)", a, re.S)
        if not m: continue
        a = m[1]
    if k == "E" and a.startswith("/"):
        try: pats.append((a, re.compile(a.strip("/")).search))
        except re.error: pass
    else:
        t = a.lstrip("~=#").strip("*") if k == "E" else a
        if t: pats.append((a, lambda s, t=t: t in s))
meta = json.loads(subprocess.run(["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"], stdout=subprocess.PIPE, check=True).stdout)
dirs = {p["name"]: os.path.dirname(p["manifest_path"]) for p in meta["packages"]}
found = {}
for p in every:
    if p in built or p not in dirs: continue
    for sub in ("src", "tests"):
        for d, _, fs in os.walk(os.path.join(dirs[p], sub)):
            for f in fs:
                if not f.endswith(".rs"): continue
                rel = os.path.relpath(os.path.join(d, f), os.path.join(dirs[p], sub))[:-3].split(os.sep)
                if rel[-1] in ("mod", "lib", "main"): rel.pop()
                text = open(os.path.join(d, f), errors="replace").read()
                for m in re.finditer(r"#\[(?:tokio::)?test\b[^\n]*\n(?:\s*(?:#\[[^\n]*|//[^\n]*)\n)*\s*(?:pub(?:\([^)]*\))? )?(?:async )?fn (\w+)", text):
                    for base in (rel, rel + ["tests"]):
                        name = "::".join(base + [m[1]])
                        for a, hit in pats:
                            if hit(name): found.setdefault((p, a), set()).add(m[1])
for (p, a), t in sorted(found.items()):
    print(f"focus: NOT BUILT, NOT RUN: about {len(t)} tests in {p} also match {a} (e.g. {sorted(t)[0]})")
P
if [ "$missing" = 1 ] && [ -z "${FOCUS_PARTIAL-}" ]; then
  die "refused, no test was run. Name the package that holds these tests first (or FOCUS_PARTIAL=1)"
fi

# The user's filtersets are alternatives; both halves keep the name filters.
expr="all()"
if ((${#sets[@]})); then expr=; for e in "${sets[@]}"; do expr="${expr:+$expr | }($e)"; done; fi
pat=(); [ ${#names[@]} = 0 ] || pat=(-- "${names[@]}")
total=$(count -E "$expr" "${pat[@]}")
slow=0
if [[ " ${pkgs[*]} " == *" matrix-server-runtime "* ]]; then slow=$(count -E "($expr) & ($clock)" "${pat[@]}"); fi
quick=$((total - slow))
echo "focus: $total tests selected in ${pkgs[*]} ($slow clock tests); no other package was built" >&2
[ "$total" -gt 0 ] || die "0 tests selected: this is not a pass"
rc=0
half() { # half <filterset> <options>
  local e=$1; shift
  nextest run "${sel[@]}" --no-tests=fail "$@" -E "$e" "${pat[@]}" || rc=$?
}
if [ "$slow" = 0 ]; then half "$expr" "${opts[@]}"
else
  threads=(--test-threads 48)
  for o in "${opts[@]}"; do case $o in -j | -j?* | --test-threads | --test-threads=* | --jobs | --jobs=*) threads=() ;; esac; done
  half "($expr) & ($clock)" "${threads[@]}" "${opts[@]}"
  if [ "$quick" -gt 0 ] && { [ $rc = 0 ] || [[ " ${opts[*]} " == *" --no-fail-fast "* ]]; }; then half "($expr) & not ($clock)" "${opts[@]}"; fi
fi
if [ $rc = 0 ]; then echo "focus: passed, $total tests of ${pkgs[*]}" >&2; else echo "focus: FAILED (exit $rc)" >&2; fi
exit $rc
