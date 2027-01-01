#!/usr/bin/env bash
# Run with the checkout-git store path.
set -euo pipefail
checkout=${1:?}
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
cd "$root"
export HOME="$root" GIT_CONFIG_NOSYSTEM=1
git init -q source
cd source
git config user.name Test
git config user.email fixture@example.invalid
echo test >file
echo 'file filter=custom' >.gitattributes
git add .
git commit -qm initial
cat >"$root/marker" <<'SCRIPT'
#!/bin/sh
echo called >>"$HOME/log"
SCRIPT
chmod +x "$root/marker"
cp "$root/marker" .git/hooks/post-checkout
git config core.fsmonitor "$root/marker"
git config filter.custom.smudge "$root/marker"
git config filter.custom.clean "$root/marker"
"$checkout" worktree add -qb parent ../parent HEAD
"$checkout" -C ../parent worktree add -qb child ../child HEAD
test ! -e "$root/log"
cmp file ../child/file
echo changed >../parent/file
stash=$("$checkout" -C ../parent stash create)
"$checkout" -C ../child stash apply --index "$stash"
cmp ../parent/file ../child/file
test ! -e "$root/log"
git remote add other https://example.invalid/project
test "$("$checkout" remote)" = other
mkfifo .git/blocked
mv .git/config .git/saved
mv .git/blocked .git/config
status=0
timeout 29 "$checkout" status || status=$?
test "$status" = 124
test "$SECONDS" -lt 29

# Match git_transport's -C invocation. Block before Git reads any remote.
# The parent must see a retryable diagnostic before its own deadline.
start=$SECONDS
status=0
timeout 49 "$checkout" -C "$PWD" fetch --no-recurse-submodules origin HEAD 2>reason || status=$?
elapsed=$((SECONDS - start))
echo "fetch status $status after ${elapsed}s: $(cat reason)"
test "$status" = 124
test "$elapsed" -gt 30
test "$elapsed" -lt 49
grep -F 'git timed out in' reason
