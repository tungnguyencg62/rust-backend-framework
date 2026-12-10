#!/usr/bin/env bash
# End-to-end tests: starts Postgres, GoTrue, Redis, Centrifugo and Mailpit
# (the template's compose file, stack "e2e" of scripts/dev-stack.sh) and a
# fake FCM, creates an admin, runs the minimal example, runs the tests of
# tests/e2e against it, then stops everything.
#
#   bash scripts/e2e.sh                 # everything, removed afterwards
#   bash scripts/e2e.sh --keep          # keep containers and the app log for inspection
#   bash scripts/e2e.sh -- realtime     # extra arguments go to cargo test (here: one test file)
#
# Needs Docker, jq, and the ports 5432, 6379, 8000, 8025, 8081, 9988, 9999, 3000: stop
# `scripts/dev-stack.sh` or any project generated from the template first.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
export STACK=e2e
stack="$root/scripts/dev-stack.sh"
dir="$root/target/e2e-stack"
log="$root/target/e2e-app.log"

keep=false
test_args=()
while [ $# -gt 0 ]; do
    case "$1" in
        --keep) keep=true ;;
        --) shift; test_args=("$@"); break ;;
        *) echo "unknown argument: $1 (see the header of $0)" >&2; exit 1 ;;
    esac
    shift
done

if curl -s -o /dev/null --max-time 1 http://127.0.0.1:3000/health; then
    echo "something already answers on 127.0.0.1:3000; stop it first" >&2
    exit 1
fi

app_pid=
fcm_pid=
cleanup() {
    status=$?
    if [ -n "$app_pid" ]; then
        kill -TERM "$app_pid" 2>/dev/null || true
        wait "$app_pid" 2>/dev/null || true
    fi
    if [ -n "$fcm_pid" ]; then
        kill -TERM "$fcm_pid" 2>/dev/null || true
        wait "$fcm_pid" 2>/dev/null || true
    fi
    if $keep; then
        echo "Kept: containers (STACK=e2e bash scripts/dev-stack.sh compose ps), app log $log"
        echo "Remove with: STACK=e2e bash scripts/dev-stack.sh down"
    else
        bash "$stack" down >/dev/null 2>&1 || true
        [ "$status" -eq 0 ] && rm -f "$log" "$root/target/e2e-fake-fcm.log"
    fi
    if [ "$status" -ne 0 ] && [ -f "$log" ]; then
        echo "---- last lines of the app log ($log) ----" >&2
        tail -n 30 "$log" >&2
    fi
}
trap cleanup EXIT

echo "== build"
cargo build --quiet --manifest-path "$root/Cargo.toml" -p fw --example minimal --features openapi
cargo test --quiet --manifest-path "$root/Cargo.toml" -p fw-e2e --no-run
cargo build --quiet --manifest-path "$root/Cargo.toml" -p fw-e2e --bin fake-fcm

echo "== infrastructure"
# Google enabled with a fake client: tests check the redirect and that forged
# ID tokens are refused. Shell variables override the stack's .env.
export AUTH_GOOGLE_ENABLED=true
export AUTH_GOOGLE_CLIENT_IDS=e2e-web.apps.googleusercontent.com
export AUTH_GOOGLE_SECRET=e2e-not-a-secret
export AUTH_URI_ALLOW_LIST=myapp://auth-callback
bash "$stack" down >/dev/null 2>&1 || true
bash "$stack" up >/dev/null

admin_email=admin@e2e.example.com
admin_password="Admin-$(openssl rand -hex 12)"
echo "$admin_password" | bash "$stack" run create-admin --email "$admin_email" >/dev/null

echo "== fake FCM"
fcm=http://127.0.0.1:9988
"$root/target/debug/fake-fcm" 127.0.0.1:9988 > "$root/target/e2e-fake-fcm.log" 2>&1 &
fcm_pid=$!
# A throwaway service account: a fresh RSA key, the token endpoint of the fake.
openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out "$dir/fcm-key.pem" 2>/dev/null
jq -n --rawfile key "$dir/fcm-key.pem" --arg uri "$fcm/token" \
    '{type: "service_account", project_id: "e2e-project", private_key: $key,
      client_email: "e2e@e2e-project.iam.gserviceaccount.com", token_uri: $uri}' > "$dir/fcm-credentials.json"
rm "$dir/fcm-key.pem"

echo "== app"
# Short shutdown so that stopping the app does not delay the script.
(cd "$dir" && SHUTDOWN_TIMEOUT_SECS=3 LOG_FORMAT=json \
    PUSH_FCM_CREDENTIALS_FILE="$dir/fcm-credentials.json" PUSH_FCM_ENDPOINT="$fcm" \
    exec "$root/target/debug/examples/minimal" serve) > "$log" 2>&1 &
app_pid=$!
for i in $(seq 1 60); do
    curl -sf -o /dev/null http://127.0.0.1:3000/ready && break
    kill -0 "$app_pid" 2>/dev/null || { echo "the app exited" >&2; exit 1; }
    [ "$i" = 60 ] && { echo "the app is not ready after 30 s" >&2; exit 1; }
    sleep 0.5
done

echo "== tests"
E2E_REQUIRED=1 \
E2E_API_URL=http://127.0.0.1:3000 \
E2E_GOTRUE_URL=http://127.0.0.1:9999 \
E2E_WS_URL=ws://127.0.0.1:8000/connection/websocket \
E2E_MAILPIT_URL=http://127.0.0.1:8025 \
E2E_FAKE_FCM_URL=http://127.0.0.1:9988 \
E2E_ADMIN_EMAIL="$admin_email" \
E2E_ADMIN_PASSWORD="$admin_password" \
    cargo test --quiet --manifest-path "$root/Cargo.toml" -p fw-e2e ${test_args[@]+"${test_args[@]}"}

if grep -q '"level":"ERROR"' "$log"; then
    echo "the app logged errors:" >&2
    grep '"level":"ERROR"' "$log" >&2
    exit 1
fi
echo "e2e OK"
