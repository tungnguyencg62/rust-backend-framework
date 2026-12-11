# Có sẵn trong dự án

`app/src/main.rs` chỉ có vài dòng vì gần như mọi thứ chạy bên trong `.run()`, tức code của framework. Module `modules/notes` chỉ là phần nghiệp vụ mẫu. Tài liệu này liệt kê những gì dự án vừa tạo đã có mà không cần viết code: dịch vụ và port, URL, đăng nhập, phân quyền, middleware, Redis, rate limit, job, realtime, push notification, database, CLI, và lỗi đến từ đâu. Các phần có sẵn được bật và chỉnh bằng `.env`.

Tài liệu khác:
- `README.md` của dự án: cách chạy, thử API, thêm module.
- [docs/module.md](https://github.com/tungnguyencg62/rust-backend-framework/blob/main/docs/module.md) của framework: file nào trong module làm gì.
- [docs/design.md](https://github.com/tungnguyencg62/rust-backend-framework/blob/main/docs/design.md) của framework: mọi quyết định thiết kế, mọi biến môi trường.
- [deploy.md](deploy.md): đưa lên production (Docker, Caddy, Cloudflare Tunnel).

## 1. Dịch vụ và port

Không phải mọi thứ đều đi qua Axum. Frontend gọi **3 địa chỉ**; Postgres và Redis chỉ có app (và GoTrue, Adminer) kết nối tới.

```mermaid
flowchart LR
    FE["Frontend / curl"]
    subgraph docker["docker compose (127.0.0.1)"]
        G["GoTrue :9999<br/>đăng ký, đăng nhập"]
        C["Centrifugo :8000<br/>WebSocket"]
        P[("Postgres :5432")]
        R[("Redis :6379")]
        AD["Adminer :8081"]
        MP["Mailpit :8025<br/>email khi dev"]
        MT["mail-templates<br/>mẫu email"]
    end
    A["App Axum :3000<br/>(cargo run)"]
    FE -->|"signup, token, refresh"| G
    FE -->|"REST API"| A
    FE -->|"ws://.../connection/websocket"| C
    A -->|"kiểm tra JWT bằng JWT_SECRET;<br/>gọi GoTrue khi logout, ban, create-admin"| G
    A -->|"publish, disconnect"| C
    A -->|"push (khi bật)"| FCM["FCM (Google)<br/>→ Android, iOS"]
    A --> P
    A --> R
    G --> P
    G -->|SMTP| MP
    G -->|đọc mẫu| MT
    AD --> P
```

| Port | Dịch vụ | Ai gọi | Để làm gì |
|---|---|---|---|
| **3000** | App (Axum), chạy bằng `cargo run` | Frontend | Mọi API nghiệp vụ, thông tin user, admin, xin token realtime |
| **9999** | GoTrue | Frontend | `POST /signup`, `POST /token?grant_type=password` (đăng nhập), `POST /token?grant_type=refresh_token` |
| **8000** | Centrifugo | Frontend (WebSocket), app (HTTP API) | Nhận event realtime: `ws://127.0.0.1:8000/connection/websocket` |
| 5432 | Postgres | App, GoTrue, Adminer | Dữ liệu |
| 6379 | Redis | Chỉ app | Token bị thu hồi, cache quyền, bộ đếm rate limit |
| 8081 | Adminer | Bạn (trình duyệt) | Xem DB khi dev: server `db`, user `app_user`, database `app`, mật khẩu `APP_DB_PASSWORD` trong `.env` |
| 8025 | Mailpit | Bạn (trình duyệt) | Xem mọi email GoTrue gửi khi dev (mã xác nhận, quên mật khẩu). Không gửi ra ngoài |
| (nội bộ) | mail-templates | GoTrue | Phục vụ mẫu email tiếng Việt (`docker/gotrue/templates`) |

- Port của app đổi bằng `PORT` trong `.env`. Port của các container đổi trong `docker-compose.yml` (mục `ports`); đổi port GoTrue, Redis, Centrifugo thì sửa luôn `GOTRUE_URL`, `REDIS_URL`, `CENTRIFUGO_API_URL` trong `.env`.
- Mọi port chỉ mở trên `127.0.0.1`: máy khác trong mạng không gọi được.
- Ở production, Caddy gom cả ba về một domain: `/v1/*` → app, `/auth/v1/*` → GoTrue, `/connection/websocket` → Centrifugo; các port còn lại không mở ra ngoài. Xem [deploy.md](deploy.md).

## 2. URL có sẵn của app (port 3000)

| URL | Từ đâu | Ai được gọi |
|---|---|---|
| `GET /health` | framework | Mọi người. Process còn sống |
| `GET /ready` | framework | Mọi người. DB và Redis trả lời được |
| `GET /docs`, `GET /openapi.json` | framework | Mọi người. Swagger UI; chỉ có khi `DOCS_ENABLED` (mặc định bật khi `APP_ENV=development`) |
| `GET /v1/auth/me` | framework | Đã đăng nhập. Thông tin user từ token |
| `DELETE /v1/auth/me` | framework | Đã đăng nhập. Xóa tài khoản và dữ liệu của mình (202); admin cuối cùng: 409 |
| `POST /v1/auth/logout` | framework | Đã đăng nhập. Kết thúc phiên hiện tại |
| `GET /v1/auth/me/access` | framework | Đã đăng nhập. Role và permission của mình |
| `GET /v1/admin/permissions` | framework | `fw.roles:manage` |
| `GET, POST /v1/admin/roles` | framework | `fw.roles:manage` |
| `GET, DELETE /v1/admin/roles/{name}` | framework | `fw.roles:manage` |
| `PUT /v1/admin/roles/{name}/permissions` | framework | `fw.roles:manage` |
| `GET /v1/admin/users/{id}/roles` | framework | `fw.roles:manage` |
| `PUT, DELETE /v1/admin/users/{id}/roles/{name}` | framework | `fw.roles:manage` |
| `POST /v1/admin/users/{id}/ban`, `/unban` | framework | `fw.users:ban` |
| `POST /v1/realtime/token` | framework | Đã đăng nhập. Token kết nối WebSocket; chỉ có khi `.env` có `CENTRIFUGO_API_URL` |
| `POST /v1/realtime/subscribe-token` | framework | Đã đăng nhập. Token subscribe một channel; như trên |
| `PUT, DELETE /v1/push/devices/{token}` | framework | Đã đăng nhập. Đăng ký, hủy thiết bị nhận push; chỉ có khi `.env` có `PUSH_FCM_CREDENTIALS_FILE` |
| `GET /v1/push/devices` | framework | Đã đăng nhập. Thiết bị của mình; như trên |
| `GET, POST /v1/notes` | module notes | Đã đăng nhập. Danh sách note của mình (cursor), tạo note |
| `GET /v1/notes/by-page` | module notes | Đã đăng nhập. Danh sách theo số trang |
| `GET, PATCH, DELETE /v1/notes/{id}` | module notes | Chủ note, hoặc người có `notes:manage` |

- Role `admin` có mọi quyền, nên admin tạo bằng `cargo run -- create-admin` gọi được mọi route.
- Mọi lỗi có cùng dạng JSON: `{"error": {"code": "...", "message": "...", "details": [...], "request_id": "..."}}`.
- Thử từng route: http://127.0.0.1:3000/docs, bấm **Authorize**, dán access token.

## 3. Đăng nhập (GoTrue)

Chi tiết từng luồng (xác nhận email, quên mật khẩu, Google, Apple, xóa tài khoản): [auth.md](auth.md).

```mermaid
sequenceDiagram
    participant FE as Frontend
    participant G as GoTrue :9999
    participant A as App :3000
    FE->>G: POST /signup {email, password}
    G-->>FE: email có mã 6 số
    FE->>G: POST /verify {type: "signup", email, token}
    FE->>G: POST /token?grant_type=password
    G-->>FE: access_token (JWT, 5 phút), refresh_token
    FE->>A: GET /v1/notes, Authorization: Bearer <access_token>
    A->>A: kiểm tra chữ ký JWT bằng JWT_SECRET, kiểm tra danh sách thu hồi (Redis)
    A-->>FE: 200
    FE->>G: POST /token?grant_type=refresh_token (trước khi hết 5 phút)
    FE->>A: POST /v1/auth/logout
    A->>G: logout phiên này
```

- App không gọi GoTrue ở mỗi request: nó tự kiểm tra JWT bằng `JWT_SECRET`, cùng secret với GoTrue (cả hai lấy từ `.env`).
- App gọi GoTrue khi logout, ban/unban, xóa tài khoản và `create-admin`.
- Phải xác nhận email (mã 6 số hoặc link) mới đăng nhập được; khi dev, email nằm trong Mailpit. Quên mật khẩu dùng mã tương tự.
- Mật khẩu tối thiểu 8 ký tự. Google và Apple có sẵn cấu hình, tắt mặc định.

## 4. Phân quyền

| Role | Có quyền gì | Ai có |
|---|---|---|
| `admin` | Mọi quyền | User tạo bằng `create-admin`, hoặc được `grant-role --role admin` |
| `member` | Permission đánh dấu `granted_to_member` | Mọi user đã đăng nhập (ngầm định, không cần gán) |
| Role tự tạo | Permission admin chọn | Admin gán qua `/v1/admin/...` hoặc `cargo run -- grant-role` |

| Permission | Của | `member` có sẵn |
|---|---|---|
| `fw.roles:manage` | framework | Không |
| `fw.users:ban` | framework | Không |
| `notes:create`, `notes:update`, `notes:delete` | notes | Có (chỉ với note của mình) |
| `notes:manage` | notes | Không (đọc, sửa, xóa mọi note) |

- Lúc khởi động, framework ghi mọi permission khai báo trong code vào bảng `fw.permissions`.
- Framework kiểm tra permission; module tự kiểm tra quyền sở hữu (`notes/src/application.rs`).
- Quyền của user được cache trong Redis 60 giây (`RBAC_CACHE_TTL_SECS`) và bị xóa ngay khi role hoặc permission đổi.

## 5. Middleware

Mọi request đi qua các lớp này, thứ tự từ ngoài vào:

| Lớp | Mặc định | Chỉnh bằng (`.env`) |
|---|---|---|
| Request id (`x-request-id`), access log, bắt panic thành 500 | Luôn bật | `RUST_LOG`, `LOG_FORMAT` (`pretty` hoặc `json`) |
| CORS | Cho phép `http://localhost:5173` | `CORS_ALLOWED_ORIGINS` (cách nhau bằng dấu phẩy, `*`, hoặc để trống để tắt) |
| Rate limit toàn cục theo IP | **Tắt** | `RATE_LIMIT_PER_MINUTE` (vd `600`), `RATE_LIMIT_BURST` (`>0`: Token Bucket) |
| Timeout | 30 giây | `HTTP_REQUEST_TIMEOUT_SECS` (`0` để tắt) |
| Giới hạn body | 2 MiB | `HTTP_BODY_LIMIT_BYTES` |
| Kiểm tra token, quyền | Khi handler cần (`AuthUser`, `Principal`) | `JWT_*`, `AUTH_REVOCATION_FAIL_MODE` |
| 404, 405 dạng JSON | Luôn bật | |

Sau reverse proxy, đặt `TRUSTED_PROXY_HOPS` để rate limit theo IP thật của client.

## 6. Redis

| Dùng cho | Key | Redis lỗi thì |
|---|---|---|
| Token bị thu hồi (logout, ban) | `fw:revoked:*` | Mặc định cho qua (`AUTH_REVOCATION_FAIL_MODE=open`); `closed` thì trả 503 |
| Cache quyền | `fw:rbac:*` | Đọc thẳng từ DB |
| Bộ đếm rate limit | `fw:rl:*` | Cho qua |

Redis không chứa dữ liệu chính; mất dữ liệu Redis không mất gì quan trọng. Mọi lệnh có timeout 50 ms và một circuit breaker: Redis treo thì app bỏ qua Redis ngay, không làm chậm request.

## 7. Rate limit

| Ở đâu | Giới hạn | Kiểu |
|---|---|---|
| Toàn bộ app | Tắt (bật bằng `RATE_LIMIT_PER_MINUTE`) | Theo IP |
| Route `/v1/notes...` | 120 request/phút/user | Sliding Window (`notes/src/http.rs`: `RateLimit::per_minute("notes.api", 120).per_user()`) |

- `.per_user()` đếm theo user đã đăng nhập (token hợp lệ), nên nhiều người dùng chung một IP (mạng di động, wifi công ty) không chặn lẫn nhau. Request không có token hoặc token sai vẫn đếm theo IP. Bỏ `.per_user()` thì đếm theo IP.
- Vượt giới hạn: `429 rate_limited` kèm header `Retry-After`.

Giới hạn riêng cho một thao tác (ví dụ tạo tối đa 10 note/phút) viết trong handler:

```rust
s.limiter.check("notes.create", principal.user_id(), Quota::per_minute(10).burst(3)).await?;
```

(`limiter` lấy từ `ctx.rate_limiter` khi tạo state của module; example `minimal` của framework có ví dụ đầy đủ.)

## 8. Job nền

`cargo run` chạy API, worker và bộ lập lịch cron trong cùng một process. Job lưu trong bảng `fw.jobs` (Postgres), được đẩy trong cùng transaction với dữ liệu.

| Job | Từ đâu | Khi nào |
|---|---|---|
| `fw.jobs.cleanup` | framework | Mỗi giờ (cron): xóa job đã xong lâu |
| `fw.realtime.publish` | framework | Mỗi lần code gửi event realtime |
| `fw.realtime.disconnect` | framework | Khi logout, ban, xóa tài khoản: ngắt WebSocket |
| `fw.users.delete` | framework | Khi user xóa tài khoản: xóa user trong GoTrue, dữ liệu ở mọi module, role, thiết bị push |
| `fw.push.send` | framework | Mỗi lần code gửi push: gửi tới mọi thiết bị của user, xóa token chết, thử lại thiết bị lỗi tạm thời |
| `fw.push.cleanup` | framework | Mỗi ngày 04:00 UTC (cron): xóa thiết bị không đăng ký lại sau 60 ngày |
| `notes.count_words` | notes | Sau khi tạo hoặc sửa note: điền `word_count` |

- Lỗi thì thử lại với backoff (mặc định 10 lượt), hết lượt thì `dead`.
- Xem: `cargo run -- jobs list`, `jobs list --status dead`, `jobs show <id>`; chạy lại: `jobs retry <id>`.
- Chạy tách: `cargo run -- serve --no-jobs` (chỉ API) và `cargo run -- worker` (chỉ job).
- Chỉnh: `JOBS_CONCURRENCY` (số job chạy cùng lúc, mặc định 4), `JOBS_DB_MAX_CONNECTIONS` (pool riêng của worker, mặc định `JOBS_CONCURRENCY + 2`).

## 9. Realtime (Centrifugo)

Bật vì `.env` có `CENTRIFUGO_API_URL`. Xóa dòng đó thì tắt: không có route `/v1/realtime/*`, code gửi event không làm gì.

| Channel | Ai nhận | Event của notes |
|---|---|---|
| `user:#<user_id>` | Mọi thiết bị của user đó, tự subscribe khi kết nối | `notes.changed {id, action}` khi tạo, sửa, xóa note |
| `notes:<note_id>` | Ai subscribe và đọc được note (policy trong `notes/src/lib.rs`) | `notes.word_counted {id, word_count}` |

```mermaid
sequenceDiagram
    participant FE as Frontend
    participant A as App :3000
    participant C as Centrifugo :8000
    FE->>A: POST /v1/realtime/token
    A-->>FE: token kết nối (5 phút)
    FE->>C: WebSocket connect(token) → tự subscribe user:#<id>
    FE->>A: POST /v1/realtime/subscribe-token {channel: "notes:<id>"}
    A-->>FE: token subscribe (hoặc 403)
    FE->>C: subscribe("notes:<id>", token)
    A->>C: (job) publish event
    C-->>FE: {id, event, ts, data}
```

- Logout ngắt mọi WebSocket của user với mã 3011 (client tự kết nối lại, thiết bị vừa logout bị từ chối); ban ngắt với mã 3503 (không kết nối lại).
- Event là tín hiệu có thay đổi, không đảm bảo thứ tự: khi nhận thì tải lại dữ liệu qua REST.
- Cấu hình namespace của Centrifugo nằm trong `docker/centrifugo/centrifugo.env`, sinh từ code bằng `cargo run -- realtime config > docker/centrifugo/centrifugo.env`. Chạy lại khi thêm namespace hoặc đổi `CORS_ALLOWED_ORIGINS`.

## 9b. Push notification (FCM)

**Tắt mặc định.** Bật bằng file service account của Firebase: tạo project Firebase, đặt file vào `secrets/firebase-service-account.json`, bỏ `#` ở dòng `PUSH_FCM_CREDENTIALS_FILE` trong `.env`. Hướng dẫn từng bước: [push.md](push.md).

- App mobile gửi token của Firebase SDK lên `PUT /v1/push/devices/{token}`; thiết bị gắn với phiên đăng nhập (logout, ban, xóa tài khoản thì bị xóa).
- Module gửi bằng `ctx.push.send(&mut tx, user_id, PushMessage::new(...))`; `notes` gửi khi quản trị viên sửa hoặc xóa note của người khác.
- Khi tắt: không có route `/v1/push/*`, lệnh gửi không làm gì.

## 10. Database

```
Postgres
├── database "postgres", schema "auth"   ← GoTrue (user, mật khẩu). App không đọc được
└── database "app"                       ← App, user app_user
    ├── schema "fw"                      ← framework
    │   ├── _sqlx_migrations             # migration đã chạy (của framework và mọi module)
    │   ├── roles, permissions, role_permissions, user_roles
    │   ├── jobs, cron_state
    │   └── push_devices                 # thiết bị nhận push
    └── schema "public"                  ← module
        └── notes
```

- Migration của framework và mọi module chạy tự động lúc `cargo run` (tắt bằng `DB_MIGRATE_ON_START=false`, rồi chạy riêng `cargo run -- migrate`).
- Bảng của module không có foreign key tới user của GoTrue (khác database); `owner_id` chỉ là UUID.

## 11. Lệnh CLI

| Lệnh | Làm gì |
|---|---|
| `cargo run` | = `serve`: API + worker + cron |
| `cargo run -- serve --no-jobs` | Chỉ API |
| `cargo run -- worker` | Chỉ worker và cron |
| `cargo run -- migrate` | Chạy migration rồi thoát |
| `cargo run -- create-admin --email <email>` | Tạo user trong GoTrue và gán role `admin` (mật khẩu nhập từ bàn phím) |
| `cargo run -- grant-role --user-id <uuid> --role <role>` | Gán role |
| `cargo run -- revoke-role --user-id <uuid> --role <role>` | Bỏ role |
| `cargo run -- jobs list\|show\|retry\|cancel\|purge-dead` | Xem và sửa hàng đợi job |
| `cargo run -- realtime config` | In cấu hình Centrifugo sinh từ code (không cần DB) |
| `cargo run -- healthcheck` | Gọi `GET /ready` của app đang chạy trên `127.0.0.1:PORT`, thoát 0 hoặc 1. Image Docker dùng lệnh này làm healthcheck (`/app/server healthcheck`), vì image không có curl |

## 12. Biến môi trường trong `.env`

| Nhóm | Biến | Ghi chú |
|---|---|---|
| Secret (do `scripts/init-env.sh` sinh) | `POSTGRES_PASSWORD`, `AUTH_DB_PASSWORD`, `APP_DB_PASSWORD`, `JWT_SECRET`, `REDIS_PASSWORD`, `CENTRIFUGO_API_KEY`, `CENTRIFUGO_TOKEN_SECRET` | Dùng chung cho compose và app |
| App | `APP_ENV`, `HOST`, `PORT` | `development`, `127.0.0.1`, `3000` |
| Kết nối | `DATABASE_URL`, `REDIS_URL`, `GOTRUE_URL`, `CENTRIFUGO_API_URL` | Địa chỉ `127.0.0.1` vì app chạy trên máy |
| HTTP | `CORS_ALLOWED_ORIGINS` | Centrifugo dùng cùng giá trị |
| Push | `PUSH_FCM_CREDENTIALS_FILE` (tắt mặc định) | [push.md](push.md) |
| Xác thực (chỉ compose đọc) | `AUTH_EMAIL_AUTOCONFIRM`, `AUTH_PASSWORD_MIN_LENGTH`, `AUTH_EXTERNAL_URL`, `AUTH_SITE_URL`, `AUTH_URI_ALLOW_LIST`, `SMTP_*`, `AUTH_GOOGLE_*`, `AUTH_APPLE_*`, `AUTH_IOS_BUNDLE_ID` | [auth.md](auth.md) |

Mọi biến khác có giá trị mặc định (bảng đầy đủ trong `docs/design.md` của framework); thêm vào `.env` khi cần đổi. Production dùng file riêng `deploy/.env` ([deploy.md](deploy.md), mục 3).

## 13. Lỗi đến từ đâu, frontend xử lý thế nào

Frontend nói chuyện với 3 dịch vụ (mục 1), và mỗi dịch vụ tự trả lỗi theo dạng riêng. Lỗi của GoTrue và Centrifugo **không đi qua app**, nên không có dạng `{error: {code, ...}}` của framework. Frontend xử lý theo từng nguồn.

| Nguồn | Khi nào | Dạng lỗi | Phân biệt bằng |
|---|---|---|---|
| App :3000 | Mọi `/v1/...` | `{"error": {"code", "message", "details", "request_id"}}` | `error.code` |
| GoTrue :9999 | Đăng ký, đăng nhập, refresh | `{"code": 400, "error_code": "...", "msg": "..."}` | `error_code` |
| Centrifugo :8000 | WebSocket | Mã đóng kết nối (close code) và `reason` | số mã |

Push notification không có lỗi phía app mobile: server gửi, Firebase SDK nhận. Lỗi gửi nằm trong log của server ([push.md](push.md), mục 7).

Ở production, ba dịch vụ cùng nằm sau `https://api.example.com` (GoTrue ở `/auth/v1`), dạng lỗi giữ nguyên. Có thêm hai nguồn lỗi đứng trước chúng:

| Nguồn | Khi nào | Dạng |
|---|---|---|
| Caddy | App hoặc GoTrue chưa chạy, đang khởi động lại | `503 {"error":{"code":"service_unavailable",...}}`, header `Retry-After: 5` |
| Cloudflare | Server không kết nối được (tunnel đứt, server tắt) | HTML, mã 502, 520–524, 530 |

Lỗi 5xx mà body không phải JSON thì coi là "máy chủ tạm thời không truy cập được" và thử lại sau ([deploy.md](deploy.md), mục 8).

### App (framework)

| Status | `error.code` | Frontend nên |
|---|---|---|
| 400 | `bad_request` | Lỗi của code frontend (sai kiểu, JSON hỏng) |
| 401 | `unauthorized`, `token_expired` | Refresh token qua GoTrue rồi gọi lại; refresh lỗi thì về trang đăng nhập |
| 401 | `session_revoked` | Phiên đã logout, user bị ban hoặc đã xóa tài khoản: về trang đăng nhập, không refresh |
| 403 | `forbidden` | Ẩn chức năng, báo không có quyền |
| 409 | `rbac.last_admin` | Admin cuối cùng không xóa được tài khoản hay role admin của mình |
| 404 | `not_found` | Không có, hoặc không có quyền xem (cố ý trả 404) |
| 422 | `validation_failed` | Hiện `details[].message` cạnh ô `details[].field` |
| 429 | `rate_limited` | Chờ theo header `Retry-After` (giây) rồi thử lại |
| 503 | `service_unavailable` | Thử lại sau |
| 500 | `internal_error` | Báo lỗi chung, kèm `request_id` để tra log |

### GoTrue

Lấy từ GoTrue v2.197 đang chạy trong compose:

| Tình huống | HTTP | Body |
|---|---|---|
| Đăng ký email đã có | 422 | `{"code":422,"error_code":"user_already_exists","msg":"User already registered"}` |
| Mật khẩu dưới 8 ký tự (`AUTH_PASSWORD_MIN_LENGTH`) | 422 | `{"code":422,"error_code":"weak_password","msg":"Password should be at least 8 characters.","weak_password":{"reasons":["length"]}}` |
| Email sai định dạng | 400 | `{"code":400,"error_code":"validation_failed","msg":"Unable to validate email address: invalid format"}` |
| Sai email hoặc mật khẩu | 400 | `{"code":400,"error_code":"invalid_credentials","msg":"Invalid login credentials"}` |
| Đăng nhập khi chưa xác nhận email | 400 | `{"code":400,"error_code":"email_not_confirmed","msg":"Email not confirmed"}` |
| Mã xác nhận sai, đã dùng hoặc hết hạn | 403 | `{"code":403,"error_code":"otp_expired","msg":"Token has expired or is invalid"}` |
| Gửi lại email quá nhanh | 429 | `{"code":429,"error_code":"over_email_send_rate_limit","msg":"For security purposes, you can only request this after N seconds."}` |
| Refresh token sai hoặc đã thu hồi (sau logout) | 400 | `{"code":400,"error_code":"validation_failed","msg":"Refresh token is not valid"}` |

- Dùng `error_code` để hiện thông báo (có thể dịch), `msg` là tiếng Anh.
- Refresh lỗi nghĩa là phiên đã hết: về trang đăng nhập.
- Có thể dùng thư viện [@supabase/auth-js](https://github.com/supabase/auth-js) trỏ thẳng vào GoTrue (`http://127.0.0.1:9999`): thư viện lo đăng nhập, lưu và tự refresh token, đổi lỗi thành đối tượng có `status` và `code`.

### Centrifugo

SDK [centrifuge-js](https://github.com/centrifugal/centrifuge-js) tự lo phần lớn: xin token mới trước khi hết hạn (gọi `getToken`), kết nối lại khi mạng rớt hoặc khi bị đóng với mã 3000–3499. Frontend chỉ cần:

1. **Trong `getToken`** (gọi `/v1/realtime/token` hoặc `/subscribe-token` của app): 401 hoặc 403 thì `throw new UnauthorizedError()`, SDK dừng hẳn (connection về `disconnected`, subscription về `unsubscribed`). Lỗi khác thì `throw new Error(...)`, SDK tự thử lại sau. Đoạn code mẫu: `README.md`, mục **Realtime**.
2. **Nghe sự kiện `disconnected`** để biết realtime đã dừng hẳn:

| Mã đóng | Ý nghĩa | SDK |
|---|---|---|
| 3011 | Framework: user vừa logout ở một thiết bị | Kết nối lại; thiết bị đã logout xin token bị 401 → `UnauthorizedError` → dừng |
| 3503 | Framework: user bị ban | Dừng, không kết nối lại |
| 3500 | Centrifugo: token sai (sai chữ ký, sai `aud`/`iss`) | Dừng. Thường do `CENTRIFUGO_TOKEN_SECRET` hoặc `centrifugo.env` không khớp với app |
| 3501 | Centrifugo: yêu cầu sai (ví dụ không có token) | Dừng |
| 3000–3499 khác | Lỗi tạm thời (server khởi động lại...) | Tự kết nối lại |

3. **Nghe `unsubscribed` của từng subscription**: policy từ chối (403 ở `subscribe-token`) hoặc server gọi `unsubscribe`.

Mã 3500, 3501 lấy từ Centrifugo v6.8.1 đang chạy (gửi token rác, gửi connect không có token).

### Vì sao không gom mọi lỗi qua app

Framework cố ý không làm proxy cho GoTrue (`design.md`, mục 5): làm proxy thì app phải viết lại mọi chức năng của GoTrue (đăng ký, đăng nhập, refresh, quên mật khẩu, OAuth, magic link) và mọi request đăng nhập đều đi qua app. Đổi lại, frontend phải xử lý ba dạng lỗi như trên; dùng hai SDK (`@supabase/auth-js`, `centrifuge-js`) thì phần lớn việc này đã có sẵn. Ở production, Caddy gom về một domain (mục 1) mà không đổi dạng lỗi.

## 14. Chưa có

- Lưu file: framework chỉ có trait `Storage`, chưa có implementation.
- CI.
- Chạy nhiều server: `deploy/` chạy mọi thứ trên một server.

## 15. Xem nhanh khi chạy

Log lúc `cargo run` khởi động cho biết những gì đang bật:

```
starting app="shop-api" mode="api+jobs" modules=["notes"]
database migrations up to date known=3
realtime enabled api_url=http://127.0.0.1:8000
push notifications disabled (PUSH_FCM_CREDENTIALS_FILE not set)
permissions synchronized declared=6 new=["fw.users:ban", "fw.roles:manage", "notes:create", ...]
http settings cors="http://localhost:5173" rate_limit_per_minute=0 ... body_limit_bytes=2097152
job worker started concurrency=4 jobs=["fw.jobs.cleanup", "fw.realtime.disconnect", "fw.realtime.publish", "notes.count_words"]
API docs at /docs, document at /openapi.json
http server listening addr=127.0.0.1:3000
```
