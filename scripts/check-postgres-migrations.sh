#!/usr/bin/env bash
# Apply schema/postgres/001..<last> twice on a throwaway Postgres cluster and
# SELECT from every view. Proves the files are valid Postgres and idempotent.
# The cluster lives in a temporary directory and is stopped on exit.
#
# Usage: scripts/check-postgres-migrations.sh <last-prefix>   (e.g. 006)
# Finds initdb through PHAI_TEST_PG_BIN, then PATH, then `pg_config --bindir`.
set -euo pipefail

# macOS refuses to start postgres with an unset or invalid locale
# ("postmaster became multithreaded during startup").
export LC_ALL=C
export PGOPTIONS="-c client_min_messages=warning"

last="${1:?usage: $0 <last-prefix, e.g. 006>}"
root="$(cd "$(dirname "$0")/.." && pwd)"

bindir=""
if [[ -n "${PHAI_TEST_PG_BIN:-}" && -x "${PHAI_TEST_PG_BIN}/initdb" ]]; then
  bindir="$PHAI_TEST_PG_BIN"
elif command -v initdb >/dev/null 2>&1; then
  bindir="$(dirname "$(command -v initdb)")"
elif command -v pg_config >/dev/null 2>&1 && [[ -x "$(pg_config --bindir)/initdb" ]]; then
  bindir="$(pg_config --bindir)"
else
  echo "initdb not found: set PHAI_TEST_PG_BIN, put it on PATH, or install pg_config" >&2
  exit 1
fi

work="$(mktemp -d)"
port="$(( 20000 + RANDOM % 20000 ))"
cleanup() {
  "$bindir/pg_ctl" -D "$work/data" -m immediate stop >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT

"$bindir/initdb" -D "$work/data" -U postgres -A trust --no-sync --no-locale -E UTF8 >/dev/null
if ! "$bindir/pg_ctl" -D "$work/data" -l "$work/log" -w \
  -o "-p $port -k $work -c listen_addresses=''" start >/dev/null; then
  cat "$work/log" >&2
  exit 1
fi
psql=("$bindir/psql" -h "$work" -p "$port" -U postgres -X -q -v ON_ERROR_STOP=1)
"${psql[@]}" -d postgres -c "CREATE DATABASE phai_check"

files=()
for file in "$root"/schema/postgres/[0-9][0-9][0-9]_*.sql; do
  prefix="$(basename "$file")"
  prefix="${prefix%%_*}"
  if (( 10#$prefix <= 10#$last )); then files+=("$file"); fi
done
if (( ${#files[@]} == 0 )); then
  echo "no schema/postgres migration up to $last" >&2
  exit 1
fi

for pass in 1 2; do
  for file in "${files[@]}"; do
    if ! "${psql[@]}" -d phai_check -f "$file" >/dev/null; then
      echo "pass $pass failed on $(basename "$file")" >&2
      exit 1
    fi
  done
done

views="$("${psql[@]}" -d phai_check -At -c \
  "SELECT quote_ident(viewname) FROM pg_views WHERE schemaname = 'public' ORDER BY 1")"
for view in $views; do
  "${psql[@]}" -d phai_check -c "SELECT * FROM $view LIMIT 1" >/dev/null
done
echo "applied ${#files[@]} migrations twice; $(wc -w <<<"$views" | tr -d ' ') views answer SELECT"
