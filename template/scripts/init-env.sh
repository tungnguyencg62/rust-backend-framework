#!/usr/bin/env bash
# Creates .env from .env.example and fills every empty secret with
# `openssl rand -hex 32`. Never overwrites an existing .env.
#
#   bash scripts/init-env.sh
set -euo pipefail
cd "$(dirname "$0")/.."

secrets="POSTGRES_PASSWORD AUTH_DB_PASSWORD APP_DB_PASSWORD JWT_SECRET REDIS_PASSWORD CENTRIFUGO_API_KEY CENTRIFUGO_TOKEN_SECRET"

if [ -e .env ]; then
    echo ".env đã có, không thay đổi gì."
    echo "Muốn tạo lại: xóa .env, và chạy 'docker compose down -v' vì database cũ vẫn giữ mật khẩu cũ (mất dữ liệu)."
    exit 1
fi
command -v openssl >/dev/null || {
    echo "Không tìm thấy openssl." >&2
    exit 1
}

tmp=$(mktemp .env.XXXXXX)
trap 'rm -f "$tmp"' EXIT
chmod 600 "$tmp"

filled=0
while IFS= read -r line || [ -n "$line" ]; do
    name=${line%%=*}
    if [ "$line" = "$name=" ] && [[ " $secrets " == *" $name "* ]]; then
        printf '%s=%s\n' "$name" "$(openssl rand -hex 32)"
        filled=$((filled + 1))
    else
        printf '%s\n' "$line"
    fi
done < .env.example > "$tmp"

expected=$(wc -w <<< "$secrets")
if [ "$filled" -ne "$expected" ]; then
    echo "Chỉ điền được $filled/$expected secret: .env.example phải có dòng 'TÊN=' trống cho mỗi biến: $secrets" >&2
    exit 1
fi

mv "$tmp" .env
trap - EXIT
echo "Đã tạo .env với $filled secret ngẫu nhiên. Tiếp theo: docker compose up -d"
