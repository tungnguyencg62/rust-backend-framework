# Crate `fw`: cách hoạt động và cách chạy example

Tài liệu này giải thích crate `crates/fw`: mỗi file làm gì, file nào là đầu vào, các file gọi nhau ra sao, chuyện gì xảy ra từ lúc app khởi động tới lúc một request được trả lời, và cách dùng example `minimal` để kiểm tra code của framework.

Đọc kèm: `docs/design.md` (quyết định thiết kế), `docs/module.md` (viết module trong dự án), `docs/template.md` (tạo dự án mới).

## 1. Vai trò của `fw`

`fw` là crate **facade**, cửa vào duy nhất của dự án. Dự án chỉ khai báo `fw` trong `Cargo.toml`; mọi crate khác của framework đi vào qua nó:

```mermaid
flowchart BT
    kernel[fw-kernel<br/>config, lỗi, log, DB, Redis, server, health]
    auth[fw-auth<br/>JWT, GoTrue, logout, ban] --> kernel
    http[fw-http<br/>extractor, pagination, CORS, rate limit] --> kernel
    jobs[fw-jobs<br/>hàng đợi, worker, cron] --> kernel
    storage[fw-storage<br/>trait Storage] --> kernel
    rbac[fw-rbac<br/>role, permission, Principal, route admin] --> auth & http & kernel
    realtime[fw-realtime<br/>Centrifugo, token, publish] --> auth & http & jobs & rbac & kernel
    push[fw-push<br/>FCM, thiết bị, gửi qua outbox] --> auth & http & jobs & kernel
    fw["fw<br/>App, Module, Ctx, CLI, OpenAPI"] --> kernel & auth & http & jobs & rbac & realtime & push & storage
    app["dự án: app/ + modules/*"] --> fw
```

`fw` làm ba việc:

1. **Kéo các crate khác vào** (`crates/fw/Cargo.toml` phụ thuộc mọi crate `fw-*`).
2. **Re-export** chúng, để dự án viết `fw::jobs::enqueue`, `fw::realtime::Realtime`, `use fw::prelude::*` mà không phải khai báo từng crate.
3. **Nối chúng lại khi chạy**: đọc config, mở kết nối, dựng các service, ghép route, chạy worker, xử lý lệnh CLI. Các crate khác chỉ cung cấp từng mảnh; chỉ `fw` biết thứ tự lắp.

## 2. Các file

```
crates/fw/
├── Cargo.toml                 # phụ thuộc mọi fw-*, feature `openapi`, khai báo example `minimal`
├── src/
│   ├── lib.rs                 # gốc của crate: khai báo các file, re-export, prelude
│   ├── module.rs              # struct Ctx và trait Module
│   ├── account.rs             # DELETE /v1/auth/me và job fw.users.delete (xóa tài khoản)
│   ├── app.rs                 # App, AppBuilder::run(): toàn bộ luồng khởi động và các lệnh
│   ├── cli.rs                 # định nghĩa lệnh CLI (clap): serve, worker, migrate, ...
│   ├── jobs_cli.rs            # thực thi `app jobs list|show|retry|cancel|purge-dead`
│   └── docs.rs                # tài liệu OpenAPI và Swagger UI (chỉ khi bật feature `openapi`)
└── examples/minimal/
    ├── main.rs                # app chạy thử, một module `greetings` dùng mọi tính năng
    └── migrations/            # bảng example_greetings của module đó
```

| File | Chứa | Được dùng bởi |
|---|---|---|
| `lib.rs` | `mod app; mod cli; mod docs; mod jobs_cli; mod module;`, các dòng `pub use` | Cargo (gốc của crate), mọi dự án qua `fw::...` |
| `module.rs` | `Ctx` (các service đưa cho module), `trait Module` (method có mặc định) | `app.rs` (dựng `Ctx`, gọi method của module), `docs.rs` (`module.openapi()`), module của dự án (`impl Module`) |
| `app.rs` | `App`, `AppBuilder`, `Error`, các hàm `serve`, `worker`, `start`, `start_background`, `migrate`, `create_admin`, `change_role`, `jobs_command`, `realtime_command`, `run_migrations`, `check_modules`, `sync_permissions` | `main.rs` của dự án (`App::builder()...run()`) |
| `cli.rs` | `enum Command`, `JobsCommand`, `RealtimeCommand`, hàm `parse` | `app.rs` (đọc lệnh, `match`), `jobs_cli.rs` (`JobsCommand`) |
| `jobs_cli.rs` | `run(pool, command)`, in bảng job | `app.rs::jobs_command` |
| `docs.rs` | `build()` ghép OpenAPI của auth, rbac, realtime và mọi module; `router()` phục vụ `/docs`, `/openapi.json` | `app.rs::serve` |
| `account.rs` | Route `DELETE /v1/auth/me`, job `fw.users.delete` (xóa user trong GoTrue, gọi `UserDataEraser` của mọi module, xóa role, ngắt realtime) | `app.rs::serve` (route), `app.rs::start_background` (job), `docs.rs` |

### Đầu vào là file nào

- **Khi biên dịch**: `lib.rs`. Cargo chỉ biên dịch những file được khai báo bằng `mod` trong `lib.rs` (hoặc trong file đã được khai báo). Thêm file mới vào `src/` mà quên `mod` thì file đó bị bỏ qua.
- **Khi chạy**: hàm `AppBuilder::run()` trong `app.rs`. `main.rs` của dự án chỉ gọi:

```rust
App::builder()
    .name(env!("CARGO_PKG_NAME"))
    .version(env!("CARGO_PKG_VERSION"))
    .module(notes::NotesModule)   // mỗi module một dòng
    .run()                        // ← từ đây trở đi là code của framework
    .await
```

### File nào gọi file nào

```mermaid
flowchart LR
    main["main.rs của dự án"] -->|App::builder, .module, .run| app[app.rs]
    lib[lib.rs] -.->|mod, pub use| app & module & cli & jobs_cli & docs
    app -->|cli::parse, Command| cli[cli.rs]
    app -->|dựng Ctx, gọi Module::*| module[module.rs]
    app -->|jobs_cli::run| jobs_cli[jobs_cli.rs]
    app -->|docs::build, docs::router| docs[docs.rs]
    jobs_cli -->|JobsCommand| cli
    docs -->|module.openapi| module
    app -->|config, connect, router| crates["fw-kernel, fw-auth, fw-rbac,<br/>fw-http, fw-jobs, fw-realtime"]
    jobs_cli -->|fw_jobs::store| crates
```

## 3. Luồng của `run()`

```mermaid
flowchart TD
    A["run()"] --> B["cli::parse: đọc tham số dòng lệnh<br/>(--help, --version thì in rồi thoát)"]
    B --> C["dotenvy: nạp .env nếu có"]
    C --> D{"lệnh realtime config?"}
    D -->|có| E["realtime_command: in cấu hình Centrifugo<br/>không cần DB, Redis, log"]
    D -->|không| F["KernelConfig::from_env<br/>sai thì in mọi biến sai rồi dừng"]
    F --> G["logging::init (pretty hoặc json)"]
    G --> H{"lệnh?"}
    H -->|"không có / serve"| S["serve(with_jobs = true)"]
    H -->|"serve --no-jobs"| S2["serve(with_jobs = false)"]
    H -->|worker| W["worker()"]
    H -->|migrate| M["migrate()"]
    H -->|create-admin| CA["create_admin()"]
    H -->|grant-role, revoke-role| CR["change_role()"]
    H -->|jobs ...| J["jobs_command() → jobs_cli::run"]
```

Mọi lệnh đều bắt đầu bằng `check_modules()`: tên module không trùng và không phải `fw`, permission và namespace hợp lệ. Sai thì app dừng trước khi kết nối gì.

| Lệnh | Hàm trong `app.rs` | Cần |
|---|---|---|
| `serve` (mặc định) | `serve(true)` | DB, Redis; GoTrue khi logout/ban; Centrifugo nếu bật |
| `serve --no-jobs` | `serve(false)` | như trên, không chạy worker |
| `worker` | `worker()` | DB, Redis |
| `migrate` | `migrate()` | DB |
| `create-admin`, `grant-role`, `revoke-role` | `create_admin()`, `change_role()` qua `admin_services()` | DB, Redis, GoTrue |
| `jobs list/show/retry/cancel/purge-dead` | `jobs_command()` → `jobs_cli::run` | DB |
| `realtime config` | `realtime_command()` | không cần gì |
| `healthcheck` | `healthcheck()` | không cần gì (gọi `/ready` của app đang chạy) |

## 4. Luồng của `serve`

```mermaid
sequenceDiagram
    participant S as serve()
    participant ST as start()
    participant BG as start_background()
    participant M as Module của dự án
    S->>S: check_modules()
    S->>S: đọc AuthConfig, RbacConfig, HttpConfig, RealtimeConfig, JobsConfig<br/>(đọc hết trước, để mọi lỗi config hiện một lần)
    S->>ST: start()
    ST->>ST: db::connect (pool cho HTTP)
    ST->>M: migrations()
    ST->>ST: run_migrations: fw (rbac, jobs) + mọi module, một chuỗi theo version
    ST->>ST: redis::connect, RedisGuard (timeout + breaker)
    ST->>ST: Realtime, Auth (+ hook ngắt Centrifugo), Rbac, RateLimiter
    ST->>ST: bắt tín hiệu Ctrl+C/SIGTERM → CancellationToken
    ST-->>S: Ctx { db, redis, redis_guard, auth, rbac, rate_limiter, jobs, realtime, push, config, shutdown }
    S->>M: permissions()
    S->>S: sync_permissions: ghi permission mới vào fw.permissions
    S->>M: channel_policies(ctx)
    S->>BG: start_background() (nếu không có --no-jobs)
    BG->>BG: pool riêng cho job (JOBS_DB_MAX_CONNECTIONS)
    BG->>M: jobs(ctx_của_worker), schedules()
    BG->>BG: Registry (job của fw + module), Schedules, spawn Worker và Scheduler
    S->>M: routes(ctx)
    S->>S: ghép route: /health /ready + /v1/auth + /v1/admin + module + /v1/push + /v1/realtime + /docs
    S->>S: bọc middleware, server::serve (chạy tới khi có tín hiệu tắt)
    S->>S: tắt: dừng nhận request, chờ request đang chạy, dừng worker, đóng pool
```

### Khi nào framework gọi method của module

| Method | Gọi trong | Lệnh | `Ctx` |
|---|---|---|---|
| `name()` | `check_modules`, log, đặt tên nguồn cho migration/permission/job | mọi lệnh | không |
| `permissions()` | `check_modules`, `sync_permissions` | mọi lệnh; ghi DB chỉ ở `serve` | không |
| `namespaces()` | `check_modules`, `realtime_command`, `namespaces()` | mọi lệnh | không |
| `migrations()` | `run_migrations` | `serve`, `worker`, `migrate`, lệnh admin, `jobs` | không |
| `routes(ctx)` | `serve` | `serve` | pool của HTTP |
| `channel_policies(ctx)` | `serve` | `serve` | pool của HTTP |
| `user_data_erasers(ctx)` | `start_background` (state của job `fw.users.delete`) | `serve`, `worker` | **pool của worker** |
| `jobs(ctx)` | `start_background` | `serve`, `worker` | **pool của worker** |
| `schedules()` | `start_background` | `serve`, `worker` | không |
| `openapi()` | `docs::build` | `serve` khi `DOCS_ENABLED` | không |

Method nào không cần `Ctx` (permission, namespace, migration) thì dùng được ở các lệnh không kết nối DB, ví dụ `realtime config`.

### Một request đi qua những lớp nào

Thứ tự từ ngoài vào trong (code ở cuối `serve`):

```
request::context            fw-kernel: request id, span log, access log, bắt panic → 500   ← ngoài cùng
  CORS, ...                 fw-http::layers::apply: CORS, IP client, rate limit toàn cục, timeout, giới hạn body
    Extension(Auth/Rbac)    để handler nào cũng lấy được AuthUser, Principal
      router                route của framework và module; 404/405 dạng JSON
        RateLimit của route module tự gắn (ví dụ notes: 120/phút/IP)
          handler           module: extractor AuthUser/Principal/ValidatedJson → service
```

Extractor `AuthUser` (fw-auth) đọc header `Authorization`, kiểm tra JWT và danh sách thu hồi trong Redis. `Principal` (fw-rbac) dựa trên `AuthUser` và tải thêm role, permission (có cache Redis). Lỗi ở bất kỳ lớp nào đều trả cùng một dạng JSON `{error: {code, message, details, request_id}}`.

## 5. Example `minimal`: dùng để kiểm tra code của framework

`crates/fw/examples/minimal/main.rs` là một app hoàn chỉnh có một module `greetings`. Nó không được build khi dự án khác dùng `fw`, và không có trong template.

| Phần của `greetings` | Tính năng framework được dùng |
|---|---|
| `GET /v1/greetings` (cursor), `/v1/greetings/by-page` (số trang), `/v1/greetings/{id}` | Công khai, token tùy chọn (`Option<AuthUser>`), rate limit 120/phút/IP (sliding window) |
| `POST /v1/greetings` | `Principal` + `greetings:create`, `ValidatedJson`, rate limit theo user (token bucket 10/phút, burst 3), job và realtime trong cùng transaction |
| `DELETE /v1/greetings/{id}` | Quyền sở hữu: `greetings:delete` cho bài của mình, `greetings:delete_any` cho mọi bài |
| Job `greetings.announce` | Đẩy trong transaction, gửi `greetings.announced` tới channel riêng của tác giả |
| Cron `greetings.count` | Mỗi phút một lần, chỉ một instance chạy |
| Namespace `greetings`, policy | Chỉ subscribe được `greetings:feed`; `create` publish `greetings.created` lên đó |
| `migrations/` | 3 migration, minh họa thêm cột qua nhiều migration |

### Kiểm tra biên dịch (không cần Docker)

```sh
cargo clippy --workspace --all-targets --all-features -- -D warnings   # build cả example
cargo test --workspace --all-features                                  # unit test, build cả example
```

Đổi API của framework mà quên sửa example thì hai lệnh này báo lỗi. Script commit chạy cả hai.

### Test end-to-end (tự động)

```sh
bash scripts/e2e.sh                  # khoảng 1 phút khi đã build: dựng hạ tầng, chạy example, chạy test, dọn
bash scripts/e2e.sh -- --test realtime   # chỉ một file test
bash scripts/e2e.sh --keep           # giữ container và log của app để xem khi test lỗi
```

Test nằm trong `tests/e2e/tests/` (`auth.rs`, `rbac.rs`, `http.rs`, `jobs.rs`, `realtime.rs`), gọi example qua HTTP và Centrifugo qua WebSocket. Script dùng stack riêng `STACK=e2e` (`target/e2e-stack`), không đụng tới dữ liệu của `dev-stack`, nhưng dùng cùng các port nên phải tắt `dev-stack` trước. Thêm test mới: viết `#[tokio::test]` bắt đầu bằng `let Some(env) = fw_e2e::env() else { return };`, tạo user riêng bằng `env.new_user(...)`.

### Chạy với dịch vụ thật

`scripts/dev-stack.sh` dựng hạ tầng bằng **chính** `template/docker-compose.yml`, `.env.example` và `init-env.sh` của template, nên example chạy trong đúng môi trường của một dự án mới. Mọi file sinh ra nằm trong `target/dev-stack/` (không commit).

```sh
bash scripts/dev-stack.sh up          # tạo .env, sinh cấu hình Centrifugo cho example, bật container, chờ sẵn sàng
bash scripts/dev-stack.sh run         # cargo run example (= serve), đọc target/dev-stack/.env
```

Ở terminal khác:

```sh
echo 'AdminPass123!' | bash scripts/dev-stack.sh run create-admin --email admin@example.com

API=http://127.0.0.1:3000
TOKEN=$(curl -s -X POST 'http://127.0.0.1:9999/token?grant_type=password' -H 'content-type: application/json' \
  -d '{"email":"admin@example.com","password":"AdminPass123!"}' | jq -r .access_token)

curl -s $API/ready
curl -s -X POST $API/v1/greetings -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' -d '{"text":"hello"}' | jq
curl -s $API/v1/greetings | jq                      # announced_at được job điền sau khoảng 1 giây
bash scripts/dev-stack.sh run jobs list             # job greetings.announce, fw.realtime.publish: done
bash scripts/dev-stack.sh compose logs -f auth      # mọi lệnh docker compose: ps, logs, stop centrifugo, ...
```

Swagger UI: http://127.0.0.1:3000/docs. Adminer: http://127.0.0.1:8081 (server `db`, user `app_user`, database `app`, mật khẩu `APP_DB_PASSWORD` trong `target/dev-stack/.env`).

Dọn: dừng app bằng Ctrl+C, rồi `bash scripts/dev-stack.sh down` (xóa container, dữ liệu và `target/dev-stack/`).

Dùng các port 5432, 6379, 8000, 8081, 9999, 3000. Nếu đang chạy một dự án tạo từ template, `docker compose down` ở dự án đó trước.

### Vòng sửa và kiểm tra

1. Sửa code trong `crates/*`.
2. Ctrl+C app, chạy lại `bash scripts/dev-stack.sh run`. Cargo build lại những gì đã đổi; container và dữ liệu giữ nguyên.
3. Thử lại bằng curl, xem log của app và `bash scripts/dev-stack.sh compose logs <service>`.
4. Cần thử một hàm không có route (ví dụ `publish_now`)? Thêm tạm một route vào `main.rs` của example, thử xong thì **gỡ ra trước khi commit**. Các Phase trước kiểm tra theo cách này.
5. Thử sự cố: `bash scripts/dev-stack.sh compose stop centrifugo` (hoặc `redis`), quan sát log và job, rồi `compose start centrifugo`.
6. Sửa framework có ảnh hưởng tới module `notes`? Chạy `bash scripts/check-template.sh`.

## 6. Sửa `fw`: làm ở đâu

| Muốn | Sửa ở |
|---|---|
| Thêm lệnh CLI | `cli.rs` (thêm biến thể vào `Command`), `app.rs` (nhánh mới trong `match` của `run()` và hàm xử lý) |
| Đưa thêm service cho module | `module.rs` (field mới của `Ctx`), `app.rs::start` (dựng service và gán vào `Ctx`) |
| Thêm khả năng cho module khai báo | `module.rs`: method mới **có mặc định** (module cũ vẫn biên dịch), `app.rs`: chỗ gọi method đó |
| Thêm route có sẵn của framework | `routes.rs` của crate liên quan, ghép trong `app.rs::serve`; OpenAPI ghép trong `docs.rs::build` |
| Thêm thứ vào `use fw::prelude::*` | `lib.rs`, mục `prelude` |
| Thay đổi thứ tự khởi động, middleware | `app.rs::serve` và `app.rs::start` |

Sau khi sửa: `cargo clippy` và `cargo test` như trên, `bash scripts/e2e.sh`, rồi `bash scripts/check-template.sh`. Thử thêm bằng tay qua `dev-stack.sh` khi cần. Dự án đang dùng `fw` chỉ nhận thay đổi khi có tag mới (`docs/template.md`, mục 6).
