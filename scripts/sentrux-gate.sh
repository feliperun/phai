#!/usr/bin/env bash
# Run `sentrux gate .` from a git worktree too. The baseline (.sentrux/baseline.json) is
# gitignored, so a fresh worktree has none: copy it from the main checkout when missing.
#
# Usage: scripts/sentrux-gate.sh
set -euo pipefail

root="$(git rev-parse --show-toplevel)"
main="$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")"
baseline=".sentrux/baseline.json"

if [[ ! -f "$root/$baseline" ]]; then
  if [[ ! -f "$main/$baseline" ]]; then
    echo "no $baseline in $root or in the main checkout $main: run 'sentrux gate --save .' there" >&2
    exit 1
  fi
  cp "$main/$baseline" "$root/$baseline"
fi

cd "$root"
sentrux gate .
