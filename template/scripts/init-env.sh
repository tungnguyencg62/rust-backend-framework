#!/usr/bin/env bash
# Creates an env file from its .example next to it and fills every empty
# secret with `openssl rand -hex 32`. Never overwrites an existing file.
#
#   bash scripts/init-env.sh               # .env (dev) from .env.example
#   bash scripts/init-env.sh deploy/.env   # production, from deploy/.env.example
set -euo pipefail
cd "$(dirname "$0")/.."

target=${1:-.env}
example="$target.example"
[ -f "$example" ] || { echo "Không có $example." >&2; exit 1; }

secrets="POSTGRES_PASSWORD AUTH_DB_PASSWORD APP_DB_PASSWORD JWT_SECRET REDIS_PASSWORD CENTRIFUGO_API_KEY CENTRIFUGO_TOKEN_SECRET"

if [ -e "$target" ]; then
    echo "$target đã có, không thay đổi gì."
    echo "Muốn tạo lại: xóa $target, và xóa volume của database (docker compose down -v, MẤT DỮ LIỆU) vì database cũ vẫn giữ mật khẩu cũ."
    exit 1
fi
command -v openssl >/dev/null || {
    echo "Không tìm thấy openssl." >&2
    exit 1
}

tmp=$(mktemp "$target.XXXXXX")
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
done < "$example" > "$tmp"

expected=$(wc -w <<< "$secrets")
if [ "$filled" -ne "$expected" ]; then
    echo "Chỉ điền được $filled/$expected secret: $example phải có dòng 'TÊN=' trống cho mỗi biến: $secrets" >&2
    exit 1
fi

mv "$tmp" "$target"
trap - EXIT
if [ "$target" = .env ]; then
    echo "Đã tạo .env với $filled secret ngẫu nhiên. Tiếp theo: docker compose up -d"
else
    echo "Đã tạo $target với $filled secret ngẫu nhiên. Tiếp theo: sửa domain, Cloudflare, SMTP trong $target (docs/deploy.md)"
fi
