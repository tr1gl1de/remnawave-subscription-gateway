#!/usr/bin/env bash
# Generate (or with --check verify) the unified diffs shown in docs/install/docker-compose*.md:
# examples/remnawave/before/nginx.conf -> examples/remnawave/after/remnawave/nginx.fail-{open,closed}.conf
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
EX="$ROOT/examples/remnawave"
status=0

for mode in fail-open fail-closed; do
  out="$EX/nginx.$mode.diff"
  new="$(mktemp)"
  # diff exits 1 when the files differ; that is the expected case.
  diff -u --label a/nginx.conf --label b/nginx.conf "$EX/before/nginx.conf" "$EX/after/remnawave/nginx.$mode.conf" >"$new" || [ $? -eq 1 ]
  if [ "${1:-}" = --check ]; then
    if ! cmp -s "$new" "$out"; then
      echo "stale: examples/remnawave/nginx.$mode.diff (run scripts/gen-nginx-diffs.sh)" >&2
      status=1
    fi
    rm -f "$new"
  else
    mv "$new" "$out"
    chmod 644 "$out"
  fi
done
exit "$status"
