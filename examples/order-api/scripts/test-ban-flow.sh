#!/usr/bin/env bash
set -u

# ========= CẤU HÌNH — chỉnh lại cho khớp máy bạn =========
GOTRUE_URL="http://127.0.0.1:9999"
API_BASE="http://localhost:3000"      # <-- đổi thành đúng port của api
ENV_FILE=".env"                    # <-- đường dẫn tới .env chứa JWT_SECRET
PASSWORD="TestPassword123!"
# ===========================================================

source "$ENV_FILE"
if [ -z "${JWT_SECRET:-}" ]; then
  echo "Không tìm thấy JWT_SECRET trong $ENV_FILE" >&2
  exit 1
fi

b64url() { openssl base64 -A | tr '+/' '-_' | tr -d '='; }

make_hs256_jwt() {
  local payload="$1" secret="$2"
  local header_b64 payload_b64 signing_input sig
  header_b64=$(printf '%s' '{"alg":"HS256","typ":"JWT"}' | b64url)
  payload_b64=$(printf '%s' "$payload" | b64url)
  signing_input="${header_b64}.${payload_b64}"
  sig=$(printf '%s' "$signing_input" | openssl dgst -sha256 -hmac "$secret" -binary | b64url)
  echo "${signing_input}.${sig}"
}

# Ký LẠI mỗi lần gọi, ngay trước khi dùng — đây là điểm sửa so với trước:
# lần trước token được ký một lần ở đầu rồi dùng lại sau nhiều bước thủ công,
# vượt quá 60s (GoTrue báo "token is expired"). Script chạy nhanh nên vẫn nên
# ký sát thời điểm dùng cho chắc, không phụ thuộc tốc độ máy/mạng.
fresh_service_token() {
  local now exp
  now=$(date +%s)
  exp=$((now + 60))
  make_hs256_jwt "{\"role\":\"service_role\",\"iss\":\"order-app\",\"iat\":$now,\"exp\":$exp}" "$JWT_SECRET"
}

section() { echo; echo "===== $1 ====="; }

RUN_ID=$(date +%s)
ADMIN_EMAIL="admin-test-${RUN_ID}@example.com"
VICTIM_EMAIL="victim-${RUN_ID}@example.com"

section "1. Tạo user admin-test và victim"
curl -s -X POST "$GOTRUE_URL/signup" -H "Content-Type: application/json" \
  -d "{\"email\":\"$ADMIN_EMAIL\",\"password\":\"$PASSWORD\"}" | jq .
curl -s -X POST "$GOTRUE_URL/signup" -H "Content-Type: application/json" \
  -d "{\"email\":\"$VICTIM_EMAIL\",\"password\":\"$PASSWORD\"}" | jq .

section "2. Login lần đầu để lấy user id"
ADMIN_LOGIN=$(curl -s -X POST "$GOTRUE_URL/token?grant_type=password" \
  -H "Content-Type: application/json" \
  -d "{\"email\":\"$ADMIN_EMAIL\",\"password\":\"$PASSWORD\"}")
ADMIN_SUB=$(echo "$ADMIN_LOGIN" | jq -r .user.id)
echo "ADMIN_SUB=$ADMIN_SUB"

VICTIM_LOGIN=$(curl -s -X POST "$GOTRUE_URL/token?grant_type=password" \
  -H "Content-Type: application/json" \
  -d "{\"email\":\"$VICTIM_EMAIL\",\"password\":\"$PASSWORD\"}")
VICTIM_TOKEN=$(echo "$VICTIM_LOGIN" | jq -r .access_token)
VICTIM_SUB=$(echo "$VICTIM_LOGIN" | jq -r .user.id)
echo "VICTIM_SUB=$VICTIM_SUB"

section "3. Gán app_metadata.role=admin cho admin-test (service token ký ngay trước khi dùng)"
SERVICE_TOKEN=$(fresh_service_token)
curl -s -X PUT "$GOTRUE_URL/admin/users/$ADMIN_SUB" \
  -H "Authorization: Bearer $SERVICE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"app_metadata":{"role":"admin"}}' | jq .

section "4. Login lại admin-test để lấy token có app_metadata.role=admin"
ADMIN_TOKEN=$(curl -s -X POST "$GOTRUE_URL/token?grant_type=password" \
  -H "Content-Type: application/json" \
  -d "{\"email\":\"$ADMIN_EMAIL\",\"password\":\"$PASSWORD\"}" | jq -r .access_token)
echo "$ADMIN_TOKEN" | cut -d. -f2 | base64 -d 2>/dev/null | jq '.app_metadata'

section "5. Negative check: victim (không phải admin) gọi ban -> kỳ vọng HTTP 403"
curl -s -o /dev/null -w "HTTP %{http_code}\n" -X POST \
  "$API_BASE/v1/admin/users/$VICTIM_SUB/ban" \
  -H "Authorization: Bearer $VICTIM_TOKEN"

section "6. Thực hiện ban victim bằng admin -> kỳ vọng HTTP 204 (No Content, không có body)"
curl -s -o /dev/null -w "HTTP %{http_code}\n" -X POST "$API_BASE/v1/admin/users/$VICTIM_SUB/ban" \
  -H "Authorization: Bearer $ADMIN_TOKEN"

section "7a. Redis đã ghi entry revoke chưa (tìm $VICTIM_SUB trong danh sách key)"
docker compose exec redis redis-cli KEYS '*'

section "7b. Token cũ của victim có bị chặn NGAY ở tầng API không (kỳ vọng 401/403)"
curl -s -o /dev/null -w "HTTP %{http_code}\n" "$API_BASE/v1/orders" \
  -H "Authorization: Bearer $VICTIM_TOKEN"

section "7c. GoTrue đã đánh dấu banned_until chưa"
SERVICE_TOKEN=$(fresh_service_token)
curl -s "$GOTRUE_URL/admin/users/$VICTIM_SUB" \
  -H "Authorization: Bearer $SERVICE_TOKEN" | jq '.banned_until'

section "7d. Login mới của victim có bị từ chối không"
curl -s -X POST "$GOTRUE_URL/token?grant_type=password" \
  -H "Content-Type: application/json" \
  -d "{\"email\":\"$VICTIM_EMAIL\",\"password\":\"$PASSWORD\"}" | jq .

section "8. Dọn dẹp — xoá 2 user test"
SERVICE_TOKEN=$(fresh_service_token)
curl -s -X DELETE "$GOTRUE_URL/admin/users/$VICTIM_SUB" \
  -H "Authorization: Bearer $SERVICE_TOKEN" -o /dev/null -w "xoá victim: HTTP %{http_code}\n"
SERVICE_TOKEN=$(fresh_service_token)
curl -s -X DELETE "$GOTRUE_URL/admin/users/$ADMIN_SUB" \
  -H "Authorization: Bearer $SERVICE_TOKEN" -o /dev/null -w "xoá admin: HTTP %{http_code}\n"

echo
echo "Xong."
