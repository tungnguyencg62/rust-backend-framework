# Phase 10: Đưa dự án lên production (Docker, Caddy, Cloudflare Tunnel)

Tài liệu tóm tắt Phase 10: kết quả là gì, code nằm ở đâu, một request đi từ app mobile tới server thế nào, đã kiểm tra gì, những lỗi tìm ra khi kiểm tra, và cách phát hành `v0.2.0`. Kế hoạch và các quyết định D1–D10: `docs/Phase_10_plan.md`. Quyết định thiết kế: `docs/design.md` mục 13. Hướng dẫn cho dự án sinh ra: `template/docs/deploy.md`.

## 1. Kết quả của Phase 10

- Một dự án tạo từ template chạy trên một server Linux bằng **một lệnh**: `docker compose -f deploy/docker-compose.yml up -d --build`. App mobile gọi một địa chỉ duy nhất `https://api.example.com`.
- **Cloudflare Tunnel**: service `cloudflared` gọi ra Cloudflare, server không mở cổng nào ra internet, không cần chứng chỉ trên server.
- **Caddy** gom ba dịch vụ về một domain: `/v1/*`, `/health`, `/ready` → app; `/auth/v1/*` → GoTrue (bỏ tiền tố); `/connection/websocket` → Centrifugo. Chặn `/auth/v1/admin*`, không mở API của Centrifugo, `/docs`, Adminer. Lấy IP thật từ `CF-Connecting-IP`. App hoặc GoTrue không trả lời thì trả `503 service_unavailable` dạng JSON của framework.
- Framework có **rate limit theo user**: `RateLimit::per_minute("notes.api", 120).per_user()`. Người dùng mạng di động chung IP (CGNAT) không chặn lẫn nhau. Module `notes` của template dùng API này.
- Lệnh mới **`healthcheck`**: gọi `/ready` của chính app, thoát 0 hoặc 1. Image không có curl nên Docker dùng lệnh này.
- **Image** của app: build trên `rust:1.99-trixie`, chạy trên `gcr.io/distroless/cc-debian13:nonroot` (uid 65532, không có shell), khoảng 63 MB.
- **`deploy/.env`** riêng cho production (tạo bằng `bash scripts/init-env.sh deploy/.env`), bắt buộc SMTP thật và xác nhận email.
- **Sao lưu**: `deploy/backup.sh` (`pg_dump` database `app` và `postgres` của GoTrue, giữ 14 bản).
- **Kiểm tra**: `scripts/check-deploy.sh` dựng toàn bộ stack production trên máy và chạy 29 kiểm tra.
- Phiên bản **0.2.0**: workspace và các crate nội bộ lên `0.2.0`, template trỏ `tag = "v0.2.0"`.

## 2. Cấu trúc code

Phần lớn nằm trong **template**, vì thứ được deploy là dự án sinh ra. Framework chỉ có thêm rate limit theo user và lệnh `healthcheck`.

```
crates/http/src/rate_limit.rs   # RateLimit::per_user(): key u:<user_id> hoặc ip:<ip>  (+ 2 test)
crates/http/Cargo.toml          # fw-http phụ thuộc fw-auth (xác minh token trước khi đếm)
crates/fw/src/cli.rs, app.rs    # lệnh healthcheck: GET http://127.0.0.1:PORT/ready
crates/fw/examples/minimal      # greetings.read đếm theo user
tests/e2e/tests/http.rs         # route_limits_count_per_user_not_per_ip
scripts/check-deploy.sh         ← mới: kiểm tra stack production trên máy
template/
├── Dockerfile                  ← mới: build nhiều tầng, cache BuildKit, HEALTHCHECK
├── .dockerignore               ← mới: không đưa .env, deploy/.env, secrets/, target/ vào image
├── deploy/                     ← mới: chỉ dùng trên server
│   ├── docker-compose.yml      #   caddy, cloudflared (profile tunnel), app, db, redis, auth, mail-templates, centrifugo
│   ├── Caddyfile               #   định tuyến, chặn, IP thật, lỗi JSON
│   ├── .env.example            #   domain, token tunnel, SMTP, Google, Apple, push
│   └── backup.sh               #   pg_dump hai database, giữ KEEP bản (mặc định 14)
├── scripts/init-env.sh         #   nhận tham số file: init-env.sh deploy/.env
├── modules/notes/src/http.rs   #   .per_user()
├── cargo-generate.toml         #   include thêm deploy/docker-compose.yml (tên project, tên image)
└── docs/deploy.md              ← mới
```

`fw-http` phụ thuộc thêm `fw-auth`. Thứ tự phụ thuộc không đổi chiều: `fw-auth` không phụ thuộc `fw-http`.

## 3. Thứ tự commit

| Commit | Nội dung |
|---|---|
| 10.1 | Ghi quyết định vào `design.md` (mục 7 và 13) |
| 10.2 | `RateLimit::per_user()` + unit test |
| 10.3 | Example `minimal` đếm `greetings.read` theo user; test e2e |
| 10.4 | Lệnh `healthcheck` |
| 10.5 | Template: `Dockerfile`, `.dockerignore` |
| 10.6 | Template: `deploy/docker-compose.yml`, `Caddyfile`, `deploy/.env.example`; `init-env.sh` nhận tham số file |
| 10.7 | Template: `notes` đếm theo user |
| 10.8 | Template: `deploy/backup.sh` |
| 10.9 | `scripts/check-deploy.sh` |
| 10.10 | `template/docs/deploy.md`; cập nhật `built-in.md` (production, lỗi của Caddy và Cloudflare, rate limit theo user, `healthcheck`), README, `module.md`, `auth.md` |
| 10.11 | Phiên bản 0.2.0, template trỏ `v0.2.0`; `template.md` (phát hành, nâng cấp dự án từ `v0.1.0`), quickstart, README |
| 10.12 | Tài liệu này; lộ trình trong `design.md` |

## 4. Các luồng

### Một request từ app mobile

```mermaid
sequenceDiagram
    participant M as App mobile
    participant CF as Cloudflare
    participant T as cloudflared
    participant C as Caddy :80
    participant A as app :3000
    participant G as GoTrue :9999
    M->>CF: https://api.example.com/v1/notes (TLS)
    CF->>T: qua Tunnel, kèm CF-Connecting-IP: 203.0.113.9
    T->>C: http://caddy:80/v1/notes
    Note over C: request đến từ mạng Docker (private_ranges)<br/>nên tin CF-Connecting-IP
    C->>A: X-Forwarded-For: 203.0.113.9
    Note over A: TRUSTED_PROXY_HOPS=1 → IP client = 203.0.113.9
    A-->>M: 200 JSON
    M->>CF: https://api.example.com/auth/v1/token?grant_type=password
    CF->>T: qua Tunnel, kèm CF-Connecting-IP
    T->>C: http://caddy:80/auth/v1/token
    C->>G: /token (bỏ /auth/v1), X-Forwarded-For: 203.0.113.9
    Note over G: GOTRUE_RATE_LIMIT_HEADER=X-Forwarded-For<br/>→ giới hạn đăng nhập theo IP thật
    G-->>M: access_token, refresh_token
```

Nếu ai đó gửi thẳng `CF-Connecting-IP` giả tới Caddy từ ngoài mạng Docker, Caddy không tin header đó. Với Tunnel, Caddy chỉ bind `127.0.0.1:8080` trên server, nên ngoài cloudflared chỉ có người đã SSH vào server gọi được.

### Rate limit theo user

```mermaid
flowchart LR
    R["Request tới route có<br/>RateLimit::...per_user()"] --> B{"Có Bearer token?"}
    B -->|không| IP["key ip:&lt;ip&gt;"]
    B -->|có| V{"Xác minh đầy đủ<br/>chữ ký, hạn, thu hồi"}
    V -->|sai, hết hạn, bị thu hồi| IP
    V -->|hợp lệ| U["key u:&lt;user_id&gt;<br/>user được giữ trong request"]
    IP --> L{"Còn hạn mức?"}
    U --> L
    L -->|không| E["429 rate_limited, Retry-After"]
    L -->|còn| H["Handler: AuthUser / Principal<br/>dùng lại user đã xác minh"]
```

- Token được xác minh **trước** khi đếm, nên không ai đốt được hạn mức của người khác bằng một token giả mang `sub` của nạn nhân.
- Request không có token hợp lệ vẫn đi tiếp tới handler, handler trả 401 như cũ.
- Key Redis: `fw:rl:sw:notes.api:u:<user_id>` và `fw:rl:sw:notes.api:ip:<ip>`, hai nhóm không lẫn nhau.

### Cài lần đầu và cập nhật

```mermaid
flowchart TB
    subgraph first["Lần đầu (deploy.md mục 2, 3)"]
        direction TB
        a1["Cloudflare: tạo Tunnel,<br/>public hostname api → caddy:80"] --> a2["git clone dự án lên server"]
        a2 --> a3["init-env.sh deploy/.env<br/>điền API_DOMAIN, token, SMTP"]
        a3 --> a4["secrets/ (nếu dùng push)"]
        a4 --> a5["up -d --build"]
        a5 --> a6["run --rm app create-admin"]
    end
    subgraph update["Cập nhật (mục 4)"]
        direction TB
        b1["git pull"] --> b2["up -d --build<br/>chỉ biên dịch phần đổi"]
        b2 --> b3["container cũ: SIGTERM, tắt êm 20 giây<br/>container mới: migration, /ready"]
    end
    first --> update
```

Trong vài giây chuyển container, Caddy trả `503 service_unavailable` kèm `Retry-After: 5`; app mobile thử lại.

### Lỗi app mobile có thể nhận ở production

| Nguồn | Khi nào | Dạng |
|---|---|---|
| App | Mọi `/v1/...` | `{"error": {"code", "message", "details", "request_id"}}` |
| GoTrue | `/auth/v1/...` | `{"code", "error_code", "msg"}` |
| Centrifugo | WebSocket | Mã đóng kết nối |
| **Caddy** (mới) | App hoặc GoTrue chưa chạy, đang khởi động lại | `503 {"error":{"code":"service_unavailable"}}`, `Retry-After: 5` |
| **Cloudflare** (mới) | Tunnel đứt, server tắt | HTML, mã 502, 520–524, 530 |

Ghi trong `template/docs/built-in.md` mục 13 và `deploy.md` mục 8.

## 5. Đã kiểm tra

**Unit test** (2 test mới trong `fw-http`): token hợp lệ cho key `u:<user_id>` và user được giữ lại cho handler; không có token, `Bearer` với chuỗi không phải JWT, header `Basic` đều cho key `ip:<ip>`. Token đã thu hồi hoặc hết hạn đi cùng đường với token sai: extractor `AuthUser` (xác minh chữ ký, hạn, thu hồi) trả lỗi, key theo IP.

**Test e2e** (`bash scripts/e2e.sh`): 37 test, 1 mới:

| Test | Kiểm tra |
|---|---|
| `route_limits_count_per_user_not_per_ip` | Hai user cùng IP (máy chạy test). User thứ nhất bị `429` sau hơn 120 request trong một phút; user thứ hai cùng IP vẫn nhận `200` |

Kiểm tra rằng test bắt được lỗi thật: tạm bỏ `.per_user()` ở example → user thứ hai bị `429` vì dùng chung bộ đếm IP, test thất bại; trả lại code thì qua.

**`bash scripts/check-deploy.sh`**: sinh một dự án vào `/tmp/fw-deploy-check` (ngoài repo), trỏ `fw` vào bản chép của framework đang sửa, build image, chạy `deploy/docker-compose.yml` (Caddy ở `127.0.0.1:18080`, Mailpit thay SMTP thật, FCM giả). Cloudflare được thay bằng header `CF-Connecting-IP` giả lập. 29 kiểm tra, tất cả qua:

| Nhóm | Kiểm tra |
|---|---|
| `deploy/.env`, image | Secret (`.env`, `deploy/.env`, `secrets/`) không vào build context; image chạy bằng user không phải root |
| Stack | App ready qua Caddy; container app `healthy` (lệnh `healthcheck`) |
| Port | Chỉ Caddy (và Mailpit của script) mở port; Postgres, Redis, GoTrue, Centrifugo không |
| Định tuyến và chặn | `/docs`, `/openapi.json` tắt; `/auth/v1/admin/users` → 404; API của Centrifugo không mở; đường dẫn lạ → 404 JSON; GoTrue qua `/auth/v1`; WebSocket upgrade qua `/connection/websocket` |
| Đăng ký | Email xác nhận chứa link `https://API_DOMAIN/auth/v1/verify...`; đăng nhập được sau khi xác nhận; tạo note qua Caddy; log của GoTrue không có cảnh báo thiếu header IP (`GOTRUE_RATE_LIMIT_HEADER` nhận được `X-Forwarded-For`) |
| IP thật, giới hạn | Một IP không token bị giới hạn; IP khác có hạn mức riêng; một user bị `429` sau 120 request/phút; user khác cùng IP không bị |
| CLI | `create-admin`, `jobs list` qua `docker compose run --rm app` |
| Push | Đăng ký thiết bị; chủ note nhận push khi admin sửa note (FCM giả nhận được) |
| Sao lưu | `backup.sh` giữ đúng `KEEP` bản mỗi database; bản của `app` có bảng `notes` |
| App tắt | Caddy trả JSON khi app dừng; app tắt êm (`shutdown complete`); log của app không có `ERROR` |

**Nâng cấp từ `v0.1.0`**: lấy `template/` ở tag `v0.1.0` (`git archive`), trỏ `fw` vào framework hiện tại → `cargo clippy -D warnings` và `cargo test` qua, không cần sửa code. Ghi trong `docs/template.md` mục 6.

**`bash scripts/check-template.sh`**: `template OK` với template trỏ `v0.2.0`.

**Chưa kiểm tra**: Cloudflare thật (cần domain và tài khoản của bạn), SMTP thật, Google và Apple thật, Firebase thật, app Kotlin và Flutter thật.

## 6. Lỗi tìm ra khi kiểm tra

| Hiện tượng | Nguyên nhân | Sửa |
|---|---|---|
| Link trong email xác nhận thành `https://api.example.com/verify` (thiếu `/auth/v1`) | GoTrue bỏ phần đường dẫn của `API_EXTERNAL_URL` khi tạo link | `API_EXTERNAL_URL=https://${API_DOMAIN}` và `GOTRUE_MAILER_URLPATHS_*=/auth/v1/verify` |
| `docker compose` dừng, đòi `CLOUDFLARE_TUNNEL_TOKEN` khi thử không có tunnel | Compose kiểm tra biến bắt buộc (`:?`) cả ở service của profile đang tắt | `TUNNEL_TOKEN: ${CLOUDFLARE_TUNNEL_TOKEN:-}`; cloudflared tự báo lỗi nếu bật profile mà thiếu token |
| Caddy không khởi động với `handle /v1/* /health /ready` | `handle` chỉ nhận một đường dẫn | Matcher có tên: `@app path /v1/* /health /ready` |
| Sinh dự án trong repo framework làm hỏng `Cargo.toml` gốc | cargo-generate thêm dự án vừa tạo vào workspace bao quanh | `check-deploy.sh` sinh dự án ở `/tmp/fw-deploy-check` |
| File service account không đọc được trong container | Image chạy bằng uid 65532 | `deploy.md` mục 3: `chown 65532:65532` và `chmod 400` |

## 7. Hạn chế còn lại

- Chưa thử Cloudflare thật. Lần deploy đầu lên VPS nên làm theo `template/docs/deploy.md` từ mục 2 và kiểm tra theo mục 11.
- Một server, một instance app. Framework chạy được nhiều instance (job, cron, migration an toàn), nhưng compose và tài liệu chỉ cho một.
- Build image ngay trên server cần 2–4 GB RAM. Server nhỏ hơn thì build ở nơi khác và đẩy lên registry (`deploy.md` mục 9).
- Bản sao lưu nằm trên cùng server; chép ra ngoài là việc của người vận hành (`deploy.md` mục 5 gợi ý `rclone`, `rsync`).
- Chưa có CI, giám sát (Prometheus, cảnh báo), gom log.
- GoTrue giới hạn đăng nhập theo IP với hạn mức mặc định. Người dùng CGNAT đông có thể bị `429` khi đăng nhập; cách nâng hạn mức ở `deploy.md` mục 7.

## 8. Phát hành `v0.2.0`

`v0.2.0` gồm Phase 8 (xác nhận email, quên mật khẩu, Google, Apple, xóa tài khoản), Phase 9 (push notification) và Phase 10 (rate limit theo user, `healthcheck`, deploy). Các commit chưa được push. Theo `docs/template.md` mục 4:

```sh
cd /media/tungnguyen/DuLieu22/bt/rust/projects/download_git/rust-order-1-main/rust-backend-framework
git status                    # nothing to commit, working tree clean
git push origin main
git tag -a v0.2.0 -m "v0.2.0: email confirmation, Google and Apple sign-in, account deletion, push notifications (FCM), per-user rate limits, production deploy (Dockerfile, Caddy, Cloudflare Tunnel)"
git push origin v0.2.0
```

Sau khi đẩy tag, thử tạo dự án từ GitHub:

```sh
cd /tmp
cargo generate --git https://github.com/tungnguyencg62/rust-backend-framework --tag v0.2.0 template --name shop-api
cd shop-api && bash scripts/init-env.sh && docker compose up -d && cargo run
```

Dự án tạo từ `v0.1.0` nâng cấp theo `docs/template.md` mục 6.

## 9. Lộ trình

| Phase | Nội dung | Trạng thái |
|---|---|---|
| 0–7 | Kernel, auth, RBAC, HTTP, job, realtime, template, e2e | Xong, `v0.1.0` |
| 8–10 | Xác thực cho production, push notification, deploy | Xong, `v0.2.0` |
| sau | CI (GitHub Actions: clippy, test, e2e, check-template, check-deploy, build image) | Chưa lên lịch |
| sau | Implementation thật cho `Storage` (S3 hoặc tương thích) | Chưa lên lịch |
