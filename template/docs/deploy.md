# Đưa lên production

Chạy dự án trên một server Linux (VPS) bằng `docker compose`, sau Cloudflare. App mobile gọi một địa chỉ duy nhất, ví dụ `https://api.example.com`. Server **không mở cổng nào ra internet**: Cloudflare Tunnel kết nối từ server ra Cloudflare.

Thiết kế: `docs/design.md` mục 13 của framework. Những gì dự án có: [built-in.md](built-in.md).

## 1. Kiến trúc

```mermaid
flowchart LR
    M["App mobile"] -->|"https / wss<br/>api.example.com"| CF["Cloudflare<br/>TLS, chống DDoS"]
    CF -->|Tunnel| T
    subgraph vps["Server: docker compose -f deploy/docker-compose.yml"]
        T["cloudflared"] --> CD["Caddy :80"]
        CD -->|"/v1/*, /health, /ready"| A["app :3000"]
        CD -->|"/auth/v1/* (bỏ tiền tố)"| G["GoTrue :9999"]
        CD -->|"/connection/websocket"| C["Centrifugo :8000"]
        A --> P[("Postgres")] & R[("Redis")]
        A --> G & C
        G --> P
        G --> MT["mail-templates"]
    end
    G -->|SMTP| SMTP["Nhà cung cấp email"]
    A -->|push| FCM["FCM"]
```

| Địa chỉ public | Tới | Ghi chú |
|---|---|---|
| `https://api.example.com/v1/...`, `/health`, `/ready` | app | `/docs` tắt ở production |
| `https://api.example.com/auth/v1/...` | GoTrue | `/auth/v1/admin...` bị chặn (404) |
| `wss://api.example.com/connection/websocket` | Centrifugo | API của Centrifugo (`/api`) không mở ra ngoài |
| còn lại | 404 dạng JSON | |

App mobile cấu hình:
- API: `https://api.example.com`
- GoTrue (`supabase_flutter`, `supabase-kt`, hoặc gọi thẳng): `https://api.example.com/auth/v1`
- Realtime: `wss://api.example.com/connection/websocket`

Các file của production nằm trong `deploy/`; `docker-compose.yml` và `.env` ở gốc dự án chỉ dùng khi dev.

| File | Nội dung |
|---|---|
| `Dockerfile` | Image của app: build bằng Rust, chạy trên distroless (khoảng 60 MB, user không phải root) |
| `deploy/docker-compose.yml` | Caddy, cloudflared, app, GoTrue, Centrifugo, Postgres, Redis, mail-templates |
| `deploy/Caddyfile` | Định tuyến, chặn đường dẫn, IP thật từ Cloudflare, lỗi dạng JSON |
| `deploy/.env.example` | Mẫu biến production; `deploy/.env` (không commit) do bạn tạo trên server |
| `deploy/backup.sh` | Sao lưu Postgres |

## 2. Chuẩn bị

**Server:**
- Linux 64-bit (Ubuntu 24.04, Debian 12/13...), 2 CPU, **4 GB RAM** (build image cần 2–4 GB; server 2 GB thì thêm swap hoặc build ở máy khác, mục 9), 20 GB đĩa.
- Docker Engine và Compose v2: https://docs.docker.com/engine/install/ (`docker compose version`).
- `git`, `openssl`.
- Firewall: chỉ mở SSH. Không cần mở 80, 443.

**Domain trên Cloudflare:** domain (ví dụ `example.com`) đã thêm vào Cloudflare, nameserver đã chuyển về Cloudflare.

**Email:** một nhà cung cấp SMTP (Amazon SES, Mailgun, Postmark, Brevo, Resend...) với địa chỉ gửi thuộc domain của bạn, đã cấu hình **SPF và DKIM** theo hướng dẫn của nhà cung cấp (không có thì email xác nhận vào thư rác). Production bắt buộc xác nhận email.

### Tạo Cloudflare Tunnel

1. https://one.dash.cloudflare.com → **Networks** → **Tunnels** → **Create a tunnel** → loại **Cloudflared** → đặt tên (ví dụ `shop-api`) → **Save tunnel**.
2. Màn hình cài connector: chọn **Docker**. Lệnh hiện ra có dạng `docker run cloudflare/cloudflared:latest tunnel --no-autoupdate run --token eyJh...`. **Chỉ chép phần token** (`eyJh...`); không chạy lệnh đó (compose sẽ chạy cloudflared).
3. **Next** → **Public Hostname** (hoặc **Published application routes**):
   - Subdomain `api`, Domain `example.com`, Path để trống.
   - Service: Type **HTTP**, URL **`caddy:80`**.
   - **Save**. Cloudflare tự tạo bản ghi DNS `api.example.com` trỏ vào tunnel.

### Cài đặt Cloudflare cho API của app mobile

Trong dashboard của domain:
- **Security** → **Bots**: tắt **Bot Fight Mode** (hoặc tạo quy tắc bỏ qua cho `api.example.com`). Bật thì app mobile có thể nhận trang thử thách HTML thay vì JSON.
- **Security** → **Settings**: tắt **Browser Integrity Check** cho `api.example.com` (qua **Configuration Rules** nếu chỉ muốn tắt cho subdomain này).
- **Network**: **WebSockets** bật (mặc định bật).
- **Caching**: Cloudflare không cache API (không có header cache) nên không cần cấu hình. Không bật "Cache Everything" cho `api.example.com`.

## 3. Cài lần đầu

### Bước 1: lấy code

```sh
sudo mkdir -p /opt/shop-api && sudo chown $USER /opt/shop-api
git clone <repo-của-dự-án> /opt/shop-api
cd /opt/shop-api
```

Commit `Cargo.lock` vào repo của dự án (sau `cargo build` lần đầu khi dev): image được build với `--locked`, đúng phiên bản mọi thư viện như khi dev.

### Bước 2: tạo `deploy/.env`

```sh
bash scripts/init-env.sh deploy/.env       # sinh 7 secret mới, khác với .env khi dev
nano deploy/.env
```

Sửa ít nhất:

| Biến | Giá trị |
|---|---|
| `API_DOMAIN` | `api.example.com` (không có `https://`) |
| `CLOUDFLARE_TUNNEL_TOKEN` | token ở mục 2 |
| `AUTH_SITE_URL` | trang mở ra sau khi bấm link trong email, ví dụ `https://example.com` |
| `AUTH_URI_ALLOW_LIST` | deep link của app, ví dụ `myapp://auth-callback` |
| `SMTP_HOST`, `SMTP_PORT`, `SMTP_USER`, `SMTP_PASS`, `SMTP_SENDER_EMAIL`, `SMTP_SENDER_NAME` | của nhà cung cấp SMTP |
| `AUTH_EMAIL_PER_HOUR` | số email tối đa mỗi giờ (mặc định 30), theo hạn mức của nhà cung cấp |

Google, Apple: như khi dev (`docs/auth.md`); redirect URI ở Google Cloud và Apple là `https://api.example.com/auth/v1/callback`.

```sh
chmod 600 deploy/.env
```

`deploy/.env` không được commit (đã có trong `.gitignore`). Cất bản sao các secret trong trình quản lý mật khẩu: mất `deploy/.env` thì không đọc được dữ liệu cũ bằng mật khẩu mới.

### Bước 3: push notification (nếu dùng)

Tạo file service account theo `docs/push.md` mục 2, rồi đưa lên server (không qua git):

```sh
# trên máy của bạn
scp shop-api-1a2b3-firebase-adminsdk-*.json server:/opt/shop-api/secrets/firebase-service-account.json
# trên server
sudo chown 65532:65532 secrets/firebase-service-account.json   # user "nonroot" của container app
sudo chmod 400 secrets/firebase-service-account.json
```

Trong `deploy/.env`: `PUSH_FCM_CREDENTIALS_FILE=/run/secrets/firebase-service-account.json` (thư mục `secrets/` được mount chỉ-đọc vào `/run/secrets` của container).

### Bước 4: cấu hình Centrifugo

`docker/centrifugo/centrifugo.env` (namespace, issuer) đã được commit từ khi dev. Có thêm namespace thì sinh lại ở máy dev (`cargo run -- realtime config > docker/centrifugo/centrifugo.env`), commit, `git pull` trên server. Origin trình duyệt được phép lấy từ `CENTRIFUGO_ALLOWED_ORIGINS` (mặc định `https://API_DOMAIN`); app mobile không gửi origin.

### Bước 5: chạy

```sh
docker compose -f deploy/docker-compose.yml up -d --build
```

Lần đầu mất 10–20 phút (tải và biên dịch mọi thư viện); các lần sau chỉ biên dịch phần đổi. Kiểm tra:

```sh
docker compose -f deploy/docker-compose.yml ps          # mọi service "running", app "healthy"
curl -s http://127.0.0.1:8080/ready                      # trên server, qua Caddy
curl -s https://api.example.com/ready                    # từ máy bất kỳ, qua Cloudflare
# {"status":"ready","checks":{"database":"ok","redis":"ok"}}
```

Đặt alias cho đỡ gõ:

```sh
echo "alias dc='docker compose -f /opt/shop-api/deploy/docker-compose.yml'" >> ~/.bashrc && source ~/.bashrc
```

Các lệnh dưới đây viết `dc` thay cho `docker compose -f deploy/docker-compose.yml`.

### Bước 6: tạo admin

```sh
dc run --rm app create-admin --email admin@example.com      # nhập mật khẩu khi được hỏi
```

## 4. Cập nhật phiên bản

```sh
cd /opt/shop-api
git pull
dc up -d --build
```

- Migration chạy khi app khởi động; nhiều instance khởi động cùng lúc cũng chỉ chạy một lần.
- Container cũ nhận SIGTERM: ngừng nhận request, chờ request và job đang chạy tối đa 20 giây (`SHUTDOWN_TIMEOUT_SECS`), job chưa xong trở lại hàng đợi. Trong vài giây chuyển đổi, Caddy trả `503 service_unavailable` dạng JSON; app mobile thử lại.
- Sao lưu trước khi cập nhật có migration lớn (mục 5).
- Nâng framework: đổi `tag` của dòng `fw` trong `Cargo.toml` ở máy dev, build, test, commit (kèm `Cargo.lock`), rồi làm như trên.

## 5. Sao lưu và khôi phục

`deploy/backup.sh` sao lưu **hai** database: `app` (dữ liệu của app) và `postgres` (GoTrue: tài khoản, mật khẩu đã băm, phiên). Mỗi lần tạo hai file `backups/<db>-<thời điểm>.dump`, giữ 14 bản mới nhất mỗi database.

```sh
bash deploy/backup.sh                        # chạy ngay
crontab -e                                   # mỗi ngày 03:00
0 3 * * * cd /opt/shop-api && bash deploy/backup.sh >> backups/backup.log 2>&1
```

Bản sao lưu nằm trên cùng server: chép ra nơi khác (S3, máy khác) bằng `rclone` hoặc `rsync`, nếu không thì mất server là mất cả bản sao lưu. Thư mục `backups/` chứa dữ liệu người dùng: không commit, quyền 700.

**Khôi phục** (thay thế dữ liệu hiện tại):

```sh
dc stop app auth                                          # ngừng ghi
dc exec -T db pg_restore -U postgres --clean --if-exists -d app      < backups/app-20270101T030000Z.dump
dc exec -T db pg_restore -U postgres --clean --if-exists -d postgres < backups/postgres-20270101T030000Z.dump
dc start auth app
```

Thử khôi phục định kỳ trên một server khác: bản sao lưu chưa từng khôi phục thử thì chưa chắc dùng được.

## 6. Vận hành

| Việc | Lệnh |
|---|---|
| Trạng thái | `dc ps` |
| Log của app (JSON) | `dc logs -f app`; lọc lỗi: `dc logs app \| grep '"level":"ERROR"'` |
| Log của Caddy, GoTrue | `dc logs -f caddy`, `dc logs -f auth` |
| Job lỗi hẳn | `dc run --rm app jobs list --status dead`, chạy lại: `dc run --rm app jobs retry <id>` |
| Cấp role | `dc run --rm app grant-role --user-id <uuid> --role <role>` |
| Khởi động lại một service | `dc restart app` |
| Xem DB | Từ máy của bạn: `ssh -L 5433:localhost:5433 server`, trên server: `dc exec db psql -U postgres -d app` (hoặc tạm chạy Adminer, mục dưới) |

Postgres không mở cổng nào, kể cả trên server. Cần công cụ đồ họa thì tạm chạy Adminer trong cùng mạng và chỉ mở trên `127.0.0.1` của server, rồi truy cập qua SSH tunnel:

```sh
docker run --rm -d --name adminer --network shop-api-prod_default -p 127.0.0.1:8081:8080 adminer:5
ssh -L 8081:127.0.0.1:8081 server        # trên máy của bạn, rồi mở http://127.0.0.1:8081 (server: db)
docker stop adminer                       # xong thì tắt
```

## 7. IP của client và giới hạn request

- Cloudflare gửi IP thật trong header `CF-Connecting-IP`. Caddy chỉ tin header này khi request đến từ mạng Docker nội bộ (cloudflared), rồi đặt `X-Forwarded-For` đúng bằng IP đó cho app và GoTrue (`TRUSTED_PROXY_HOPS=1`, `GOTRUE_RATE_LIMIT_HEADER=X-Forwarded-For`).
- Route cần đăng nhập giới hạn **theo user** (`RateLimit::per_user()`): người dùng mạng di động chung IP (CGNAT) không chặn lẫn nhau. Request không có token hợp lệ giới hạn theo IP.
- GoTrue giới hạn đăng nhập, đăng ký, xác nhận theo IP (mặc định của GoTrue, ví dụ `/token` 150 lần mỗi 5 phút mỗi IP). Nếu người dùng CGNAT bị `429` khi đăng nhập, nâng các biến `GOTRUE_RATE_LIMIT_TOKEN_REFRESH`, `GOTRUE_RATE_LIMIT_VERIFY` trong `deploy/docker-compose.yml`.

## 8. Lỗi app mobile có thể nhận

Ngoài lỗi của app, GoTrue và Centrifugo (`built-in.md` mục 13), ở production có thêm hai nguồn:

| Nguồn | Khi nào | Dạng |
|---|---|---|
| Caddy | App hoặc GoTrue chưa chạy, đang khởi động lại | `503 {"error":{"code":"service_unavailable",...}}`, header `Retry-After: 5` |
| Cloudflare | Server không kết nối được (tunnel đứt, server tắt) | HTML, mã 502, 520–524, 530 |

App mobile: lỗi 5xx mà body không phải JSON thì coi là "máy chủ tạm thời không truy cập được" và thử lại sau.

## 9. Build image ở nơi khác

Server ít RAM, hoặc muốn build một lần cho nhiều server: build ở máy dev (hoặc CI) và đẩy lên registry, ví dụ GitHub Container Registry:

```sh
# máy dev
docker build -t ghcr.io/<user>/shop-api:1.0.0 .
docker push ghcr.io/<user>/shop-api:1.0.0
# server: trong deploy/.env
APP_IMAGE=ghcr.io/<user>/shop-api:1.0.0
dc pull app && dc up -d --no-build
```

Image phải build cho kiến trúc của server (`docker build --platform linux/amd64` nếu máy dev là Mac chip Apple). Registry private: `docker login ghcr.io` trên server.

## 10. Sự cố thường gặp

| Hiện tượng | Nguyên nhân, cách xử lý |
|---|---|
| `https://api.example.com` báo lỗi 1033 hoặc 530 | Tunnel không chạy: `dc logs cloudflared`; kiểm tra `CLOUDFLARE_TUNNEL_TOKEN`, `COMPOSE_PROFILES=tunnel` |
| Cloudflare 502 | Tunnel trỏ sai: service phải là `http://caddy:80` |
| `503 service_unavailable` từ Caddy kéo dài | App không lên: `dc logs app` (thường là biến môi trường sai: app in mọi biến sai rồi dừng) |
| App mobile nhận HTML "Just a moment..." | Bot Fight Mode / Browser Integrity Check của Cloudflare (mục 2) |
| WebSocket đóng với `3500 invalid token` | `CENTRIFUGO_TOKEN_SECRET` trong `deploy/.env` bị đổi sau khi Centrifugo khởi động: `dc up -d centrifugo app` |
| Không nhận email xác nhận | `dc logs auth` (lỗi SMTP); kiểm tra SPF/DKIM; hộp thư rác |
| Link trong email trỏ sai domain | `API_DOMAIN` sai; sửa rồi `dc up -d auth` |
| `password authentication failed` sau khi tạo lại `deploy/.env` | Database giữ mật khẩu cũ: khôi phục `deploy/.env` cũ |
| Build hết RAM (`signal: 9, SIGKILL`) | Thêm swap (`fallocate -l 4G /swapfile` ...) hoặc build ở nơi khác (mục 9) |
| Đầy đĩa | `docker system df`; xóa image và cache build cũ: `docker image prune`, `docker builder prune` |
| Push không gửi, log `cannot read /run/secrets/...` | Quyền file: `chown 65532:65532`, `chmod 400` (mục 3, bước 3) |

## 11. Kiểm tra trước khi phát hành app

- [ ] `https://api.example.com/ready` trả `ready`.
- [ ] Đăng ký bằng email thật: nhận email (không vào thư rác), link trỏ `https://api.example.com/auth/v1/verify`.
- [ ] Đăng nhập Google, Apple (nếu dùng) trên máy thật.
- [ ] App mobile kết nối realtime qua `wss://api.example.com/connection/websocket`.
- [ ] Push tới máy thật (nếu dùng).
- [ ] `https://api.example.com/docs` và `https://api.example.com/auth/v1/admin/users` trả 404.
- [ ] Cron sao lưu chạy, bản sao lưu được chép ra ngoài server, đã thử khôi phục.
- [ ] Đã có tài khoản admin; `deploy/.env` và file service account có bản sao an toàn ngoài server.
