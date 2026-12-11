# {{project-name}}

Ứng dụng REST API tạo từ template của [rust-backend-framework](https://github.com/tungnguyencg62/rust-backend-framework). Có sẵn đăng nhập (GoTrue), phân quyền, background job, realtime (Centrifugo), push notification (Firebase, tắt mặc định), cấu hình production (Docker, Caddy, Cloudflare Tunnel) và module mẫu `notes`.

**Dự án đã có sẵn những gì** (dịch vụ và port, mọi URL, phân quyền, middleware, Redis, rate limit, job, realtime, database, CLI): [docs/built-in.md](docs/built-in.md).

## Cần cài

- Rust 1.94 trở lên (`rustup update`)
- Docker kèm Docker Compose v2 (`docker compose version`)
- `openssl` (để sinh secret), `curl` và `jq` (để thử API)

## Chạy lần đầu

```sh
bash scripts/init-env.sh     # 1. tạo .env, điền secret ngẫu nhiên
docker compose up -d         # 2. Postgres, GoTrue, Redis, Centrifugo, Adminer, Mailpit
docker compose ps            #    đợi mọi service "healthy" (khoảng 10 giây)
cargo run                    # 3. build và chạy app: migration, API, worker
```

Lần build đầu mất vài phút. Khi thấy dòng `http server listening` (địa chỉ `127.0.0.1:3000`):

- API: http://127.0.0.1:3000, kiểm tra bằng `curl http://127.0.0.1:3000/ready`
- Swagger UI: http://127.0.0.1:3000/docs
- Adminer (xem DB): http://127.0.0.1:8081, server `db`, user `app_user`, database `app`, mật khẩu là `APP_DB_PASSWORD` trong `.env`
- Mailpit (email khi dev: mã xác nhận, quên mật khẩu): http://127.0.0.1:8025

Tạo tài khoản admin (ở terminal khác, app không cần đang chạy):

```sh
cargo run -- create-admin --email admin@example.com    # nhập mật khẩu khi được hỏi (ký tự không bị ẩn)
```

### `.env` và `.env.example`

| File | Commit | Nội dung |
|---|---|---|
| `.env.example` | Có | Danh sách biến, secret để trống |
| `.env` | **Không** | Giá trị thật, do `scripts/init-env.sh` tạo |

Cả `docker compose` và app đều đọc `.env`, nên mỗi secret chỉ khai báo một lần (ví dụ `JWT_SECRET` dùng chung cho GoTrue và app). Thêm biến mới thì thêm vào cả hai file.

## Thử API

```sh
API=http://127.0.0.1:3000
AUTH=http://127.0.0.1:9999

# Đăng ký (gọi thẳng GoTrue), rồi xác nhận bằng mã 6 số trong email.
# Mã xem ở http://127.0.0.1:8025, hoặc lấy bằng API của Mailpit như dưới đây.
curl -s -X POST $AUTH/signup -H 'content-type: application/json' \
  -d '{"email":"alice@example.com","password":"Passw0rd!x"}' > /dev/null
CODE=$(curl -s -G http://127.0.0.1:8025/api/v1/search --data-urlencode 'query=to:alice@example.com' \
  | jq -r '.messages[0].ID' | xargs -I{} curl -s http://127.0.0.1:8025/api/v1/message/{} \
  | jq -r .Text | grep -oE '^[0-9]{6}$')
TOKEN=$(curl -s -X POST $AUTH/verify -H 'content-type: application/json' \
  -d "{\"type\":\"signup\",\"email\":\"alice@example.com\",\"token\":\"$CODE\"}" | jq -r .access_token)

# Những lần sau: đăng nhập bằng mật khẩu
TOKEN=$(curl -s -X POST "$AUTH/token?grant_type=password" -H 'content-type: application/json' \
  -d '{"email":"alice@example.com","password":"Passw0rd!x"}' | jq -r .access_token)

curl -s $API/v1/auth/me -H "authorization: Bearer $TOKEN" | jq

# Tạo, xem, sửa, xóa note
NOTE=$(curl -s -X POST $API/v1/notes -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' -d '{"title":"Đi chợ","body":"sữa trứng bánh mì"}' | jq -r .id)
curl -s $API/v1/notes/$NOTE -H "authorization: Bearer $TOKEN" | jq     # word_count do job điền
curl -s "$API/v1/notes?limit=10" -H "authorization: Bearer $TOKEN" | jq
curl -s "$API/v1/notes/by-page?page=1&per_page=10" -H "authorization: Bearer $TOKEN" | jq
curl -s -X PATCH $API/v1/notes/$NOTE -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' -d '{"title":"Đi siêu thị"}' | jq
curl -s -X DELETE $API/v1/notes/$NOTE -H "authorization: Bearer $TOKEN" -w '%{http_code}\n'

# Lỗi có cùng một dạng JSON
curl -s -X POST $API/v1/notes -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' -d '{"title":"   "}' | jq   # 422 validation_failed
```

Access token của GoTrue sống 5 phút. Hết hạn thì đăng nhập lại, hoặc dùng `refresh_token` (`POST $AUTH/token?grant_type=refresh_token`).

Xóa tài khoản (cùng mọi note của user): `curl -s -X DELETE $API/v1/auth/me -H "authorization: Bearer $TOKEN" -w '%{http_code}\n'` → `202`.

Quên mật khẩu, Google, Apple, deep link cho app mobile: [docs/auth.md](docs/auth.md).

## Push notification

Tắt mặc định. Tạo project Firebase, đặt file service account vào `secrets/firebase-service-account.json`, bỏ `#` ở dòng `PUSH_FCM_CREDENTIALS_FILE` trong `.env`, khởi động lại. Từng bước, kể cả phần app mobile: [docs/push.md](docs/push.md).

## Đưa lên production

Một server Linux chạy `docker compose -f deploy/docker-compose.yml up -d --build`: app, GoTrue, Centrifugo, Postgres, Redis sau Caddy và Cloudflare Tunnel, một domain cho app mobile (`https://api.example.com`). Từng bước, sao lưu, cập nhật: [docs/deploy.md](docs/deploy.md).

## Realtime

Frontend dùng [centrifuge-js](https://github.com/centrifugal/centrifuge-js). Mỗi user tự động nhận event trên channel riêng `user:#<user_id>`. Module `notes` gửi:

| Event | Channel | Khi nào |
|---|---|---|
| `notes.changed` `{id, action}` | `user:#<owner_id>` (mọi thiết bị của chủ note) | tạo, sửa, xóa |
| `notes.word_counted` `{id, word_count}` | `notes:<id>` (ai đang xem note) | job đếm xong |

```js
import { Centrifuge, UnauthorizedError } from "centrifuge";

// Xin token từ API. 401/403: dừng hẳn (SDK không thử lại); lỗi khác: SDK tự thử lại sau.
async function realtimeToken(path, body) {
  const res = await fetch("http://127.0.0.1:3000" + path, {
    method: "POST",
    headers: { authorization: `Bearer ${accessToken}`, "content-type": "application/json" },
    body: JSON.stringify(body ?? {}),
  });
  if (res.status === 401 || res.status === 403) throw new UnauthorizedError();
  if (!res.ok) throw new Error(`token request failed: ${res.status}`);
  return (await res.json()).token;
}

const centrifuge = new Centrifuge("ws://127.0.0.1:8000/connection/websocket", {
  getToken: () => realtimeToken("/v1/realtime/token"),
});
// 3503 (bị ban), 3500 (token sai), hoặc getToken ném UnauthorizedError: SDK dừng ở "disconnected"
centrifuge.on("disconnected", (ctx) => console.log("realtime stopped", ctx.code, ctx.reason));
// Channel riêng user:#<id>: đã subscribe sẵn phía server
centrifuge.on("publication", (ctx) => console.log(ctx.channel, ctx.data.event, ctx.data.data));

// Channel của một note: cần subscription token, API kiểm tra quyền đọc note
const channel = `notes:${noteId}`;
const sub = centrifuge.newSubscription(channel, {
  getToken: () => realtimeToken("/v1/realtime/subscribe-token", { channel }),  // 403: hết quyền đọc note
});
sub.on("unsubscribed", (ctx) => console.log("unsubscribed", ctx.code, ctx.reason));
sub.on("publication", (ctx) => console.log(ctx.data));
sub.subscribe();
centrifuge.connect();
```

Bảng lỗi của API, GoTrue và Centrifugo, và frontend xử lý ra sao: [docs/built-in.md](docs/built-in.md), mục 13.

Mỗi message có dạng `{ "id": "...", "event": "notes.changed", "ts": "...", "data": { ... } }`. Event là tín hiệu có thay đổi, không đảm bảo thứ tự: khi nhận, tải lại dữ liệu qua REST.

Không cần realtime thì xóa `CENTRIFUGO_API_URL` khỏi `.env`; các lệnh publish trong code không làm gì.

## Cấu trúc

```
.
├── Cargo.toml            # workspace: phiên bản framework, danh sách module
├── .env.example          # mẫu của .env
├── docker-compose.yml    # hạ tầng khi dev
├── Dockerfile            # image của app cho production
├── deploy/               # production: docker-compose.yml, Caddyfile, .env.example, backup.sh
├── docker/
│   ├── postgres/init/    # tạo database "app" và user (chạy một lần)
│   ├── gotrue/templates/ # mẫu email tiếng Việt
│   └── centrifugo/centrifugo.env   # sinh từ code, xem bên dưới
├── scripts/init-env.sh
├── docs/built-in.md      # những gì framework có sẵn
├── docs/auth.md          # đăng ký, xác nhận email, Google, Apple, xóa tài khoản
├── docs/push.md          # push notification: tạo project Firebase, app mobile, gửi từ module
├── docs/deploy.md        # đưa lên production
├── secrets/              # file bí mật khi dev (service account Firebase), không commit
├── app/src/main.rs       # đăng ký các module
└── modules/
    └── notes/            # module mẫu
        ├── migrations/
        └── src/
            ├── lib.rs            # impl Module: route, migration, permission, job, realtime, xóa dữ liệu khi xóa tài khoản
            ├── domain.rs         # Note và luật nghiệp vụ, không SQL, không HTTP
            ├── application.rs    # NoteService: quyền, transaction, job, event
            ├── infrastructure.rs # câu SQL
            ├── http.rs           # handler, request/response, OpenAPI
            ├── perms.rs          # permission
            └── jobs.rs           # job notes.count_words
```

## Thêm module mới

Hướng dẫn đầy đủ (file nào làm gì, sửa module, thêm module): [docs/module.md](https://github.com/tungnguyencg62/rust-backend-framework/blob/main/docs/module.md) của framework. Tóm tắt:

1. Chép `modules/notes` thành `modules/<tên>` và **xóa các file trong `modules/<tên>/migrations/`** (giữ lại thì trùng version với notes, app dừng). Đổi `name` trong `Cargo.toml` của module, tên `struct ...Module` và `fn name()`, tên bảng, permission (`<tên>:...`), namespace, job (`<tên>.…`), đường dẫn route, tên rate limit, câu SQL trong `user_data_erasers` (xóa dữ liệu của user khi user xóa tài khoản).
2. Migration mới đặt trong `modules/<tên>/migrations/`, tên `<YYYYMMDDHHMMSS>_<mô tả>.up.sql` và `.down.sql`. Version không được trùng giữa các module.
3. Thêm `<tên> = { path = "modules/<tên>" }` vào `[workspace.dependencies]` của `Cargo.toml` gốc, `<tên>.workspace = true` vào `app/Cargo.toml`, và `.module(<tên>::<Tên>Module)` vào `app/src/main.rs`.
4. Module có namespace realtime thì sinh lại cấu hình Centrifugo (mục dưới).

## Lệnh thường dùng

```sh
cargo run -- --help                       # mọi lệnh
cargo run -- migrate                      # chỉ chạy migration
cargo run -- grant-role --user-id <uuid> --role <role>
cargo run -- jobs list --status dead      # job lỗi hẳn; retry bằng: jobs retry <id>
cargo run -- serve --no-jobs              # chỉ API;  cargo run -- worker: chỉ worker
```

**Cấu hình Centrifugo** được sinh từ code (namespace của mọi module, origin từ `CORS_ALLOWED_ORIGINS`). Sau khi thêm namespace hoặc đổi `CORS_ALLOWED_ORIGINS`:

```sh
cargo run -- realtime config > docker/centrifugo/centrifugo.env
docker compose up -d centrifugo           # khởi động lại với cấu hình mới
```

File này không chứa secret nên được commit.

## Nâng cấp framework

Đổi `tag` của dòng `fw = { git = ..., tag = "v0.2.0", ... }` trong `Cargo.toml` gốc sang phiên bản mới, rồi `cargo build` và sửa theo ghi chú của phiên bản đó.

## Sự cố thường gặp

| Hiện tượng | Cách xử lý |
|---|---|
| `password authentication failed` | `.env` được tạo lại sau khi database đã có. Init script chỉ chạy lần đầu, nên database giữ mật khẩu cũ. Xóa dữ liệu dev và tạo lại: `docker compose down -v && docker compose up -d` |
| App báo thiếu biến môi trường | Chưa có `.env`: `bash scripts/init-env.sh` |
| `address already in use` | Port 5432, 6379, 8000, 8025, 9999, 8081 hoặc 3000 đang bị dự án khác dùng. Tắt dự án đó (`docker compose down` ở thư mục của nó) |
| Đăng nhập bị `email_not_confirmed` | Chưa nhập mã trong email: xem email ở Mailpit, gọi `POST /verify` (mục Thử API) |
| Job publish `dead` với `unknown channel` | `docker/centrifugo/centrifugo.env` cũ: sinh lại như mục trên |
| Frontend không kết nối được WebSocket | Origin của frontend chưa có trong `CORS_ALLOWED_ORIGINS`: thêm vào, sinh lại cấu hình Centrifugo |

Xóa toàn bộ dữ liệu dev: `docker compose down -v`.
