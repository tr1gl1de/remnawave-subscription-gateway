#!/usr/bin/env bash
# Validate the release bundle: compose config and nginx -t for both configs.
# Needs docker (compose v2). Uses a throwaway self-signed certificate in a temp dir.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
NGINX_IMAGE="${NGINX_IMAGE:-nginx:1.30}"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

echo "== docker compose config"
# The service's `env_file: .env` must exist, so validate a temp copy where .env is the example.
mkdir -p "$TMP/deploy"
cp "$ROOT/deploy/docker-compose.yml" "$TMP/deploy/docker-compose.yml"
cp "$ROOT/deploy/.env.example" "$TMP/deploy/.env"
docker compose -f "$TMP/deploy/docker-compose.yml" --env-file "$ROOT/deploy/.env.example" config -q
echo "ok: compose"

echo "== ready-to-copy example (docs/install): self-contained, image filled in"
EX="$ROOT/deploy/docker-compose.example.yml"
(cd "$TMP" && docker compose -f "$EX" config -q)
grep -Eq '^    image: ghcr\.io/tr1gl1de/remnawave-subscription-gateway:[0-9A-Za-z.-]+$' "$EX"
[ "$(grep -c CHANGE_ME_DB_PASSWORD "$EX" | tr -d ' ')" -ge 3 ] # comment + DATABASE_URL + POSTGRES_PASSWORD
echo "ok: example"

echo "== nginx example diffs are up to date (docs include them)"
"$ROOT/scripts/gen-nginx-diffs.sh" --check
echo "ok: diffs"

echo "== install.sh: shellcheck and offline tests"
if command -v shellcheck >/dev/null 2>&1; then
  shellcheck -x "$ROOT/deploy/install.sh" "$ROOT/tests/install/test_install.sh" "$ROOT/scripts/validate-deploy.sh" "$ROOT/scripts/gen-nginx-diffs.sh"
else
  docker run --rm -v "$ROOT:/mnt:ro" -w /mnt koalaman/shellcheck:stable -x deploy/install.sh tests/install/test_install.sh scripts/validate-deploy.sh scripts/gen-nginx-diffs.sh
fi
bash "$ROOT/tests/install/test_install.sh"
echo "ok: install.sh"

echo "== generating dummy certificate"
mkdir -p "$TMP/live/example.com"
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj "/CN=example.com" \
  -addext "subjectAltName=DNS:example.com,DNS:*.example.com" \
  -keyout "$TMP/live/example.com/privkey.pem" \
  -out "$TMP/live/example.com/fullchain.pem" 2>/dev/null
chmod -R a+rX "$TMP"

for mode in fail-open fail-closed; do
  echo "== nginx -t ($mode)"
  # Run as `nginx -t` with the config as conf.d/default.conf; upstreams are 127.0.0.1 so nothing needs DNS.
  docker run --rm \
    -v "$ROOT/deploy/nginx/$mode.conf:/etc/nginx/conf.d/default.conf:ro" \
    -v "$TMP/live/example.com:/etc/letsencrypt/live/example.com:ro" \
    "$NGINX_IMAGE" nginx -t
  echo "ok: $mode"
done

for f in before after; do
  echo "== nginx -t (upstream-json $f)"
  docker run --rm \
    -v "$ROOT/examples/remnawave/upstream-json/$f.conf:/etc/nginx/conf.d/default.conf:ro" \
    -v "$TMP/live/example.com:/etc/nginx/ssl/example.com:ro" \
    "$NGINX_IMAGE" nginx -t
  echo "ok: upstream-json $f"
done

echo "all checks passed"
