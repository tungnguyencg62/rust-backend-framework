# Phase 7: Storage, template app, test end-to-end, tài liệu

Tài liệu tóm tắt Phase 7: kết quả là gì, code nằm ở đâu, một dự án mới được tạo và chạy thế nào, test end-to-end chạy ra sao. Quyết định thiết kế nằm trong `docs/design.md`, mục 9 (số lượt publish), 10 (storage), 11 (template), 12 (test), 13 (docker-compose).

## 1. Kết quả của Phase 7

- Job `fw.realtime.publish` có số lượt tính theo `REALTIME_EVENT_TTL_SECS` (60 giây → 13 lượt): event luôn được thử đủ TTL rồi mới bị bỏ, không chuyển `dead` sớm.
- `fw-storage`: trait `Storage` (`put`, `get`, `delete`), `ObjectKey` chặn path traversal. `fw-testing`: `MemoryStorage`.
- Template app cho cargo-generate: workspace, `app/`, module mẫu `notes` chia tầng, `docker-compose.yml` đã sửa các lỗi của bản cũ, một file `.env.example`, `scripts/init-env.sh` sinh secret bằng openssl.
- Phát hành `v0.1.0` (tag do người dùng tạo ở commit 7.9). Dự án tạo từ GitHub ở tag này build và chạy được.
- Test end-to-end: 20 test (`tests/e2e`) với Postgres, GoTrue, Redis, Centrifugo thật, chạy bằng một lệnh `scripts/e2e.sh`.
- Script cho người phát triển framework: `dev-stack.sh` (chạy example với hạ tầng thật), `check-template.sh` (template luôn biên dịch được).
- Tài liệu: `README.md`, `quickstart.md`, `template.md`, `fw.md`, `module.md`.

## 2. Cấu trúc code

```
crates/storage/src/lib.rs          # Storage, Object, ObjectKey, StorageError (+ test)
crates/testing/src/storage.rs      # MemoryStorage (+ test)
crates/realtime/src/jobs.rs        # publish_attempts(ttl) (+ test)
crates/realtime/src/realtime.rs    # publish dùng enqueue_with(max_attempts)
template/                          ← khuôn của dự án mới (không thuộc workspace framework)
├── cargo-generate.toml            # file nào có placeholder
├── Cargo.toml                     # workspace: fw = { git, tag = "v0.1.0" }, danh sách module
├── app/Cargo.toml.liquid          # name = "{{project-name}}" (bỏ đuôi .liquid khi sinh)
├── app/src/main.rs
├── modules/notes/                 # lib.rs, perms.rs, jobs.rs, http.rs, application.rs, domain.rs, infrastructure.rs, migrations/
├── docker-compose.yml, docker/    # Postgres (+ init), GoTrue, Redis, Centrifugo, Adminer
├── .env.example, scripts/init-env.sh
└── README.md
tests/e2e/                         ← crate fw-e2e (publish = false)
├── src/lib.rs                     # Env, User, Response, client Centrifugo, eventually
└── tests/                         # auth.rs, rbac.rs, http.rs, jobs.rs, realtime.rs
scripts/
├── check-template.sh              # sinh dự án, fw → path local, clippy, test, centrifugo.env
├── dev-stack.sh                   # hạ tầng cho example (STACK=dev|e2e...)
└── e2e.sh                         # chạy toàn bộ test end-to-end
README.md, docs/{quickstart,template,fw,module}.md
```

## 3. Thứ tự commit

| Commit | Nội dung |
|---|---|
| 7.1 | Ghi quyết định vào `design.md` |
| 7.2 | Số lượt publish theo TTL; disconnect 10 lượt |
| 7.3 | `fw-storage` |
| 7.4 | `MemoryStorage` |
| 7.5 | Hạ tầng template: compose, `.env.example`, `init-env.sh`, `centrifugo.env` |
| 7.6 | Workspace template, `app`, module `notes` |
| 7.7 | `cargo-generate.toml`, README của dự án, `check-template.sh` |
| 7.8 | `docs/template.md` |
| 7.9 | Đặt `{{project-name}}` trong compose vào dấu nháy (YAML hợp lệ). **Tag `v0.1.0`** |
| 7.10 | `scripts/dev-stack.sh` |
| 7.11 | `docs/fw.md` |
| 7.12 | `docs/module.md` |
| 7.13 | Ghi cách test end-to-end vào `design.md` |
| 7.14 | `dev-stack.sh` có `STACK=<tên>` |
| 7.15 | Crate `tests/e2e` và 20 test |
| 7.16 | `scripts/e2e.sh` |
| 7.17 | `app/Cargo.toml` của template lưu dạng `.liquid` |
| 7.18 | `check-template.sh` chặn placeholder trong `Cargo.toml` |
| 7.19 | `README.md` |
| 7.20 | `docs/quickstart.md`; `fw.md` thêm phần e2e |
| 7.21 | Cập nhật lộ trình, tài liệu này |

## 4. Các luồng

### Tạo và chạy một dự án mới

```mermaid
sequenceDiagram
    participant U as Người dùng
    participant G as cargo-generate
    participant GH as GitHub (tag v0.1.0)
    participant C as Cargo
    participant D as Docker
    U->>G: cargo generate --git ... --tag v0.1.0 template --name shop-api
    G->>GH: clone ở tag, lấy thư mục template/
    G->>U: shop-api/ (thay {{project-name}} trong 4 file, bỏ .liquid, git init)
    U->>U: bash scripts/init-env.sh → .env (7 secret openssl, DATABASE_URL ghép từ mật khẩu)
    U->>D: docker compose up -d (đọc .env, centrifugo.env)
    U->>C: cargo run
    C->>GH: tải fw và các fw-* ở tag (vào ~/.cargo/git), build cùng app
    C->>U: app chạy: migration, permission, worker, API ở 127.0.0.1:3000
```

### Một `.env` cho compose và app

```mermaid
flowchart LR
    ex[".env.example<br/>(commit)"] -->|init-env.sh + openssl| env[".env<br/>(không commit)"]
    env -->|"${JWT_SECRET}, ${AUTH_DB_PASSWORD}..."| compose[docker-compose.yml]
    compose --> pg[Postgres init] & gotrue[GoTrue] & redis[Redis] & cf[Centrifugo]
    cfenv["centrifugo.env<br/>(sinh từ code, commit)"] --> cf
    env -->|dotenvy| app["app (cargo run)"]
```

Giá trị phải trùng nhau ở nhiều nơi (`JWT_SECRET` cho GoTrue và app, mật khẩu DB cho init script và `DATABASE_URL`, secret Centrifugo) chỉ khai báo một lần.

### Số lượt của job publish

```
backoff: 1, 2, 4, 8, 8, 8 ... giây, jitter ±20%
publish_attempts(ttl): số lượt nhỏ nhất sao cho tổng thời gian chờ ngắn nhất (×0,8) > ttl
TTL 60s  → 13 lượt: lượt 13 luôn bắt đầu sau giây 60 → kiểm tra hạn sống bỏ event, job done
TTL 300s → khoảng 50 lượt (tối đa 1000)
```

Số lượt được ghi vào `fw.jobs.max_attempts` lúc đẩy job (`Enqueue::max_attempts`), nên đổi TTL chỉ ảnh hưởng event mới.

### Test end-to-end

```mermaid
sequenceDiagram
    participant S as scripts/e2e.sh
    participant DS as dev-stack.sh (STACK=e2e)
    participant A as example minimal
    participant T as cargo test -p fw-e2e
    S->>S: build example và test
    S->>DS: up: target/e2e-stack/.env, centrifugo.env của example, compose up --wait
    S->>A: create-admin (mật khẩu ngẫu nhiên)
    S->>A: serve (log JSON vào target/e2e-app.log), chờ /ready
    S->>T: E2E_REQUIRED=1, E2E_API_URL, E2E_ADMIN_*...
    T->>A: mỗi test: đăng ký user riêng qua GoTrue, gọi API, mở WebSocket Centrifugo
    S->>S: app có log ERROR → lỗi
    S->>DS: dừng app, down -v (trừ khi --keep)
```

`cargo test --workspace` bình thường (không có `E2E_API_URL`) bỏ qua 20 test này, nên không cần Docker.

## 5. Đã kiểm tra

**Unit test**: 58 test trong workspace. Mới ở Phase 7: số lượt publish theo TTL (60s → 13, lượt cuối luôn sau TTL, lượt áp chót có thể trước), `ObjectKey` (chấp nhận đường dẫn hợp lệ, từ chối `..`, `/` đầu, đoạn rỗng, ký tự lạ, quá 1024 byte), `MemoryStorage` (put, get, ghi đè, xóa hai lần), luật của `notes` (tiêu đề trống, sửa bị từ chối thì note giữ nguyên, quyền sở hữu, đếm từ).

**Test end-to-end** (`bash scripts/e2e.sh`, 20 test, khoảng 2 giây chạy test):

| File | Kiểm tra |
|---|---|
| `auth.rs` (4) | Thiếu token, token rác → 401; `/v1/auth/me`; logout chỉ thu hồi phiên hiện tại; ban chặn mọi phiên, unban mở lại; admin không tự ban được (409) |
| `rbac.rs` (3) | Member có permission của member, không vào được `/v1/admin` (403); người khác xóa greeting → 404, chủ xóa được; admin tạo role có `greetings:delete_any`, gán cho user, cùng token có hiệu lực ngay |
| `http.rs` (7) | `/health`, `/ready`; 404, 405 dạng JSON; `x-request-id` được trả lại và có trong body lỗi; 400 sai kiểu, JSON hỏng, UUID sai; 415; 413 (3 MB); 422 kèm field; 429 sau burst 3 kèm `Retry-After`, user khác không bị ảnh hưởng; phân trang cursor và số trang, cursor hỏng → 400 |
| `jobs.rs` (1) | Job đẩy cùng transaction điền `announced_at` |
| `realtime.rs` (5) | Claim của connection token (`aud`, `iss`, `channels`, hạn 300s); subscribe token 200/403/400 theo policy; `greetings.created` tới mọi subscriber của feed, `greetings.announced` chỉ tới tác giả; logout đóng mọi kết nối của user với 3011, phiên đã logout xin token bị 401, phiên khác kết nối lại được; ban đóng với 3503 |

Kiểm tra rằng test bắt được lỗi thật: đổi tạm mã đóng khi logout thành 3012 → `logout_disconnects_with_reconnect_code` thất bại (`left: 3012, right: 3011`); trả lại code thì qua.

**Template và tag**:

| Tình huống | Kết quả |
|---|---|
| `check-template.sh` | Sinh dự án, clippy và test qua, `centrifugo.env` khớp với code |
| Dự án sinh ra (bản local): `init-env.sh`, compose, `cargo run` | 5 service chạy, `/ready` OK, CRUD notes, job, quyền (người khác 404, admin đọc được), event realtime, policy 403 |
| `init-env.sh` chạy lần hai | Từ chối, không ghi đè `.env` |
| Thêm module `tasks` theo `module.md` | Biên dịch, clippy, test qua; `realtime config` có cả `notes` và `tasks` |
| `cargo generate --git <GitHub> --tag v0.1.0` | Cargo tải framework từ GitHub (commit `8167b7e`), build trong 4 phút, các bước của `quickstart.md` chạy đúng |
| `dev-stack.sh up`, `run create-admin`, `run`, `down` | Example chạy với hạ tầng của template, job và publish `done`, dọn sạch |

## 6. Hạn chế còn lại

- **Bản `v0.1.0` in lỗi giả** `invalid character '{' in package name` khi build dự án: Cargo đọc `template/app/Cargo.toml` trong bản clone của framework. Build vẫn thành công. Đã sửa ở 7.17 (`Cargo.toml.liquid`); cần phát hành `v0.1.1` để dự án mới không gặp.
- Test end-to-end chạy trên example `minimal`, không chạy trên module `notes` của template; template chỉ được kiểm tra biên dịch, unit test và một lần chạy tay.
- Chưa có test e2e cho: realtime tắt, Centrifugo hoặc Redis sập (breaker, hạn sống event), nhiều instance worker, shutdown. Các trường hợp này đã kiểm tra tay ở Phase 4.5, 5, 6.
- Chưa có `#[sqlx::test]` cho tầng SQL, chưa có CI (GitHub Actions); các script đã sẵn để gọi từ CI.
- `e2e.sh`, `dev-stack.sh` và dự án sinh từ template dùng chung port, nên chỉ chạy được một bộ hạ tầng mỗi lúc.
- Bỏ một module đã có migration thì app dừng (`previously applied but is missing`); phải dọn DB bằng tay (`module.md`, mục 6).
- Storage chỉ có trait, chưa có implementation thật.
- App không chạy trong compose (chưa có Dockerfile).
