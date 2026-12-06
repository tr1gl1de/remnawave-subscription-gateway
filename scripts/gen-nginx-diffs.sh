#!/usr/bin/env bash
# Generate (or with --check verify) the unified diffs shown in docs/install/docker-compose*.md:
# examples/remnawave/before/nginx.conf -> examples/remnawave/after/remnawave/nginx.fail-{open,closed}.conf
# examples/remnawave/upstream-json/before.conf -> after.conf (the common `upstream json` setup)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
EX="$ROOT/examples/remnawave"
status=0

gen() { # out before after
  local out="$1" new
  new="$(mktemp)"
  # diff exits 1 when the files differ; that is the expected case.
  diff -u --label a/nginx.conf --label b/nginx.conf "$2" "$3" >"$new" || [ $? -eq 1 ]
  if [ "${1:-}" = --check ]; then
    if ! cmp -s "$new" "$out"; then
      echo "stale: ${out#"$ROOT"/} (run scripts/gen-nginx-diffs.sh)" >&2
      status=1
    fi
    rm -f "$new"
  else
    mv "$new" "$out"
    chmod 644 "$out"
  fi
}

for mode in fail-open fail-closed; do
  gen "$EX/nginx.$mode.diff" "$EX/before/nginx.conf" "$EX/after/remnawave/nginx.$mode.conf"
done
gen "$EX/upstream-json/nginx.diff" "$EX/upstream-json/before.conf" "$EX/upstream-json/after.conf"
exit "$status"
