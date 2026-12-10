# Bắt đầu nhanh

Từ máy chưa có gì tới một API chạy được, có đăng nhập, phân quyền, job nền và realtime, trong khoảng 15 phút (phần lớn là thời gian build lần đầu).

## 1. Cài công cụ

| Công cụ | Kiểm tra | Cài |
|---|---|---|
| Rust 1.94 trở lên | `rustc --version` | https://rustup.rs, rồi `rustup update` |
| Docker, Compose v2 | `docker compose version` | https://docs.docker.com/engine/install/ |
| cargo-generate | `cargo generate --version` | `cargo install cargo-generate` (vài phút) |
| openssl, curl, jq | `openssl version`, `jq --version` | `sudo apt install openssl curl jq` |

## 2. Tạo dự án

```sh
cargo generate --git https://github.com/tungnguyencg62/rust-backend-framework --tag v0.1.0 template --name shop-api
cd shop-api
```

cargo-generate chép thư mục `template/` của framework ở phiên bản `v0.1.0` thành `shop-api/` và đặt tên dự án vào những chỗ cần (`docs/template.md` giải thích chi tiết). Dự án có sẵn module mẫu `notes`.

## 3. Chạy

```sh
bash scripts/init-env.sh     # tạo .env, sinh mọi secret bằng openssl
docker compose up -d         # Postgres, GoTrue, Redis, Centrifugo, Adminer
cargo run                    # build (lần đầu vài phút), chạy migration, mở API ở 127.0.0.1:3000
```

Đợi dòng `http server listening`, rồi ở terminal khác:

```sh
curl -s http://127.0.0.1:3000/ready | jq
# {"status":"ready","checks":{"database":"ok","redis":"ok"}}
```

`.env` chứa secret và không được commit; `.env.example` là bản mẫu được commit. Cả compose và app đều đọc `.env`.

## 4. Tạo admin và user

```sh
echo 'Admin-Passw0rd!' | cargo run -q -- create-admin --email admin@example.com

AUTH=http://127.0.0.1:9999
API=http://127.0.0.1:3000

# Đăng ký gọi thẳng GoTrue, không qua API. GoTrue gửi email có mã 6 số
curl -s -X POST $AUTH/signup -H 'content-type: application/json' \
  -d '{"email":"alice@example.com","password":"Passw0rd!x"}' > /dev/null

# Khi dev, email nằm trong Mailpit: mở http://127.0.0.1:8025, hoặc lấy mã bằng API của Mailpit
CODE=$(curl -s -G http://127.0.0.1:8025/api/v1/search --data-urlencode 'query=to:alice@example.com' \
  | jq -r '.messages[0].ID' | xargs -I{} curl -s http://127.0.0.1:8025/api/v1/message/{} \
  | jq -r .Text | grep -oE '^[0-9]{6}$')

# Nhập mã: tài khoản được xác nhận và có phiên đăng nhập ngay
TOKEN=$(curl -s -X POST $AUTH/verify -H 'content-type: application/json' \
  -d "{\"type\":\"signup\",\"email\":\"alice@example.com\",\"token\":\"$CODE\"}" | jq -r .access_token)

curl -s $API/v1/auth/me -H "authorization: Bearer $TOKEN" | jq          # thông tin user
curl -s $API/v1/auth/me/access -H "authorization: Bearer $TOKEN" | jq   # role và permission
```

Token sống 5 phút. Hết hạn thì đăng nhập bằng mật khẩu:

```sh
TOKEN=$(curl -s -X POST "$AUTH/token?grant_type=password" -H 'content-type: application/json' \
  -d '{"email":"alice@example.com","password":"Passw0rd!x"}' | jq -r .access_token)
```

Đăng nhập trước khi nhập mã sẽ bị `email_not_confirmed`. Quên mật khẩu, Google, Apple, deep link cho app mobile: `docs/auth.md` của dự án.

## 5. Gọi API của module `notes`

```sh
NOTE=$(curl -s -X POST $API/v1/notes -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"title":"Đi chợ","body":"sữa trứng bánh mì"}' | jq -r .id)

curl -s $API/v1/notes/$NOTE -H "authorization: Bearer $TOKEN" | jq      # word_count do job nền điền
curl -s "$API/v1/notes?limit=10" -H "authorization: Bearer $TOKEN" | jq # phân trang cursor

curl -s -X POST $API/v1/notes -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"title":"   "}' | jq                                             # 422: lỗi luôn cùng một dạng JSON
```

Swagger UI ở http://127.0.0.1:3000/docs: bấm **Authorize**, dán giá trị `$TOKEN` (`echo $TOKEN`), rồi thử mọi route, kể cả các route có sẵn của framework (`/v1/admin/...`, `/v1/realtime/...`).

Xem dữ liệu bằng Adminer: http://127.0.0.1:8081, server `db`, user `app_user`, database `app`, mật khẩu là `APP_DB_PASSWORD` trong `.env`.

## 6. Realtime

Mỗi user tự nhận event trên channel riêng `user:#<user_id>`. Module `notes` gửi `notes.changed` mỗi khi note được tạo, sửa, xóa. Frontend dùng [centrifuge-js](https://github.com/centrifugal/centrifuge-js); đoạn code mẫu nằm trong `README.md` của dự án, mục **Realtime**.

Origin của frontend phải có trong `CORS_ALLOWED_ORIGINS` của `.env` (mặc định `http://localhost:5173`). Đổi giá trị này thì sinh lại cấu hình Centrifugo:

```sh
cargo run -q -- realtime config > docker/centrifugo/centrifugo.env
docker compose up -d centrifugo
```

## 7. Viết module đầu tiên

Cách nhanh nhất là chép `notes`:

```sh
cp -r modules/notes modules/tasks
rm modules/tasks/migrations/*
```

Sau đó đổi tên trong module (crate, `TasksModule`, `fn name`, bảng, permission `tasks:*`, job `tasks.*`, route `/v1/tasks`), viết migration mới, và đăng ký ở ba chỗ: `Cargo.toml` gốc, `app/Cargo.toml`, `app/src/main.rs`. Từng bước có trong [module.md](module.md), mục 5; file nào làm gì có ở mục 1–3 của tài liệu đó.

## 8. Dọn dẹp

```sh
docker compose down       # dừng container, giữ dữ liệu
docker compose down -v    # dừng và xóa dữ liệu (DB làm lại từ đầu ở lần sau)
```

## Đọc tiếp

| Tài liệu | Nội dung |
|---|---|
| `docs/built-in.md` của dự án (bản gốc: [template/docs/built-in.md](../template/docs/built-in.md)) | Dự án có sẵn những gì: port, URL, phân quyền, middleware, job, realtime, database, CLI |
| `docs/auth.md` của dự án (bản gốc: [template/docs/auth.md](../template/docs/auth.md)) | Đăng ký có xác nhận email, quên mật khẩu, Google, Apple, xóa tài khoản |
| `docs/push.md` của dự án (bản gốc: [template/docs/push.md](../template/docs/push.md)) | Push notification: tạo project Firebase, đặt file service account, app mobile |
| [module.md](module.md) | Cấu trúc một module, luồng request và job, sửa và thêm module |
| [fw.md](fw.md) | Framework khởi động thế nào, gọi module lúc nào |
| [template.md](template.md) | cargo-generate, tag phiên bản, nâng cấp framework |
| [design.md](design.md) | Mọi quyết định thiết kế: lỗi, auth, RBAC, rate limit, job, realtime, biến môi trường |
