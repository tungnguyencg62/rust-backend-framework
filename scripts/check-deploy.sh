#!/usr/bin/env bash
# Checks the production setup of the template on this machine: generates a
# project, builds its image with this checkout of the framework, starts
# deploy/docker-compose.yml (without cloudflared: requests carry the
# CF-Connecting-IP header Cloudflare would add), and checks routing, blocked
# paths, client IPs, per-user limits, push, CLI, JSON errors and shutdown.
#
#   bash scripts/check-deploy.sh            # everything removed afterwards
#   bash scripts/check-deploy.sh --keep     # keep /tmp/fw-deploy-check and the containers
#
# Needs Docker with BuildKit, cargo-generate, jq, openssl, and the ports
# 18080 (Caddy), 18025 (Mailpit) and 9988 (fake FCM). The first image build
# downloads and compiles every dependency: count 10 minutes or more.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
# Outside the repository: cargo-generate adds projects created inside a
# Cargo workspace to that workspace.
out=${DEPLOY_CHECK_DIR:-/tmp/fw-deploy-check}
name=deploy-check
project="$out/$name"
keep=false
[ "${1:-}" = "--keep" ] && keep=true

for tool in docker cargo-generate jq openssl curl; do
    command -v "$tool" >/dev/null || { echo "missing tool: $tool" >&2; exit 1; }
done

compose() {
    docker compose -f "$project/deploy/docker-compose.yml" -f "$out/check.override.yml" "$@"
}

fcm_pid=
failures=0
cleanup() {
    status=$?
    [ -n "$fcm_pid" ] && kill "$fcm_pid" 2>/dev/null || true
    if $keep; then
        echo "Kept: $project and its containers (docker compose -f $project/deploy/docker-compose.yml -f $out/check.override.yml ps)"
    elif [ -d "$project" ]; then
        compose down -v --remove-orphans >/dev/null 2>&1 || true
        docker image rm "$name:latest" >/dev/null 2>&1 || true
        rm -rf "$out"
    fi
    exit "$status"
}
trap cleanup EXIT

pass() { echo "  ok   $*"; }
fail() { echo "  FAIL $*" >&2; failures=$((failures + 1)); }
check() { # description, expected, actual
    if [ "$2" = "$3" ]; then pass "$1"; else fail "$1: expected '$2', got '$3'"; fi
}

echo "== project"
case "$out" in "$root"|"$root"/*) echo "DEPLOY_CHECK_DIR must be outside $root" >&2; exit 1 ;; esac
rm -rf "$out"
mkdir -p "$out"
cargo generate --path "$root/template" --name "$name" --destination "$out" --vcs none --silent >/dev/null
# This checkout of the framework instead of the git tag, inside the build
# context so that the image can be built without pushing anything.
mkdir -p "$project/.fw-local"
tar -C "$root" --exclude=./target --exclude=./.git --exclude=./examples --exclude=./template \
    -cf - . | tar -C "$project/.fw-local" -xf -
sed -i "s#^fw = { git = \"[^\"]*\", tag = \"[^\"]*\",#fw = { path = \".fw-local/crates/fw\",#" "$project/Cargo.toml"
grep -q 'path = ".fw-local/crates/fw"' "$project/Cargo.toml" || { echo "cannot point fw at the local copy" >&2; exit 1; }
# Path dependencies inside a workspace's directory become its members: keep
# the copy in its own workspace.
sed -i 's#^members = \[\(.*\)\]$#members = [\1]\nexclude = [".fw-local"]#' "$project/Cargo.toml"
grep -q '^exclude = \[".fw-local"\]' "$project/Cargo.toml" || { echo "cannot exclude .fw-local" >&2; exit 1; }

echo "== deploy/.env"
(cd "$project" && bash scripts/init-env.sh deploy/.env >/dev/null)
set_env() { sed -i "s#^$1=.*#$1=$2#" "$project/deploy/.env"; }
set_env API_DOMAIN api.check.local
set_env COMPOSE_PROFILES ""          # no cloudflared
set_env CADDY_LOCAL_PORT 18080
set_env AUTH_SITE_URL https://check.local
set_env SMTP_HOST mailpit
set_env SMTP_PORT 1025
set_env SMTP_SENDER_EMAIL no-reply@check.local
set_env PUSH_FCM_CREDENTIALS_FILE /run/secrets/firebase-service-account.json
check "secret files never enter the build context" "yes" \
    "$(grep -qx 'secrets/' "$project/.dockerignore" && grep -qx 'deploy/.env' "$project/.dockerignore" && echo yes)"

# A throwaway Firebase service account pointing at the fake FCM on the host.
openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out "$out/key.pem" 2>/dev/null
jq -n --rawfile key "$out/key.pem" \
    '{type: "service_account", project_id: "check-project", private_key: $key,
      client_email: "check@check-project.iam.gserviceaccount.com",
      token_uri: "http://host.docker.internal:9988/token"}' > "$project/secrets/firebase-service-account.json"
rm "$out/key.pem"
chmod 644 "$project/secrets/firebase-service-account.json"   # readable by uid 65532 in the container

# What only this check adds: Mailpit as SMTP server, the fake FCM endpoint.
cat > "$out/check.override.yml" <<'EOF'
services:
  mailpit:
    image: axllent/mailpit:v1.34.1
    ports: ["127.0.0.1:18025:8025"]
  app:
    environment:
      PUSH_FCM_ENDPOINT: http://host.docker.internal:9988
    extra_hosts: ["host.docker.internal:host-gateway"]
EOF

echo "== image (first build: 10 minutes or more)"
cargo build --quiet --manifest-path "$root/Cargo.toml" -p fw-e2e --bin fake-fcm
DOCKER_BUILDKIT=1 compose build app
user=$(docker image inspect --format '{{.Config.User}}' "$name:latest")
check "image runs as a non-root user" "nonroot" "$user"
size=$(docker image inspect --format '{{.Size}}' "$name:latest")
echo "  info image size $((size / 1024 / 1024)) MB"

echo "== stack"
"$root/target/debug/fake-fcm" 0.0.0.0:9988 > "$out/fake-fcm.log" 2>&1 &
fcm_pid=$!
compose up -d --wait
api=http://127.0.0.1:18080
mail=http://127.0.0.1:18025
for i in $(seq 1 60); do
    curl -sf -o /dev/null "$api/ready" && break
    [ "$i" = 60 ] && { echo "not ready through Caddy" >&2; compose logs app | tail -20; exit 1; }
    sleep 1
done
check "app is ready through Caddy" "ready" "$(curl -s "$api/ready" | jq -r .status)"
check "app container is healthy (app healthcheck)" "healthy" \
    "$(docker inspect --format '{{.State.Health.Status}}' "$(compose ps -q app)")"

echo "== only Caddy (and Mailpit of this check) publish ports"
published=$(compose ps --format json | jq -rs 'map(select(.Publishers != null and ([.Publishers[] | select(.PublishedPort > 0)] | length) > 0) | .Service) | sort | join(",")')
check "published services" "caddy,mailpit" "$published"

echo "== routing and blocked paths"
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }
check "/docs is off in production" "404" "$(code "$api/docs/")"
check "/openapi.json is off" "404" "$(code "$api/openapi.json")"
check "GoTrue admin API is blocked" "404" "$(code "$api/auth/v1/admin/users")"
check "Centrifugo server API is not exposed" "404" "$(code -X POST "$api/api/info")"
check "unknown path answers JSON" "not_found" "$(curl -s "$api/nope" | jq -r .error.code)"
check "GoTrue through /auth/v1" "GoTrue" "$(curl -s "$api/auth/v1/health" | jq -r .name)"
ws=$(curl -s -o /dev/null -w '%{http_code}' --max-time 3 -H 'Connection: Upgrade' -H 'Upgrade: websocket' \
    -H 'Sec-WebSocket-Version: 13' -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' "$api/connection/websocket" || true)
check "WebSocket upgrade through /connection/websocket" "101" "$ws"

echo "== sign-up with email confirmation (SMTP: Mailpit)"
j='content-type: application/json'
signup() { # email, client ip
    curl -s -X POST "$api/auth/v1/signup" -H "$j" -H "CF-Connecting-IP: $2" \
        -d "{\"email\":\"$1\",\"password\":\"Passw0rd!x\"}" > /dev/null
    local id=
    for _ in $(seq 1 20); do
        id=$(curl -s -G "$mail/api/v1/search" --data-urlencode "query=to:$1" | jq -r '.messages[0].ID // empty')
        [ -n "$id" ] && break
        sleep 0.5
    done
    curl -s "$mail/api/v1/message/$id" | jq -r .Text > "$out/mail.txt"
    local code
    code=$(grep -oE '^[0-9]{6}$' "$out/mail.txt" | head -1)
    curl -s -X POST "$api/auth/v1/verify" -H "$j" -H "CF-Connecting-IP: $2" \
        -d "{\"type\":\"signup\",\"email\":\"$1\",\"token\":\"$code\"}" | jq -r .access_token
}
alice=$(signup alice@check.local 198.51.100.1)
check "confirmation email links to https://API_DOMAIN/auth/v1" "yes" \
    "$(grep -q 'https://api.check.local/auth/v1/verify' "$out/mail.txt" && echo yes)"
check "signed in after confirming" "alice@check.local" \
    "$(curl -s "$api/v1/auth/me" -H "authorization: Bearer $alice" | jq -r .email)"
note=$(curl -s -X POST "$api/v1/notes" -H "authorization: Bearer $alice" -H "$j" -d '{"title":"Đi chợ"}' | jq -r .id)
check "create a note through Caddy" "Đi chợ" \
    "$(curl -s "$api/v1/notes/$note" -H "authorization: Bearer $alice" | jq -r .title)"
check "GoTrue rate limits by the client IP (header present)" "0" \
    "$(compose logs auth 2>&1 | grep -c 'does not have a value for the rate limiting header' || true)"

echo "== client IP from CF-Connecting-IP, per-user limits"
first_429() { # curl args...: first request number answered 429, or "none"
    for i in $(seq 1 140); do
        if [ "$(code "$@")" = 429 ]; then echo "$i"; return; fi
    done
    echo none
}
n=$(first_429 "$api/v1/notes" -H "CF-Connecting-IP: 203.0.113.10")
check "anonymous requests from one IP are limited" "yes" "$([ "$n" != none ] && [ "$n" -gt 120 ] && echo yes)"
check "another client IP has its own budget" "401" "$(code "$api/v1/notes" -H "CF-Connecting-IP: 203.0.113.11")"
bob=$(signup bob@check.local 198.51.100.2)
# Alice already made 2 requests to the notes routes.
n=$(first_429 "$api/v1/notes" -H "authorization: Bearer $alice" -H "CF-Connecting-IP: 198.51.100.9")
check "a signed-in user is limited after 120 a minute" "yes" "$([ "$n" != none ] && [ "$n" -ge 118 ] && echo yes)"
check "another user behind the same IP is not" "200" \
    "$(code "$api/v1/notes" -H "authorization: Bearer $bob" -H "CF-Connecting-IP: 198.51.100.9")"

echo "== CLI through docker compose run"
echo 'Admin-Passw0rd!' | compose run --rm -T app create-admin --email admin@check.local > "$out/admin.log" 2>&1 || true
check "create-admin" "yes" "$(grep -q 'admin created' "$out/admin.log" && echo yes)"
check "jobs list" "yes" "$(compose run --rm -T app jobs list 2>/dev/null | grep -q 'notes.count_words' && echo yes)"

echo "== push notification (fake FCM)"
admin=$(curl -s -X POST "$api/auth/v1/token?grant_type=password" -H "$j" \
    -d '{"email":"admin@check.local","password":"Admin-Passw0rd!"}' | jq -r .access_token)
check "register a device" "204" "$(code -X PUT "$api/v1/push/devices/alice-phone" \
    -H "authorization: Bearer $alice" -H "$j" -d '{"platform":"android"}')"
curl -s -o /dev/null -X PATCH "$api/v1/notes/$note" -H "authorization: Bearer $admin" -H "$j" -d '{"title":"Đi siêu thị"}'
pushed=
for _ in $(seq 1 20); do
    pushed=$(curl -s http://127.0.0.1:9988/received | jq -r '.[] | select(.token == "alice-phone") | .message.data.event')
    [ -n "$pushed" ] && break
    sleep 0.5
done
check "the owner gets a push when an admin edits the note" "notes.moderated" "$pushed"

echo "== backup"
(cd "$project" && BACKUP_DIR="$out/backups" KEEP=1 bash deploy/backup.sh > "$out/backup.log" 2>&1) || cat "$out/backup.log" >&2
sleep 1
(cd "$project" && BACKUP_DIR="$out/backups" KEEP=1 bash deploy/backup.sh >> "$out/backup.log" 2>&1) || true
check "backup.sh keeps KEEP dumps of each database" "2" "$(ls "$out/backups"/*.dump 2>/dev/null | wc -l | tr -d ' ')"
tables=$(compose exec -T db pg_restore --list < "$(ls -1t "$out/backups"/app-*.dump | head -1)" | grep -c 'TABLE DATA public notes' || true)
check "the app dump contains the notes table" "1" "$tables"

echo "== app stopped: JSON from Caddy, graceful shutdown"
compose stop app >/dev/null 2>&1
down_body=$(curl -s -o "$out/down.json" -w '%{http_code}' "$api/v1/notes")
check "Caddy answers JSON when the app is down" "503 service_unavailable" "$down_body $(jq -r .error.code "$out/down.json")"
check "the app shut down gracefully" "yes" "$(compose logs app 2>&1 | grep -q 'shutdown complete' && echo yes)"
check "no error in the app log" "0" "$(compose logs app 2>&1 | grep -c '"level":"ERROR"' || true)"

echo
if [ "$failures" -gt 0 ]; then
    echo "$failures check(s) failed" >&2
    exit 1
fi
echo "deploy OK"
