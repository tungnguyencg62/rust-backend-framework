# Phase 1: Kernel và crate `fw`

Tài liệu tóm tắt toàn bộ Phase 1: kết quả là gì, code nằm ở đâu, và một request hay một lần khởi động đi qua những bước nào. Lý do của từng quyết định nằm trong `docs/design.md`.

## 1. Kết quả của Phase 1

Sau Phase 1, một app viết bằng framework có thể:

- Đọc và kiểm tra cấu hình từ biến môi trường và `.env`.
- Kết nối PostgreSQL, gộp migration của mọi module rồi chạy lúc khởi động.
- Phục vụ route của các module, trả mọi lỗi theo một format JSON chung.
- Gắn request id vào response, log và body lỗi.
- Bắt panic trong handler, trả JSON cho route không tồn tại (404) và sai method (405).
- Cung cấp `/health` và `/ready`.
- Tắt êm khi nhận Ctrl+C hoặc SIGTERM.
- Tùy chọn: sinh tài liệu OpenAPI và Swagger UI.

Phase 1 **chưa có**: xác thực (Phase 2), phân quyền (Phase 3), extractor trả lỗi JSON và validation (Phase 4), background job (Phase 5), realtime (Phase 6).

## 2. Cấu trúc code

```
crates/
├── kernel/                 # fw-kernel: các khối nền, không biết gì về module
│   └── src/
│       ├── lib.rs
│       ├── logging.rs      # LogFormat, init()
│       ├── config.rs       # Env::parse, Secret, AppEnv, KernelConfig, DbConfig
│       ├── error.rs        # AppError, ErrorBody, FieldError, BoxError
│       ├── request.rs      # request id, access log, bắt panic, fallback 404/405
│       ├── db.rs           # connect(), ping()
│       ├── migrate.rs      # MigrationSet
│       ├── health.rs       # trait HealthCheck, PostgresCheck, /health, /ready
│       ├── shutdown.rs     # signal(), spawn_signal_handler()
│       └── server.rs       # serve() với graceful shutdown
└── fw/                     # fw: crate facade mà app và module phụ thuộc vào
    ├── src/
    │   ├── lib.rs          # re-export, prelude
    │   ├── module.rs       # trait Module, Ctx
    │   ├── cli.rs          # lệnh serve, migrate
    │   ├── app.rs          # App::builder(), luồng khởi động
    │   └── docs.rs         # OpenAPI + Swagger UI (feature "openapi")
    └── examples/minimal/   # app ví dụ chạy được
```

Chiều phụ thuộc giữa các file trong kernel:

```mermaid
flowchart LR
    logging --> config
    config --> db
    error <--> request
    db --> health
    error --> health
    migrate
    shutdown
    server
```

`error.rs` và `request.rs` dùng lẫn nhau: `AppError` lấy request id từ `request`, còn middleware của `request` trả về `AppError`.

Hai crate được tách vì trait `Module` sau này cần kiểu của `fw-rbac`, `fw-jobs`, `fw-realtime`. Các crate đó phụ thuộc `fw-kernel`, nên `Module` phải nằm ở crate `fw` phía trên để không bị phụ thuộc vòng.

```mermaid
flowchart BT
    kernel[fw-kernel]
    auth[fw-auth, Phase 2] --> kernel
    rbac[fw-rbac, Phase 3] --> kernel
    jobs[fw-jobs, Phase 5] --> kernel
    fw[fw: App, Module, CLI] --> kernel
    fw --> auth
    fw --> rbac
    fw --> jobs
    app[App của dev + Business Module] --> fw
```

## 3. Thứ tự commit

| Commit | Nội dung | File chính |
|---|---|---|
| 1.1 | Thư viện dùng chung của workspace, manifest kernel | `Cargo.toml`, `crates/kernel/Cargo.toml` |
| 1.2 | Logging | `logging.rs` |
| 1.3 | Config | `config.rs` |
| 1.4 | Lỗi và middleware request | `error.rs`, `request.rs` |
| 1.5 | Pool PostgreSQL | `db.rs` |
| 1.6 | Gộp migration | `migrate.rs` |
| 1.7 | Health và readiness | `health.rs` |
| 1.8 | Shutdown và HTTP server | `shutdown.rs`, `server.rs` |
| 1.9 | Crate `fw`: App, Module, Ctx, CLI | `crates/fw/src/*` |
| 1.10 | Feature `openapi` | `docs.rs` và các khối `#[cfg(feature = "openapi")]` |
| 1.11 | App ví dụ | `crates/fw/examples/minimal/` |
| 1.12 | Cập nhật `design.md` | `docs/design.md` |

Xem từng bước bằng `git show <mã commit>`.

## 4. Luồng khởi động

Hàm `main` của app chỉ đăng ký module rồi gọi `run()`:

```rust
#[tokio::main]
async fn main() -> std::process::ExitCode {
    App::builder()
        .name(env!("CARGO_PKG_NAME"))
        .version(env!("CARGO_PKG_VERSION"))
        .module(GreetingsModule)
        .run()
        .await
}
```

`AppBuilder::run()` (`crates/fw/src/app.rs`) làm các bước sau. Bước nào lỗi thì in lỗi rồi trả `ExitCode::FAILURE`.

```mermaid
flowchart TD
    A[cli::parse] -->|--help, --version: in rồi thoát| Z[exit]
    A --> B[dotenvy: đọc .env nếu có]
    B --> C[KernelConfig::from_env]
    C -->|thiếu/sai biến: in mọi lỗi| Z
    C --> D[logging::init theo LOG_FORMAT]
    D --> E{lệnh}
    E -->|serve, mặc định| S[serve]
    E -->|migrate| M[migrate]
```

Thứ tự này có chủ đích:
- CLI được parse trước, nên `--help` chạy được kể cả khi chưa có cấu hình.
- Logging được bật sau config, vì định dạng log (`pretty` hay `json`) lấy từ config. Lỗi config vì vậy được in thẳng ra stderr.
- Biến môi trường thật được ưu tiên hơn `.env`, vì `dotenvy` không ghi đè biến đã có.

### Lệnh `serve`

```mermaid
flowchart TD
    S1[check_modules: trùng tên thì dừng] --> S2[log 'starting']
    S2 --> S3[db::connect]
    S3 --> S4{DB_MIGRATE_ON_START}
    S4 -->|true| S5[run_migrations]
    S4 -->|false| S6
    S5 --> S6[tạo CancellationToken, spawn_signal_handler]
    S6 --> S7[tạo Ctx: db, config, shutdown]
    S7 --> S8[router = health::router + routes của từng module]
    S8 --> S9[openapi: nếu DOCS_ENABLED thì merge /docs, /openapi.json]
    S9 --> S10[request::wrap: fallback + middleware]
    S10 --> S11[server::serve cho đến khi có tín hiệu tắt]
    S11 --> S12[đóng pool, log 'shutdown complete']
```

Mỗi module nhận `Ctx` và tự tạo state riêng trong `routes()`, nên không có một `AppState` chung chứa mọi thứ.

### Lệnh `migrate`

`check_modules` → `db::connect` → `run_migrations` → đóng pool. Dùng khi đặt `DB_MIGRATE_ON_START=false` và muốn chạy migration ở một bước deploy riêng.

## 5. Cấu hình (`config.rs`)

Config được dựng bằng `Env::parse`:

```rust
Env::parse(|env| KernelConfig {
    port: env.or("PORT", 3000),
    db: DbConfig { url: env.required("DATABASE_URL"), /* ... */ },
    // ...
})
```

- Closure chạy hết, mỗi biến thiếu hoặc sai được ghi lại thay vì dừng ngay.
- Có bất kỳ lỗi nào thì `parse` trả `ConfigError` chứa **mọi** lỗi, và giá trị tạm (`T::default()`) bị bỏ đi, không lọt ra ngoài.
- Thông báo lỗi chỉ ghi tên biến, không in giá trị, vì giá trị có thể là secret.
- Biến rỗng (`JWT_SECRET=`) được coi như chưa đặt.
- `Secret` in ra `<redacted>` khi `Debug`, muốn lấy giá trị thật phải gọi `expose()`.

Module tự đọc config của mình theo cùng cách. Danh sách biến của kernel nằm trong `design.md`, mục 4.

## 6. Luồng một request

`request::wrap()` được gọi **sau cùng**, khi mọi route đã merge xong, và bọc router thành các lớp:

```
request_context      (ngoài cùng)
  └── CatchPanicLayer
        └── Router: /health, /ready, route của module, /docs
              ├── không có route    → route_not_found      → 404 not_found
              └── có route, sai method → method_not_allowed → 405 method_not_allowed
```

```mermaid
sequenceDiagram
    participant C as Client
    participant RC as request_context
    participant P as CatchPanic
    participant H as Handler
    C->>RC: request (có thể kèm x-request-id)
    RC->>RC: lấy id hợp lệ hoặc sinh UUID v7
    RC->>RC: mở span "request" (request_id, method, path)
    RC->>P: chạy trong task-local CURRENT = id
    P->>H: gọi handler
    H-->>P: Ok(response) hoặc Err(AppError)
    Note over H,P: AppError::into_response đọc id từ task-local,<br/>ghi log warn/error, tạo body JSON
    P-->>RC: response (panic thì thành 500 JSON)
    RC->>RC: log "request completed" (status, latency_ms)
    RC-->>C: response + header x-request-id
```

Chi tiết:
- **Request id từ client** chỉ được giữ nếu gồm chữ, số, `-_.:` và dài tối đa 128 ký tự. Giới hạn này chặn việc chèn ký tự lạ vào log.
- **Task-local** `CURRENT` cho phép `AppError` lấy request id mà handler không phải truyền tay. Task tạo bằng `tokio::spawn` không thấy được giá trị này.
- **Span** `request` làm mọi dòng log trong lúc xử lý request tự mang `request_id`, `method`, `path`.
- **Access log** ghi path nhưng không ghi query string, vì query có thể chứa token. `/health` và `/ready` được log ở mức `debug` để không làm đầy log khi bị probe liên tục.

## 7. Luồng lỗi (`error.rs`)

```mermaid
flowchart LR
    A["handler trả Err(...)"] --> B{loại lỗi}
    B -->|AppError::not_found, conflict, validation...| D[AppError]
    B -->|sqlx::Error qua ?| C[From sqlx::Error]
    C -->|PoolTimedOut| D1[503 service_unavailable]
    C -->|khác| D2[500 internal_error]
    D1 --> D
    D2 --> D
    D --> E[into_response]
    E --> F[log: 4xx warn, 5xx error, kèm chuỗi nguyên nhân]
    E --> G[body JSON]
```

Body lỗi:

```json
{
  "error": {
    "code": "not_found",
    "message": "greeting not found",
    "request_id": "01a23f23-d58f-72e5-8c80-f5e739736ba0"
  }
}
```

- `code` cố định để frontend xử lý. `message` dành cho dev đọc.
- Lỗi 5xx luôn trả message chung chung (`internal server error`, `service temporarily unavailable`). Nguyên nhân thật chỉ nằm trong log, ở trường `causes`.
- `details` chỉ xuất hiện khi lỗi validation (422).
- Module định nghĩa mã riêng bằng `AppError::new(status, "module.code", "...")` hoặc `AppError::conflict("module.code", "...")`.

## 8. Luồng migration (`migrate.rs`)

```mermaid
flowchart TD
    A[MigrationSet::new] --> B[với mỗi module có migrations]
    B --> C{version đã có trong set?}
    C -->|có| X[lỗi DuplicateVersion, nêu tên 2 module]
    C -->|chưa| D[thêm vào set]
    D --> B
    B -->|hết module| E[into_migrator: sắp theo version,<br/>tạo schema fw, bảng fw._sqlx_migrations]
    E --> F[Migrator::run: advisory lock, chạy migration còn thiếu]
```

- Mọi migration của mọi module được gộp thành **một** migrator. Lý do: sqlx báo lỗi khi bảng lịch sử chứa version mà migrator không biết, nên không thể cho mỗi module một migrator dùng chung một bảng.
- Lịch sử được ghi vào `fw._sqlx_migrations`. Schema `fw` được tạo tự động nếu chưa có.
- Nhiều instance khởi động cùng lúc không chạy trùng migration, vì sqlx khóa bằng Postgres advisory lock.
- Module khai báo migration bằng macro, file SQL được nhúng vào binary lúc build:

```rust
static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

fn migrations(&self) -> Option<&'static Migrator> {
    Some(&MIGRATOR)
}
```

## 9. Health và readiness (`health.rs`)

| Endpoint | Ý nghĩa | Trả về |
|---|---|---|
| `/health` | Process còn phục vụ HTTP được | luôn `200 {"status":"ok"}` |
| `/ready` | Mọi dependency sẵn sàng | `200 {"status":"ready","checks":{"database":"ok"}}` hoặc `503 not_ready` |

`/ready` chạy lần lượt từng `HealthCheck`, mỗi check có tối đa 2 giây. Kết quả của mỗi check là `ok`, `failed` hoặc `timeout`. Phase 1 chỉ có `PostgresCheck`; Phase 2 sẽ thêm check cho Redis bằng cách cài trait `HealthCheck`.

## 10. Luồng tắt (`shutdown.rs`, `server.rs`)

```mermaid
sequenceDiagram
    participant OS
    participant SH as signal handler
    participant T as CancellationToken
    participant SV as server::serve
    OS->>SH: Ctrl+C / SIGTERM lần 1
    SH->>T: cancel()
    T->>SV: ngừng nhận kết nối mới
    SV->>SV: chờ request đang chạy, tối đa SHUTDOWN_TIMEOUT_SECS
    alt xong trong thời hạn
        SV-->>SV: "http server stopped"
    else quá hạn
        SV-->>SV: cảnh báo, bỏ các kết nối còn lại
    end
    OS->>SH: tín hiệu lần 2 (nếu có)
    SH->>OS: exit(130) ngay lập tức
```

Token này cũng nằm trong `Ctx.shutdown`. Module có task nền thì dừng task khi token bị hủy. Worker của Phase 5 sẽ dùng cùng cơ chế này.

## 11. OpenAPI (feature `openapi`)

- Bật bằng feature `openapi` của crate `fw`. Khi bật, trait `Module` có thêm method `openapi()`.
- `docs::build` tạo document gốc gồm tên, version, security scheme `bearer_auth`, các schema `ErrorBody`, `ErrorDetail`, `FieldError`, rồi `merge` document của từng module vào.
- Phục vụ `/openapi.json` và Swagger UI ở `/docs`. Swagger UI dùng bản `vendored`, nên lúc build không cần tải từ mạng.
- Lúc chạy, bật hoặc tắt bằng `DOCS_ENABLED`. Mặc định bật khi `APP_ENV=development`, tắt khi `production`.

## 12. Viết một module

Ví dụ đầy đủ: `crates/fw/examples/minimal/main.rs`. Các phần chính:

```rust
struct GreetingsModule;

impl Module for GreetingsModule {
    fn name(&self) -> &'static str { "greetings" }

    fn routes(&self, ctx: &Ctx) -> Router {
        Router::new()
            .route("/v1/greetings", get(list).post(create))
            .with_state(GreetingsState { db: ctx.db.clone() })
    }

    fn migrations(&self) -> Option<&'static Migrator> { Some(&MIGRATOR) }

    fn openapi(&self) -> Option<utoipa::openapi::OpenApi> { Some(ApiDoc::openapi()) }
}

async fn get_one(State(s): State<GreetingsState>, Path(id): Path<Uuid>) -> AppResult<Json<Greeting>> {
    sqlx::query_as("SELECT id, text FROM example_greetings WHERE id = $1")
        .bind(id)
        .fetch_optional(&s.db)
        .await?                                   // sqlx::Error → AppError tự động
        .map(Json)
        .ok_or_else(|| AppError::not_found("greeting"))
}
```

Chạy ví dụ:

```bash
DATABASE_URL=postgres://user:pass@127.0.0.1:5432/app \
  cargo run -p fw --example minimal --features openapi
```

## 13. Đã kiểm tra

Chạy với Postgres 18 trong container tạm:

| Tình huống | Kết quả |
|---|---|
| Config sai 3 biến | Báo cả 3 lỗi một lần, thoát mã 1 |
| `migrate` | Tạo `fw._sqlx_migrations` và bảng của module, `uuidv7()` chạy được |
| Tạo, liệt kê, lấy một bản ghi | 201, 200, 404 JSON có `request_id` |
| Validation | 422 có `details` |
| Route không tồn tại, sai method | 404 `not_found`, 405 `method_not_allowed` |
| `x-request-id` hợp lệ / không hợp lệ | Giữ nguyên / thay bằng id mới |
| Panic trong handler | 500 JSON, nguyên nhân chỉ trong log |
| DB tạm dừng rồi chạy lại | `/ready` 503 rồi 200, request trả 503 `service_unavailable` |
| Trùng tên module, trùng version migration | Dừng lúc khởi động, nêu rõ tên module |
| SIGTERM | Tắt êm, log `shutdown complete` |
| `/docs`, `/openapi.json` | Swagger UI và document có route của module |

## 14. Hạn chế còn lại

- `Json`, `Path`, `Query` mặc định của Axum vẫn trả lỗi dạng text. Ví dụ UUID sai trong path trả `400 text/plain`. Phase 4 sẽ thay bằng extractor của `fw-http`.
- Chưa có unit test hay integration test. Các kiểm tra ở mục 13 được làm thủ công.
- Chưa có request timeout, CORS, rate limit (Phase 4).
- `/ready` chưa kiểm tra Redis (Phase 2).
