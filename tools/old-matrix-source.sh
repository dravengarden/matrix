#!/usr/bin/env bash
# Until retirement, even a mistaken merge to the protected ref must fail.
set -euo pipefail
old=444e09200ad6c651fee9cdd347ff187a660f1a10
ref=refs/heads/release/old-matrix
refuse() {
  echo "Old Matrix requires release/old-matrix at $old. Refusing missing, changed or new-line source." >&2
  exit 1
}
revision=${1:-$(git rev-parse --verify HEAD)}
[[ $revision == "$old" ]] || refuse
git fetch -q origin "$ref:refs/remotes/origin/release/old-matrix" || refuse
[[ $(git rev-parse --verify refs/remotes/origin/release/old-matrix) == "$old" ]] || refuse
