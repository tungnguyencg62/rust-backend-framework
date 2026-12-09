#!/usr/bin/env bash
# Infrastructure for running the example crates/fw/examples/minimal against
# real services, reusing the template's docker-compose.yml, .env.example and
# init-env.sh. Everything lives in target/dev-stack/ (never committed).
#
#   bash scripts/dev-stack.sh up                 # create .env, start the containers, wait until healthy
#   bash scripts/dev-stack.sh run [ARGS...]      # cargo run the example with that .env (ARGS: serve, create-admin ...)
#   bash scripts/dev-stack.sh compose [ARGS...]  # any docker compose command (ps, logs auth, stop centrifugo ...)
#   bash scripts/dev-stack.sh down               # remove containers, data and target/dev-stack/
#
# Uses ports 5432, 6379, 8000, 8025, 8081, 9999 and 3000 (the app): stop any other
# project using them first.
#
# STACK=<name> selects another stack (directory target/<name>-stack, compose
# project fw-<name>), e.g. STACK=e2e for scripts/e2e.sh. Default: dev.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
stack=${STACK:-dev}
[[ "$stack" =~ ^[a-z0-9]+$ ]] || { echo "STACK must be lowercase letters and digits" >&2; exit 1; }
dir="$root/target/$stack-stack"
if [ "$stack" = dev ]; then project=fw-example; else project="fw-$stack"; fi

compose() {
    docker compose -p "$project" --project-directory "$dir" -f "$root/template/docker-compose.yml" "$@"
}

# The example binary, run from $dir so that it reads $dir/.env.
example() {
    (cd "$dir" && cargo run --quiet --manifest-path "$root/Cargo.toml" -p fw --example minimal --features openapi -- "$@")
}

case "${1:-}" in
up)
    if [ ! -e "$dir/.env" ]; then
        mkdir -p "$dir"
        cp -r "$root/template/docker" "$root/template/scripts" "$root/template/.env.example" "$dir/"
        (cd "$dir" && bash scripts/init-env.sh)
    fi
    # Namespaces of the example, not of the template's notes module.
    example realtime config > "$dir/docker/centrifugo/centrifugo.env"
    compose up -d --wait
    # GoTrue has no healthcheck in the compose file.
    for i in $(seq 1 30); do
        curl -sf http://127.0.0.1:9999/health >/dev/null && break
        [ "$i" = 30 ] && { echo "GoTrue did not answer on 127.0.0.1:9999" >&2; exit 1; }
        sleep 1
    done
    compose ps --format 'table {{.Service}}\t{{.Status}}'
    echo "Ready. Start the example with: bash scripts/dev-stack.sh run"
    ;;
run)
    shift
    [ -e "$dir/.env" ] || { echo "run 'bash scripts/dev-stack.sh up' first" >&2; exit 1; }
    example "$@"
    ;;
compose)
    shift
    compose "$@"
    ;;
down)
    if [ -e "$dir" ]; then
        compose down -v
        rm -rf "$dir"
    fi
    echo "Removed containers, volumes and $dir"
    ;;
*)
    sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'
    exit 1
    ;;
esac
