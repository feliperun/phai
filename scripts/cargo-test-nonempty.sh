#!/usr/bin/env bash
# Run `cargo test <args>` and fail when no test ran: a name filter that matches
# nothing passes with "0 passed", which would hide a missing or renamed test.
#
# Usage: scripts/cargo-test-nonempty.sh -p phai-core --features test-support postgres_store
set -euo pipefail

log="$(mktemp)"
trap 'rm -f "$log"' EXIT

cargo test "$@" 2>&1 | tee "$log"

passed="$(sed -n 's/^test result: [a-z]*\. \([0-9][0-9]*\) passed.*/\1/p' "$log" \
  | awk '{ total += $1 } END { print total + 0 }')"
if (( passed == 0 )); then
  echo "no test ran for: cargo test $*" >&2
  exit 1
fi
echo "$passed tests ran"
