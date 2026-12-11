# Kế hoạch Phase 10: đưa dự án lên production

**Đã làm xong**: kết quả, kiểm tra và hạn chế ở `docs/Phase_10.md`. Phần dưới là kế hoạch lúc duyệt, giữ nguyên để đối chiếu (một số chi tiết đổi khi làm, ví dụ image dùng Debian 13 thay vì 12, `API_EXTERNAL_URL` không có `/auth/v1`). Viết khi còn đánh số là Phase 8; sau đó thứ tự đổi thành 8 Xác thực → 9 Push notification → 10 Deploy. Khi bắt đầu Phase 10, nội dung được ghi vào `docs/design.md` (commit 10.1) rồi mới code.

Đã chốt: một domain `api.example.com`, Caddy làm reverse proxy, Cloudflare đứng trước, frontend là app mobile (Kotlin, Flutter). Mọi quyết định D1–D10 ở mục 6 theo đề xuất.

**Cập nhật sau Phase 8 và 9:**
- D7 đổi: production **bắt buộc** SMTP thật và xác nhận email (`AUTH_EMAIL_AUTOCONFIRM=false`), vì đăng nhập Google chỉ an toàn khi email được xác minh (`design.md` mục 5). Thêm vào `deploy/.env.example`: SMTP, Google, Apple, `SITE_URL`, `URI_ALLOW_LIST`.
- Service `mail-templates` (Phase 8) có mặt ở compose production; Caddy có thể phục vụ mẫu email thay cho service riêng.
- Push notification (Phase 9): file service account của Firebase được mount vào container app bằng secret của Docker (không nằm trong image, không qua git); `deploy/.env.example` có `PUSH_FCM_CREDENTIALS_FILE` trỏ tới file đó. `check-deploy.sh` kiểm tra push với FCM giả.

## 1. Mục tiêu

Một dự án tạo từ template có thể chạy trên một VPS Linux với một lệnh `docker compose up -d`. App mobile gọi một địa chỉ duy nhất `https://api.example.com`.

1. Rate limit theo user cho route cần đăng nhập (người dùng mobile chung IP qua CGNAT không chặn lẫn nhau).
2. Dockerfile cho app: image nhỏ, chạy bằng user không phải root.
3. Compose production: Caddy, app, GoTrue, Centrifugo, Postgres, Redis trong mạng nội bộ; không mở port DB, Redis, Adminer ra ngoài.
4. Cấu hình Cloudflare, GoTrue, Centrifugo, app đúng cho production và mobile.
5. Tài liệu deploy từng bước, gồm cập nhật phiên bản và sao lưu.
6. Kiểm tra trên máy bằng một script; phát hành `v0.2.0`.

## 2. Kiến trúc production

```mermaid
flowchart LR
    M["App mobile<br/>Kotlin / Flutter"] -->|"https / wss<br/>api.example.com"| CF["Cloudflare<br/>TLS, DDoS, WAF"]
    CF -->|"Tunnel (D1-a)<br/>hoặc 443 + Origin cert (D1-b)"| CD
    subgraph vps["VPS: docker compose, mạng nội bộ"]
        CD["Caddy :80<br/>định tuyến"]
        A["app :3000"]
        G["GoTrue :9999"]
        C["Centrifugo :8000"]
        P[("Postgres")]
        R[("Redis")]
    end
    CD -->|"/v1/*, /health, /ready"| A
    CD -->|"/auth/v1/* (bỏ tiền tố)"| G
    CD -->|"/connection/websocket"| C
    A --> P & R
    A -->|"nội bộ"| G & C
    G --> P
```

| Đường dẫn | Tới | Ghi chú |
|---|---|---|
| `/v1/*`, `/health`, `/ready` | app | `/docs` tắt (`APP_ENV=production`) |
| `/auth/v1/*` | GoTrue (bỏ `/auth/v1`) | Chặn `/auth/v1/admin*` |
| `/connection/websocket` | Centrifugo | Không mở `/api`, admin, `/health` của Centrifugo |
| Còn lại | 404 | |

IP thật của client: Cloudflare gửi header `CF-Connecting-IP`. Caddy ghi giá trị đó vào `X-Forwarded-For` khi chuyển cho app và GoTrue. Chỉ Cloudflare vào được Caddy, nên header này không bị giả. App đặt `TRUSTED_PROXY_HOPS=1`.

## 3. Code nằm ở đâu

Phần lớn nằm trong **template** (thứ được deploy là dự án sinh ra). Chỉ rate limit theo user (và tùy chọn lệnh `healthcheck`) là sửa **framework**.

| Phần | Repo framework | Template (dự án sinh ra) |
|---|---|---|
| Rate limit theo user | `crates/http` (+ `crates/auth` hoặc `crates/fw`), test, `design.md` | `modules/notes/src/http.rs` dùng API mới |
| Lệnh `app healthcheck` (nếu chọn D4-a) | `crates/fw/src/cli.rs`, `app.rs` | dùng trong compose |
| Dockerfile, `.dockerignore` | | `Dockerfile`, `.dockerignore` |
| Compose production, Caddy | | `deploy/docker-compose.yml`, `deploy/Caddyfile` |
| Biến môi trường production | | `deploy/.env.example`; `scripts/init-env.sh` nhận tham số file |
| Sao lưu (nếu chọn D9-a) | | `deploy/backup.sh` |
| Tài liệu deploy | `README.md`, `docs/template.md` trỏ tới | `docs/deploy.md`, cập nhật `docs/built-in.md`, `README.md` |
| Kiểm tra | `scripts/check-deploy.sh`, test e2e cho rate limit theo user | |
| Phiên bản | tag `v0.2.0` (bạn tạo) | `Cargo.toml`: `tag = "v0.2.0"` |

Dự án sinh ra sẽ có thêm:

```
shop-api/
├── Dockerfile               ← mới
├── .dockerignore            ← mới
├── deploy/                  ← mới: chỉ dùng trên server
│   ├── docker-compose.yml   #   Caddy, app, GoTrue, Centrifugo, Postgres, Redis (không Adminer)
│   ├── Caddyfile
│   ├── .env.example         #   biến production: domain, secret, SMTP, Cloudflare
│   └── backup.sh            #   (D9)
├── docs/deploy.md           ← mới
├── docker-compose.yml       #   giữ nguyên: hạ tầng khi dev
└── ...
```

## 4. Các phần việc

### A. Rate limit theo user (framework)

Hiện tại `RateLimit::per_minute("notes.api", 120)` đếm theo IP. Qua mạng di động, nhiều người dùng chung một IP nên chặn lẫn nhau.

Đề xuất API (D2-a):

```rust
RateLimit::per_minute("notes.api", 120).per_user().apply(routes)
```

- Request có token hợp lệ: đếm theo `user_id`. Token được xác minh đầy đủ (chữ ký, thu hồi) trước khi đếm, để người khác không đốt được hạn mức của nạn nhân (lý do giới hạn toàn cục chỉ theo IP, `design.md` mục 7).
- Không có token hoặc token sai: đếm theo IP ở bucket riêng; handler vẫn trả 401 như bình thường.
- Kết quả xác minh được cache trong request, nên `AuthUser`/`Principal` của handler không xác minh lại lần hai.
- Key Redis: `fw:rl:sw:notes.api:u:<user_id>` và `...:ip:<ip>`.
- Module `notes` của template chuyển sang `.per_user()`.

### B. Dockerfile (template)

- Build nhiều tầng. Tầng build: `rust:<phiên bản>-bookworm`, `cargo build --release`, dùng cache mount của BuildKit cho registry, git và `target`, nên build lại chỉ tốn vài chục giây. Tầng chạy: `gcr.io/distroless/cc-debian12:nonroot` (glibc, chứng chỉ CA, user không phải root).
- Migration đã được nhúng vào binary (`sqlx::migrate!`), không cần chép thư mục `migrations/`.
- Image chỉ có một binary; `ENTRYPOINT ["/app/server"]`, mặc định chạy `serve`.
- Khi build, Cargo tải framework từ GitHub theo tag, nên máy build cần internet.
- Build release cần khoảng 2–4 GB RAM; VPS 1 GB cần swap hoặc build ở máy khác (D5).

### C. Compose production + Caddy (template/deploy)

- Một mạng nội bộ; **chỉ Caddy** nhận kết nối từ ngoài (hoặc không service nào, nếu dùng Tunnel).
- `app`: `build: ..` (hoặc `image:` nếu dùng registry), `APP_ENV=production`, `HOST=0.0.0.0`, địa chỉ nội bộ (`db:5432`, `redis:6379`, `http://auth:9999`, `http://centrifugo:8000`), `TRUSTED_PROXY_HOPS=1`, `LOG_FORMAT=json`, `restart: unless-stopped`, healthcheck (D4).
- Postgres, Redis: volume riêng, không có `ports:`. Init script dùng lại `docker/postgres/init`.
- GoTrue: `API_EXTERNAL_URL=https://api.example.com/auth/v1`, `SITE_URL`, `URI_ALLOW_LIST` (deep link của app mobile, ví dụ `myapp://auth-callback`), `RATE_LIMIT_HEADER` (D8), SMTP (D7), `REQUEST_ID_HEADER=X-Request-Id`.
- Centrifugo: dùng lại `docker/centrifugo/centrifugo.env`; secret từ `deploy/.env`.
- Caddy: các quy tắc ở mục 2, giới hạn body, timeout > 30 giây, ghi `X-Forwarded-For` từ `CF-Connecting-IP`, trả JSON cho 502/504 (lỗi khi app không chạy), log JSON.
- Nếu chọn Tunnel (D1-a): thêm service `cloudflared` với `TUNNEL_TOKEN` từ `deploy/.env`.
- Không có Adminer. Xem DB qua SSH tunnel (hướng dẫn trong `deploy.md`).

### D. Cloudflare, GoTrue, mobile

Ghi trong `deploy.md`, không phải code:

- **Cloudflare:** DNS hoặc Tunnel cho `api.example.com`; SSL "Full (strict)" (D1-b) hoặc Tunnel; bật WebSocket (mặc định bật).
  - **Tắt Bot Fight Mode và Browser Integrity Check cho `api.example.com`** (hoặc tạo quy tắc WAF bỏ qua). Không tắt thì app mobile có thể nhận trang thử thách HTML thay vì JSON.
  - Cloudflare đóng WebSocket im lặng sau 100 giây; Centrifugo ping mỗi 25 giây nên không bị ảnh hưởng.
- **Lỗi từ Cloudflare** (520–524, trang HTML) là nguồn lỗi thứ tư mà app mobile phải xử lý; bổ sung vào `built-in.md` mục 13.
- **GoTrue sau proxy:** đã kiểm tra mã nguồn GoTrue v2.197. **Khi không đặt `GOTRUE_RATE_LIMIT_HEADER`, GoTrue không giới hạn `/token` và các endpoint khác theo IP**, kể cả trong compose dev hiện tại. Production phải đặt biến này (D8).
- **App mobile:** `CORS_ALLOWED_ORIGINS` để trống (app native không bị CORS); SDK đề xuất: `supabase-kt` / `supabase_flutter` cho GoTrue (URL gốc `https://api.example.com`), `centrifuge-java` / `centrifuge-dart` cho realtime (`wss://api.example.com/connection/websocket`).

### E. Tài liệu deploy (template/docs/deploy.md)

1. Chuẩn bị: VPS Linux (RAM, đĩa), Docker, domain trên Cloudflare.
2. Cloudflare: Tunnel hoặc DNS và chứng chỉ origin; các cài đặt ở mục D.
3. Trên server: lấy code (git clone dự án), `bash scripts/init-env.sh deploy/.env`, điền domain, Cloudflare, SMTP.
4. `docker compose -f deploy/docker-compose.yml up -d --build`; kiểm tra `https://api.example.com/ready`.
5. Tạo admin: `docker compose -f deploy/docker-compose.yml run --rm app create-admin --email ...`.
6. Cập nhật phiên bản: `git pull`, `up -d --build`. Migration chạy khi app khởi động; app tắt êm (graceful shutdown).
7. Sao lưu và khôi phục Postgres (cả database `app` và `postgres` của GoTrue).
8. Log, xem job (`run --rm app jobs list`), xem DB qua SSH tunnel.
9. Sự cố thường gặp: 502 từ Caddy, trang thử thách của Cloudflare, `invalid token` (3500) do lệch secret, đầy đĩa.

### F. Kiểm tra

Không thể thử Cloudflare thật hay app mobile thật trên máy. Script `scripts/check-deploy.sh` (repo framework) kiểm tra mọi thứ còn lại:

| Kiểm tra | Cách |
|---|---|
| Image build được, chạy bằng user không phải root, kích thước | sinh dự án, `docker build` |
| Stack production khởi động, migration chạy, `/ready` qua Caddy | `deploy/docker-compose.yml` với `localhost` thay domain |
| Định tuyến | signup và login qua `/auth/v1`, CRUD `/v1/notes`, WebSocket qua `/connection/websocket` |
| Chặn | `/auth/v1/admin/*` → 404, `/api` của Centrifugo → 404, `/docs` → 404, port 5432/6379/9999/8000 không mở ra ngoài |
| IP thật | Gửi `CF-Connecting-IP` giả lập, thấy đúng IP trong log và rate limit của app, GoTrue |
| Rate limit theo user | Hai user cùng IP không chặn nhau; một user vượt hạn mức → 429 |
| Lỗi khi app tắt | Caddy trả 502 dạng JSON |
| Tắt êm | `docker compose stop app` → log `shutdown complete` |
| `create-admin`, `jobs list` qua `run --rm app` | chạy thật |

Thêm test e2e cho `.per_user()` (example `minimal` dùng API mới); `scripts/e2e.sh` và `check-template.sh` vẫn phải qua.

### G. Phát hành `v0.2.0`

Phiên bản có API mới (`.per_user()`), template mới (Dockerfile, deploy), và các sửa từ sau `v0.1.0` (`Cargo.toml.liquid`, `built-in.md`). Template đổi `tag = "v0.2.0"` ở commit cuối; bạn push và tạo tag theo `docs/template.md` mục 4.

## 5. Commit dự kiến

| Commit | Nội dung |
|---|---|
| 10.1 | Ghi quyết định vào `design.md` |
| 10.2 | `RateLimit::per_user()` + unit test |
| 10.3 | Example `minimal` dùng `per_user`, test e2e |
| 10.4 | (D4-a) Lệnh `app healthcheck` |
| 10.5 | Template: `Dockerfile`, `.dockerignore` |
| 10.6 | Template: `deploy/docker-compose.yml`, `Caddyfile`, `deploy/.env.example`, `init-env.sh` nhận tham số file |
| 10.7 | Template: `notes` dùng `per_user` |
| 10.8 | (D9-a) Template: `deploy/backup.sh` |
| 10.9 | `scripts/check-deploy.sh` |
| 10.10 | Template: `docs/deploy.md`; cập nhật `built-in.md` (production, lỗi của Cloudflare, GoTrue rate limit), README |
| 10.11 | Template trỏ `v0.2.0`; `docs/template.md`, `README.md` của framework |
| 10.12 | `docs/Phase_10.md` |

## 6. Quyết định cần bạn chọn

| # | Câu hỏi | Lựa chọn | Đề xuất |
|---|---|---|---|
| D1 | Cloudflare kết nối tới server thế nào? | **a.** Cloudflare Tunnel: service `cloudflared` gọi ra Cloudflare, server **không mở cổng nào**, không cần chứng chỉ trên server<br>**b.** Mở cổng 443, chứng chỉ Cloudflare Origin (sống 15 năm), firewall chỉ cho IP của Cloudflare | **a**: ít bước, ít rủi ro cấu hình firewall sai; đã chọn Cloudflare nên không thêm phụ thuộc mới |
| D2 | Rate limit theo user | **a.** API mới `.per_user()` như mục 4A<br>**b.** Không thêm API, module tự gọi `ctx.rate_limiter.check(..., principal.user_id(), ...)` trong từng handler | **a**: một dòng cho cả nhóm route |
| D3 | Hạn mức của `notes` | Giữ 120 request/phút nhưng theo user | Giữ 120/phút/user |
| D4 | Healthcheck của container app (image distroless không có `curl`) | **a.** Lệnh mới `app healthcheck` (gọi `/ready` của chính nó)<br>**b.** Image chạy có `curl` (nặng hơn khoảng 50 MB)<br>**c.** Không có healthcheck | **a**: nhỏ, dùng được cho mọi dự án |
| D5 | Build image ở đâu? | **a.** Trên server: `up -d --build`<br>**b.** Trên máy dev hoặc CI, đẩy lên registry (GHCR), server chỉ `pull` | **a** trước (đơn giản), `deploy.md` ghi cách **b**; CI làm sau |
| D6 | File biến môi trường production | **a.** `deploy/.env` riêng, chỉ có biến production<br>**b.** Dùng chung `.env` ở gốc, compose ghi đè địa chỉ | **a**: dev và production không lẫn nhau; mỗi môi trường vẫn chỉ một file |
| D7 | Email (GoTrue) ở production | ~~a. Chưa có SMTP thì giữ `AUTOCONFIRM=true`~~<br>**b.** Bắt buộc SMTP, `AUTOCONFIRM=false` | **b** (đổi sau Phase 8) |
| D8 | Rate limit của GoTrue | Đặt `GOTRUE_RATE_LIMIT_HEADER=X-Forwarded-For` (Caddy ghi IP từ Cloudflare); giữ hạn mức mặc định của GoTrue, ghi trong `deploy.md` cách nâng nếu người dùng CGNAT bị chặn | Đồng ý? |
| D9 | Sao lưu Postgres | **a.** Script `deploy/backup.sh` (`pg_dump` hai database, giữ N bản) + hướng dẫn cron<br>**b.** Chỉ hướng dẫn trong tài liệu | **a** |
| D10 | Phiên bản phát hành | `v0.2.0` (có API mới) | `v0.2.0` |

## 7. Giới hạn của phase này

- Không thử được Cloudflare thật (cần domain và tài khoản của bạn) hay app mobile thật. Phần Cloudflare được kiểm tra bằng cách giả lập header; lần deploy đầu tiên lên VPS thật nên làm cùng nhau theo `deploy.md`.
- Một server, một instance app. Nhiều instance (load balancing) đã được framework hỗ trợ (job, cron, migration an toàn khi chạy nhiều instance) nhưng compose và tài liệu chỉ cho một instance.
- Chưa có CI, chưa có giám sát (Prometheus, cảnh báo).

## 8. Lộ trình

| Phase | Nội dung | Trạng thái |
|---|---|---|
| 8 | Xác thực: xác nhận email, quên mật khẩu, Google, Apple, xóa tài khoản | Làm trước Phase 10 |
| 9 | Push notification (FCM cho Android, APNs cho iOS): lưu device token, API đăng ký/hủy, gửi qua job, gửi khi user không có kết nối realtime | Làm trước Phase 10, bàn chi tiết khi tới |
| sau | CI (GitHub Actions: clippy, test, e2e, check-template, check-deploy, build image) | Chưa lên lịch |
| sau | Implementation thật cho `Storage` (S3 hoặc tương thích) | Chưa lên lịch |
