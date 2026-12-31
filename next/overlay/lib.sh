# Shared by compose, split and check. Works on Git objects alone: no ref, no
# hook, no checkout. Callers test exit codes, so nothing here relies on errexit.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
cd "$(git -C "$here" rev-parse --show-toplevel)"
index=$(mktemp -u)
trap 'rm -f "$index" "$index.lock"' EXIT
staged() { GIT_INDEX_FILE=$index git "$@"; }

# The tree $1 without its entry $2.
without() { git ls-tree -z "$1" | { grep -zvP "\t\Q$2\E$" || true; } | git mktree -z; }

# The tree of a commit without next/: everything the old system is built from.
old_tree() { without "$1^{tree}" next; }

# The tree $1 with the overlay files of commit $2 laid over it. They are stored
# as NAME.overlay, so no tool takes one for a manifest, a page or a source.
overlaid() {
  staged read-tree "$1" &&
    git ls-tree -r -z "$2:next/overlay/files" | sed -z 's/\.overlay$//' | staged update-index -z --index-info &&
    staged write-tree
}

# Does commit $2 hold main itself, as commit $1 knows it? Then its files are the
# old ones. A commit of the new system has next/ without next/overlay.
holds_main() {
  local commit
  if git cat-file -e "$2:next/overlay" 2>/dev/null; then return 0; fi
  for commit in $(git merge-base --all "$1" "$2"); do
    if git cat-file -e "$commit:next/overlay" 2>/dev/null; then return 0; fi
  done
  return 1
}

# The tree $1 with the tree $2 as its next/.
with_next() { { git ls-tree -z "$1" && printf '040000 tree %s\tnext\0' "$2"; } | git mktree -z; }

# Prints the tree of the new system at commit $1. On a conflict it names the
# files, prints a tree that holds the marks and returns 1.
composed_tree() {
  local base old over merged next status=0
  base=$(old_tree "$(git show "$1:next/overlay/old")") && old=$(old_tree "$1") &&
    over=$(overlaid "$base" "$1") && next=$(without "$1:next" overlay) || return 2
  # An old file that changed after the overlay was cut keeps both changes.
  merged=$(git -c merge.renames=false merge-tree --write-tree --merge-base="$base" "$old" "$over") || status=$?
  ((status <= 1)) || return 2
  if ((status)); then sed 1d <<<"$merged" >&2; fi
  with_next "${merged%%$'\n'*}" "$next" || return 2
  return "$status"
}

# The commit of the new system at commit $1. It continues the line of the new
# system, so branches of that line merge without meeting the old files. It
# depends on its source alone: every host makes the same commit.
composed() {
  local tree line status=0 date
  line=$(git show "$1:next/overlay/new") || return 2
  tree=$(composed_tree "$1") || status=$?
  ((status <= 1)) || return 2
  if [[ $tree == "$(git rev-parse "$line^{tree}")" ]]; then echo "$line"; return; fi
  date="$(git show -s --format=%ct "$1") +0000"
  GIT_AUTHOR_NAME=matrix GIT_AUTHOR_EMAIL=matrix@localhost GIT_AUTHOR_DATE=$date \
    GIT_COMMITTER_NAME=matrix GIT_COMMITTER_EMAIL=matrix@localhost GIT_COMMITTER_DATE=$date \
    git commit-tree "$tree" -p "$line" -m "New system composed from $1" || return 2
  return "$status"
}
