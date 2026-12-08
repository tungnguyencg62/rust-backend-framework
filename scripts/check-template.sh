#!/usr/bin/env bash
# Generates a project from template/ with cargo-generate, points its `fw`
# dependency at this checkout instead of the git tag, then runs clippy and the
# tests, and checks that docker/centrifugo/centrifugo.env matches the code.
#
#   bash scripts/check-template.sh               # temporary directory, removed afterwards
#   bash scripts/check-template.sh --keep DIR    # generate into DIR/check-app and keep it
#
# Needs cargo-generate: cargo install cargo-generate
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
name=check-app

if [ "${1:-}" = "--keep" ]; then
    out=$(mkdir -p "${2:?--keep needs a directory}" && cd "$2" && pwd)
    if [ -e "$out/$name" ]; then
        echo "$out/$name already exists" >&2
        exit 1
    fi
else
    out=$(mktemp -d)
    trap 'rm -rf "$out"' EXIT
fi

# Cargo reads every Cargo.toml of the framework's git checkout, template
# included: a placeholder there shows up as an error in every project.
if grep -rl --include=Cargo.toml '{{' "$root/template"; then
    echo "placeholders in a template Cargo.toml: rename it to Cargo.toml.liquid" >&2
    exit 1
fi

command -v cargo-generate >/dev/null || {
    echo "cargo-generate not found: cargo install cargo-generate" >&2
    exit 1
}

cargo generate --path "$root/template" --name "$name" --destination "$out" --vcs none --silent
project="$out/$name"

# Use this checkout of the framework instead of the tagged release.
fw_line='^fw = \{ git = "https://github\.com/tungnguyencg62/rust-backend-framework", tag = "v[0-9.]+",'
grep -qE "$fw_line" "$project/Cargo.toml" || {
    echo "the fw dependency of template/Cargo.toml changed; update this script" >&2
    exit 1
}
sed -i.bak "s#^fw = { git = \"[^\"]*\", tag = \"[^\"]*\",#fw = { path = \"$root/crates/fw\",#" "$project/Cargo.toml"
rm "$project/Cargo.toml.bak"

# Shared with the framework's own builds, so most crates compile once.
export CARGO_TARGET_DIR="$root/target/template-check"
cd "$project"
echo "== cargo clippy ($project)"
cargo clippy --quiet --workspace --all-targets -- -D warnings
echo "== cargo test"
cargo test --quiet --workspace
cargo build --quiet

echo "== docker/centrifugo/centrifugo.env up to date"
# Same command as in the README, with the CORS origin of .env.example.
origins=$(sed -n 's/^CORS_ALLOWED_ORIGINS=//p' .env.example)
generated=$(env -i PATH="$PATH" CORS_ALLOWED_ORIGINS="$origins" "$CARGO_TARGET_DIR/debug/$name" realtime config)
if ! diff <(echo "$generated") docker/centrifugo/centrifugo.env; then
    echo "template/docker/centrifugo/centrifugo.env is stale; replace it with the output above" >&2
    exit 1
fi

echo "template OK"
