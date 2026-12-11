# Thiết kế Rust Backend Framework (REST API Starter Kit)

Tài liệu ghi lại các quyết định thiết kế đã chốt. Mục nào còn đang bàn được đánh dấu **[CHƯA CHỐT]**, mục cần kiểm tra kỹ thuật khi triển khai được đánh dấu **[CẦN XÁC MINH]**.

## 1. Mục tiêu và phạm vi

**Mục tiêu**
- Bộ khung backend dùng lại được giữa nhiều dự án: Axum, PostgreSQL, GoTrue, Redis, Centrifugo, Docker Compose.
- Có sẵn: Authentication, Authorization (RBAC), JWT, Session Management, REST API utilities, Database Migration, Validation, Error Handling, Logging, Background Jobs, Realtime.
- Dev bắt đầu dự án mới bằng cách lấy template, cấu hình, rồi viết Business Module bằng Rust.

**Không làm**
- Không gắn với nghiệp vụ cụ thể. Không có module E-commerce hay module mẫu làm trọng tâm.
- Không có admin UI, không có CRUD collection động kiểu PocketBase.
- File Storage: chỉ giữ chỗ (xem mục 10).

## 2. Cách phân phối: workspace crates + template app

Framework là các library crate trong một Cargo workspace. Template app là một app mỏng dùng các crate đó. Sửa lỗi framework thì các dự án chỉ cần đổi tag phiên bản trong `Cargo.toml`, không phải vá tay từng bản copy.

```
crates/
  fw/        # crate facade: App builder, trait Module, Ctx, CLI, OpenAPI; re-export các crate fw-*
  kernel/    # config, AppError, logging, request-id, db, migration, health, server, shutdown
  auth/      # GoTrueClient, verify JWT, AuthUser, session, revocation
  rbac/      # roles, permissions, Principal
  http/      # extractor trả lỗi JSON, ValidatedJson, pagination, CORS, rate limit
  jobs/      # job queue trên Postgres, retry, cron, worker
  realtime/  # Centrifugo client, publish qua outbox, cấp token
  storage/   # trait Storage (giữ chỗ)
  testing/   # test helpers, MemoryStorage
template/    # template app cho cargo-generate, có docker-compose và .env.example (mục 11, 13)
scripts/     # check-template.sh
examples/    # code order-api hiện tại, chỉ để tham khảo
```

### Crate facade `fw`

Trait `Module` cần nhắc tới kiểu của nhiều crate (`Permission` của rbac, `JobHandler` của jobs...). Các crate đó lại phụ thuộc `fw-kernel`, nên `Module` và `App` không thể nằm trong kernel mà không tạo phụ thuộc vòng. Vì vậy:

- `fw-kernel` chỉ chứa các khối nền, không biết gì về module, auth hay jobs.
- Crate `fw` phụ thuộc mọi crate `fw-*`, chứa `App`, `Module`, `Ctx`, CLI và re-export các crate kia.
- App và Business Module chỉ cần phụ thuộc một crate `fw` (bật feature `openapi` nếu cần), import qua `use fw::prelude::*`.

### Trait Module

Mọi Business Module đăng ký với framework qua một trait. Module nhận `Ctx`, tự tạo state riêng và trả về `Router` đã gắn state. Không có một `AppState` chung chứa mọi thứ. `Ctx` có `db`, `redis`, `redis_guard`, `auth`, `rbac`, `rate_limiter`, `jobs`, `realtime`, `push`, `config`, `shutdown`. `ctx.realtime` và `ctx.push` luôn có mặt; khi tắt, mọi hàm của chúng không làm gì (mục 9, 9b).

Mọi method trừ `name` đều có mặc định. Phiên bản framework sau thêm method mới luôn kèm mặc định, nên module cũ vẫn biên dịch được. Bản hiện tại có `name`, `routes`, `migrations`, `permissions`, `jobs`, `schedules`, `namespaces`, `channel_policies`, `openapi`.

```rust
trait Module: Send + Sync + 'static {
    fn name(&self) -> &'static str;
    fn routes(&self, ctx: &Ctx) -> Router { Router::new() }
    fn migrations(&self) -> Option<&'static Migrator> { None }
    fn permissions(&self) -> &'static [Permission] { &[] }
    #[cfg(feature = "openapi")]
    fn openapi(&self) -> Option<utoipa::openapi::OpenApi> { None }
    fn jobs(&self, ctx: &Ctx) -> Vec<JobHandler> { vec![] }   // ctx dùng pool của worker
    fn schedules(&self) -> Vec<Schedule> { vec![] }
    fn namespaces(&self) -> Vec<Namespace> { vec![] }
    fn channel_policies(&self, ctx: &Ctx) -> Vec<ChannelPolicy> { vec![] }
}
```

`main.rs` của app:

```rust
#[tokio::main]
async fn main() -> std::process::ExitCode {
    App::builder()
        .name(env!("CARGO_PKG_NAME"))
        .version(env!("CARGO_PKG_VERSION"))
        .module(PostsModule)
        .module(CommentsModule)
        .run()
        .await
}
```

Ví dụ chạy được: `crates/fw/examples/minimal/`.

## 3. Cơ sở dữ liệu

Postgres có hai database riêng (đã có trong `docker/postgres/init/01-init-auth-and-app.sh`):

```
Postgres server
├── database "postgres"
│   └── schema "auth"      ← GoTrue, user supabase_auth_admin
└── database "app"         ← owner app_user
    ├── schema "fw"        ← bảng của framework
    └── schema "public"    ← bảng của Business Module
```

- `app_user` là owner của database `app` nên tạo được schema `fw` mà không cần sửa init script.
- Không JOIN được giữa hai database. Các cột `user_id` trong database `app` **không có foreign key** tới `auth.users`. Cần thông tin user thì gọi GoTrue API.
- Tách database giúp app không đọc hay sửa được dữ liệu mật khẩu của GoTrue.

### Migration

- Framework chứa migration của schema `fw`. Mỗi module chứa migration của mình.
- `AppBuilder` gom tất cả thành **một chuỗi migration duy nhất** (`MigrationSet` trong kernel), sắp theo version, chạy lúc khởi động. Lý do: sqlx ghi lịch sử vào một bảng. Nếu chạy hai migrator riêng vào cùng bảng thì sqlx báo lỗi khi gặp migration do bên kia đã chạy.
- Đã xác minh với sqlx 0.9.1: `Migrator::with_migrations` nhận danh sách migration và tự sắp xếp; `create_schema` và `dangerous_set_table_name` cho phép đặt bảng lịch sử ở `fw._sqlx_migrations`.
- Bảng lịch sử: `fw._sqlx_migrations`, schema `fw` được tạo tự động.
- Hai nguồn trùng version thì app dừng lúc khởi động, báo tên cả hai module. Version dạng timestamp do `sqlx migrate add` sinh ra nên thực tế hiếm trùng.
- Nhiều instance khởi động cùng lúc không chạy migration hai lần: sqlx dùng Postgres advisory lock.
- `DB_MIGRATE_ON_START=false` để tắt migration lúc khởi động, khi đó chạy riêng bằng `app migrate`.

## 4. Kernel

- **Config**: đọc từ biến môi trường và `.env`. Mỗi crate có struct config riêng, dựng bằng `Env::parse`, báo **mọi** biến thiếu hoặc sai trong một lần, không in giá trị (có thể là secret). Biến rỗng coi như chưa đặt. Kiểu `Secret` ẩn giá trị khi in `Debug`.
- **Error**: xem mục 7.
- **Logging**: `tracing`. Log dạng dễ đọc khi dev, JSON khi production. Filter mặc định `info,sqlx::postgres::notice=warn`, đổi bằng `RUST_LOG`.
- **Request context** (trong kernel, vì `AppError` cần request id): lấy `x-request-id` của client nếu hợp lệ (chữ, số, `-_.:`, tối đa 128 ký tự), không thì sinh UUID v7. Id được trả trong header, gắn vào mọi dòng log qua span, và có trong body lỗi. Mỗi request ghi một dòng access log (method, path, status, latency); `/health` và `/ready` ghi ở mức `debug`. Query string không được log vì có thể chứa token.
- **Panic** trong handler được bắt và trả 500 theo format lỗi chuẩn, nguyên nhân được log.
- **Route không tồn tại** trả 404 `not_found`, sai method trả 405 `method_not_allowed`, đều theo format JSON.
- **DB pool**: số connection và acquire timeout lấy từ config. Hết thời gian chờ connection thì trả 503.
- **Health**: `/health` (process còn sống), `/ready` chạy mọi `HealthCheck` đã đăng ký, mỗi check tối đa 2 giây. Có check `database` và `redis`.
- **Graceful shutdown**: Ctrl+C hoặc SIGTERM lần đầu thì dừng nhận request và chờ request đang chạy trong `SHUTDOWN_TIMEOUT_SECS`; lần thứ hai thì thoát ngay. Module dùng `ctx.shutdown` (CancellationToken) để dừng task nền.
- **OpenAPI**: cargo feature `openapi` của crate `fw`, dùng `utoipa` 6 và `utoipa-swagger-ui` 10 (bản `vendored`, build không cần tải từ mạng). Ghép docs của các module, phục vụ `/openapi.json` và Swagger UI ở `/docs`. Có sẵn security scheme `bearer_auth` và schema `ErrorBody`. Bật/tắt lúc chạy bằng `DOCS_ENABLED`, mặc định bật khi development, tắt khi production.

### Biến môi trường của kernel

| Biến | Mặc định |
|---|---|
| `APP_ENV` | `development` (`development` hoặc `production`) |
| `HOST` | `0.0.0.0` |
| `PORT` | `3000` |
| `LOG_FORMAT` | `pretty` khi development, `json` khi production |
| `RUST_LOG` | `info,sqlx::postgres::notice=warn` |
| `SHUTDOWN_TIMEOUT_SECS` | `30` |
| `DATABASE_URL` | bắt buộc |
| `DB_MAX_CONNECTIONS` | `10` |
| `DB_ACQUIRE_TIMEOUT_SECS` | `5` |
| `DB_MIGRATE_ON_START` | `true` |
| `REDIS_URL` | bắt buộc |
| `REDIS_TIMEOUT_MS` | `2000`: kết nối, và giới hạn trên của mọi lệnh |
| `REDIS_GUARD_TIMEOUT_MS` | `50`: lệnh đi qua `RedisGuard` |
| `REDIS_BREAKER_FAILURES` | `5` |
| `REDIS_BREAKER_COOLDOWN_SECS` | `5` |
| `DOCS_ENABLED` | `true` khi development, `false` khi production (chỉ có khi bật feature `openapi`) |

### Redis

**Mô hình hỗ trợ:** một endpoint Redis, chạy đơn hoặc là dịch vụ managed ở chế độ không cluster (ElastiCache, Upstash...). Sentinel và Redis Cluster chưa hỗ trợ: framework dùng `ConnectionManager`, loại kết nối chỉ làm việc với một node. Dữ liệu framework lưu trong Redis là các key ngắn hạn, một node thường dư sức.

Để sau này chuyển sang Cluster chỉ cần đổi loại kết nối, mọi key và script tuân theo quy tắc của Cluster:
- Script chỉ đụng tới key được truyền qua `KEYS`, và mỗi script chỉ dùng **một** key.
- Lệnh đụng tới nhiều key (kiểm tra revocation, cache quyền) được tách thành nhiều lệnh một key, không dùng `EXISTS k1 k2` hay script nhiều key.

**`RedisGuard`: timeout chung và circuit breaker.** Mọi lệnh Redis có phương án dự phòng (kiểm tra revocation, cache quyền, rate limit) đi qua một guard dùng chung, có trong `Ctx.redis_guard`.

```
  Closed ──5 lỗi liên tiếp──▶ Open ──sau 5 giây──▶ HalfOpen (cho 1 lệnh thử)
    ▲                           ▲                      │
    └──── lệnh thử thành công ──┼──────────────────────┤
                                └── lệnh thử thất bại ─┘
```

- **Closed**: lệnh đi tới Redis với timeout `REDIS_GUARD_TIMEOUT_MS` (50 ms). Một lần thành công đặt lại bộ đếm lỗi.
- **Open**: trả `GuardError::Open` ngay, không gọi Redis. Mỗi thành phần áp dụng phương án dự phòng của nó: revocation theo `AUTH_REVOCATION_FAIL_MODE`, cache quyền đọc DB, rate limit cho qua.
- **HalfOpen**: đúng một lệnh được thử; thành công thì đóng breaker, thất bại thì mở lại thêm một chu kỳ.
- Chỉ lỗi hạ tầng (timeout, I/O, kết nối bị từ chối hoặc đứt) mới tính là lỗi. Lỗi lệnh như `WRONGTYPE` được trả về nhưng không mở breaker.
- Breaker dùng chung cho ba thành phần, nên khi một thành phần phát hiện Redis treo thì hai thành phần kia cũng bỏ qua Redis ngay. Log `warn` chỉ khi breaker đổi trạng thái; trong lúc mở, các thành phần log ở mức `debug` để không sinh một dòng cảnh báo cho mỗi request.
- `/ready` và lệnh CLI gọi Redis trực tiếp, không qua breaker, để báo đúng tình trạng.

**Vì sao chọn các ngưỡng mặc định:**
- **Timeout 50 ms**: Redis trong cùng mạng thường trả lời dưới 5 ms, nên 50 ms vẫn dư gấp 10 lần mà một request không bị chậm thêm quá nhiều.
- **5 lỗi liên tiếp**: một request đi qua tới 3 lệnh Redis (rate limit, revocation, cache quyền). Với ngưỡng 3, chỉ một request gặp trục trặc thoáng qua đã đủ mở breaker, kéo theo 5 giây fail-open cho revocation. Ngưỡng 5 cần ít nhất 2 request lỗi liên tiếp, trong khi lúc Redis treo thật vẫn mở breaker sau 2 request.
- **Chờ 5 giây**: mỗi lần thử chỉ tốn một lệnh và tối đa 50 ms, nên thử thường xuyên không tốn gì; khi Redis sống lại, hệ thống trở về bình thường trong tối đa 5 giây.

**Hệ quả cần biết:**
- Khi breaker mở, mọi lần kiểm tra quyền đều đọc DB, nên tải DB tăng.
- Với `AUTH_REVOCATION_FAIL_MODE=closed`, khi breaker mở mọi request có token nhận 503 ngay, kể cả sau một sự cố ngắn (tối đa một chu kỳ 5 giây).

### CLI

Một binary duy nhất. Không có subcommand thì là `serve`. Có đủ các lệnh dưới đây.

```
app serve                 # API + worker (mặc định)
app serve --no-jobs       # chỉ API
app worker                # chỉ worker
app migrate               # chạy migration rồi thoát
app create-admin --email <email> [--password <password>]
app grant-role --user-id <uuid> --role <role>
app revoke-role --user-id <uuid> --role <role>
app jobs list|show|retry|cancel|purge-dead   # mục 8
app realtime config [--format env|json] [--include-secrets]   # mục 9
app healthcheck [--path /ready]   # exit 0 nếu /ready của app trên 127.0.0.1:$PORT trả 200 (healthcheck của container)
```

`app realtime config` không cần DB, Redis hay GoTrue, nên chạy được trước khi dựng hạ tầng.

## 5. Authentication và Session

- GoTrue lo đăng ký, đăng nhập, refresh token. Client gọi thẳng GoTrue cho các việc này, framework không làm proxy.
- JWT ký **HS256** bằng shared secret `JWT_SECRET`, sống 300 giây (`GOTRUE_JWT_EXP`).
- **Redis là bắt buộc** (`REDIS_URL`). Kernel giữ một `ConnectionManager` dùng chung, có trong `Ctx.redis`, và `/ready` kiểm tra Redis. Kiểm tra revocation đi qua `RedisGuard` (mục 4).

### Xác minh token (`JwtVerifier`)

- Chỉ chấp nhận HS256. Kiểm tra chữ ký, `aud` (mặc định `authenticated`), `exp` với độ lệch đồng hồ `JWT_LEEWAY_SECS` (mặc định 30 giây). Bắt buộc có `sub`, `session_id`, `exp`, `iat`.
- **Từ chối token có `exp - iat` lớn hơn `JWT_MAX_LIFETIME_SECS`** (mặc định 300). Mục denylist chỉ sống ngần đó thời gian, nên một token sống lâu hơn (ví dụ GoTrue bị cấu hình sai `GOTRUE_JWT_EXP`) có thể sống lâu hơn cả mục thu hồi của nó. Lỗi này được log rõ trong trường `causes`.
- `JWT_SECRET` phải dài ít nhất 32 ký tự.

### Extractor `AuthUser`

- `user: AuthUser` bắt buộc đăng nhập. `user: Option<AuthUser>` cho phép khách; nhưng nếu có header mà token sai thì vẫn trả 401, không âm thầm coi là khách.
- Header dạng `Bearer <token>`, scheme không phân biệt hoa thường.
- Extractor dùng được với **mọi kiểu state** của module: `fw` gắn `Extension(Auth)` cho toàn bộ router, extractor lấy `Auth` từ request extensions. Module không phải thêm gì vào state của mình.
- Kết quả được cache trong request extensions, nhiều extractor trong một request chỉ verify một lần.

### Logout, ban, unban (`Auth`)

| Hành động | Thứ tự | Ghi chú |
|---|---|---|
| `logout(user)` | Redis thu hồi `session_id`, rồi GoTrue `POST /logout?scope=local` | Chỉ session hiện tại. GoTrue lỗi thì trả 503 để client thử lại, vì refresh token khi đó vẫn còn dùng được |
| `ban_user(id, duration)` | Redis thu hồi `user_id`, rồi GoTrue `PUT /admin/users/{id}` với `ban_duration` | User bị chặn ngay, không đăng nhập hay refresh được. GoTrue trả 404 thì trả 404 `not_found` |
| `unban_user(id)` | GoTrue `ban_duration: none`, rồi xóa mục Redis | Token cũ còn hạn dùng lại được |

- Ghi Redis **trước** để chặn ngay lập tức, kể cả khi GoTrue chậm.
- **TTL của mục thu hồi** = `JWT_MAX_LIFETIME_SECS + JWT_LEEWAY_SECS + GOTRUE_TIMEOUT_SECS` (mặc định 335 giây), dùng chung cho logout và ban. Lý do: trong lúc chờ GoTrue trả lời, client vẫn có thể refresh và nhận token mới mang cùng `session_id`/`user_id`; token đó sống thêm tối đa `max_lifetime + leeway` tính từ lúc đó. Bản cũ dùng thời gian còn lại của token cho logout và bỏ qua leeway, nên có khe hở.
- Key Redis: `fw:revoked:sid:<session_id>`, `fw:revoked:uid:<user_id>`.
- Admin gọi GoTrue bằng token `service_role` tự ký, sống 60 giây.
- Route có sẵn: `GET /v1/auth/me`, `POST /v1/auth/logout`. Ban/unban qua route admin của RBAC (mục 6, quyền `fw.users:ban`) hoặc từ code qua `ctx.auth.ban_user(...)`.
- Sau khi logout hoặc ban thành công, `Auth` gọi các `AuthHooks` đã đăng ký (`on_logout`, `on_ban`). Khi bật realtime, hook của `fw-realtime` ngắt kết nối Centrifugo của user (mục 9).

### Khi Redis lỗi

- Kiểm tra thu hồi đi qua `RedisGuard`: timeout `REDIS_GUARD_TIMEOUT_MS` (50 ms) và circuit breaker (mục 4). Hai key được kiểm tra bằng hai lệnh `EXISTS` trong một pipeline.
- `AUTH_REVOCATION_FAIL_MODE=open` (mặc định): cho request đi qua, log `warn`. Token bị thu hồi dùng được tối đa đến khi hết hạn.
- `AUTH_REVOCATION_FAIL_MODE=closed`: trả 503 `service_unavailable`.
- Logout và ban khi Redis lỗi luôn trả 503, không bao giờ báo thành công giả.

### Biến môi trường của auth

| Biến | Mặc định |
|---|---|
| `REDIS_URL` | bắt buộc (biến của kernel) |
| `REDIS_TIMEOUT_MS` | `2000` (biến của kernel) |
| `JWT_SECRET` | bắt buộc, ít nhất 32 ký tự, giống giá trị của GoTrue |
| `JWT_AUDIENCE` | `authenticated` |
| `JWT_MAX_LIFETIME_SECS` | `300`, phải bằng `GOTRUE_JWT_EXP` |
| `JWT_LEEWAY_SECS` | `30` |
| `GOTRUE_URL` | bắt buộc, ví dụ `http://auth:9999` trong Docker, `http://127.0.0.1:9999` khi chạy ngoài |
| `GOTRUE_TIMEOUT_SECS` | `5` |
| `AUTH_REVOCATION_FAIL_MODE` | `open` (`open` hoặc `closed`) |

### Xác nhận email, quên mật khẩu, Google, Apple (Phase 8)

Mọi luồng đăng ký và đăng nhập do GoTrue thực hiện; framework chỉ cấu hình GoTrue, cung cấp mẫu email và tài liệu. Các chi tiết dưới đây đã đối chiếu mã nguồn GoTrue v2.197.

**Xác nhận email**
- `GOTRUE_MAILER_AUTOCONFIRM=false` (biến `.env`: `AUTH_EMAIL_AUTOCONFIRM`, mặc định `false` cả khi dev). Đăng nhập trước khi xác nhận: 400 `email_not_confirmed`.
- Một email có **cả mã OTP (6 số) lẫn link**. App mobile cho người dùng nhập mã rồi gọi `POST /auth/v1/verify {type: "signup", email, token}`; link vẫn xác nhận được, rồi mở `SITE_URL`.
- Mẫu mặc định của GoTrue chỉ có link và bằng tiếng Anh. Template có mẫu tiếng Việt cho: xác nhận, quên mật khẩu, đổi email, magic link. GoTrue đọc mẫu **qua URL** (`GOTRUE_MAILER_TEMPLATES_*`), nên compose có service `mail-templates` (Caddy `file_server`, chỉ trong mạng nội bộ). Tiêu đề đặt bằng `GOTRUE_MAILER_SUBJECTS_*`.
- Khi dev, SMTP là **Mailpit**: bắt mọi email, giao diện `http://127.0.0.1:8025`, REST API cho test e2e. Biến `SMTP_*` của `.env` mặc định trỏ vào Mailpit; production thay bằng SMTP thật.
- Gửi lại email xác nhận: `POST /auth/v1/resend {type: "signup", email}`. Quên mật khẩu: `POST /auth/v1/recover {email}`, rồi `POST /auth/v1/verify {type: "recovery", email, token}` lấy phiên, rồi `PUT /auth/v1/user {password}`.
- Giới hạn gửi email của GoTrue: `GOTRUE_RATE_LIMIT_EMAIL_SENT` (mặc định 30/giờ) và `GOTRUE_SMTP_MAX_FREQUENCY` (khoảng cách tối thiểu giữa hai email tới cùng một người, mặc định 60 giây). Compose dev nới hai giá trị này để test chạy được; production giữ mặc định.
- Mật khẩu tối thiểu 8 ký tự (`GOTRUE_PASSWORD_MIN_LENGTH`, biến `.env`: `AUTH_PASSWORD_MIN_LENGTH`).
- `GOTRUE_API_REQUEST_ID_HEADER=X-Request-Id`: GoTrue ghi cùng request id với app vào log.

**Google** (tắt mặc định, `AUTH_GOOGLE_ENABLED`)
- **Native** (mobile): app lấy ID token bằng SDK của Google rồi gọi `POST /auth/v1/token?grant_type=id_token {provider: "google", id_token, nonce}`. GoTrue chấp nhận token có `aud` nằm trong `GOTRUE_EXTERNAL_GOOGLE_CLIENT_ID` (một **danh sách**: client Web, Android, iOS). Không cần secret. `AUTH_GOOGLE_SKIP_NONCE_CHECK` cho SDK không truyền nonce.
- **Chuyển hướng OAuth** (web): `GET /auth/v1/authorize?provider=google&redirect_to=...` → Google → `{API_EXTERNAL_URL}/callback` → `redirect_to`. Cần thêm secret và redirect URI; `redirect_to` phải nằm trong `GOTRUE_URI_ALLOW_LIST` (deep link của app, ví dụ `myapp://auth-callback`).
- GoTrue tự gộp tài khoản Google vào tài khoản có cùng email **đã xác minh**. Khi bật tự xác nhận, mọi email đều được coi là đã xác minh: kẻ xấu đăng ký trước bằng email của nạn nhân và giữ được quyền vào tài khoản sau khi nạn nhân đăng nhập Google. Vì vậy **production bật Google thì phải bật xác nhận email**.
- Framework không cần thay đổi: token có cùng dạng, `app_metadata.provider = "google"`.

**Apple** (tắt mặc định, `AUTH_APPLE_ENABLED`): cùng hai cách như Google. Quy định 4.8 của App Store có thể yêu cầu "Sign in with Apple" khi app iOS dùng đăng nhập Google. Native chấp nhận `aud` trong `GOTRUE_EXTERNAL_APPLE_CLIENT_ID` hoặc `GOTRUE_EXTERNAL_IOS_BUNDLE_ID`.

App mobile biết cách đăng nhập nào đang bật qua `GET /auth/v1/settings` (trường `external`).

### Xóa tài khoản (Phase 8)

App Store và Google Play yêu cầu app có tạo tài khoản phải cho người dùng tự xóa tài khoản. GoTrue không có endpoint để user tự xóa, nên framework cung cấp:

- `DELETE /v1/auth/me` (đã đăng nhập) → **202**. Admin cuối cùng không tự xóa được: 409 `rbac.last_admin`.
- Handler đẩy job `fw.users.delete` (`unique_key` theo user, bấm hai lần không tạo hai job), **rồi** thu hồi mọi phiên của user (Redis, như khi ban). Thu hồi sau khi đã đẩy job: nếu đẩy job lỗi thì user không bị khóa ngoài mà không có gì được lên lịch.
- Job `fw.users.delete`, mỗi bước idempotent, lỗi thì thử lại theo backoff:
  1. Xóa user trong GoTrue (`DELETE /admin/users/{id}`, xóa hẳn). GoTrue trả 404 nghĩa là đã xóa: tiếp tục.
  2. Một transaction: gọi `UserDataEraser` của mọi module, xóa `fw.user_roles` của user, đẩy job ngắt realtime (mã 3503). Commit, rồi làm mới cache quyền.
- Xóa GoTrue trước dữ liệu: tài khoản biến mất ngay (điều người dùng chờ đợi); dữ liệu được xóa sau, có thử lại. Hook của module lỗi mãi thì job thành `dead`, xem bằng `app jobs list --status dead`, sửa rồi `jobs retry`.
- Module khai báo cách xóa dữ liệu của mình:
  ```rust
  fn user_data_erasers(&self, ctx: &Ctx) -> Vec<Arc<dyn UserDataEraser>> {
      vec![erase_sql("DELETE FROM notes WHERE owner_id = $1")]
  }
  ```
  Trait `UserDataEraser` (`erase(user_id, &mut PgConnection)`, cho logic tùy ý) và `erase_sql(...)` (một câu SQL, `$1` là user id) nằm trong `fw-auth`, để crate khác của framework (push notification ở Phase 9) cũng dùng được.
- Đăng ký lại bằng cùng email sau khi xóa tạo user mới với id mới.

### Ghi chú cho docker-compose (Phase 7)

- Healthcheck của Postgres phải dùng TCP (`pg_isready -h 127.0.0.1`). Image Postgres chạy init script trên một server tạm chỉ nghe Unix socket rồi khởi động lại; healthcheck qua socket báo healthy quá sớm và app kết nối vào lúc server đang restart (đã gặp khi kiểm tra Phase 4).
- GoTrue v2.197 trong compose hiện tại phát token có `role: ""`. Cần đặt `GOTRUE_JWT_DEFAULT_GROUP_NAME=authenticated` để có `role: authenticated` như Supabase. Framework không dựa vào claim này để phân quyền.

## 6. Authorization (RBAC)

### Khái niệm

```
Permission  "posts:update"           ← một hành động, do code khai báo
Role        "editor"                 ← nhóm permission, do admin tạo lúc vận hành
RolePerm    editor → posts:update    ← admin gán permission cho role
UserRole    user An → editor         ← admin gán role cho user
```

Code chỉ biết tới permission. Role là dữ liệu, admin thêm role mới không cần deploy lại. Quyền được đọc từ DB (qua cache) ở mỗi request, không nằm trong JWT, nên đổi quyền có hiệu lực ngay.

### Bảng

Migration của framework: `crates/rbac/migrations/`, chạy trước migration của module trong cùng chuỗi (nguồn `fw`).

```sql
fw.roles            (name PK, description, is_superuser, is_system, created_at)
fw.permissions      (code PK, description, module, created_at)
fw.role_permissions (role_name → fw.roles, permission_code → fw.permissions)  -- ON DELETE CASCADE
fw.user_roles       (user_id UUID, role_name → fw.roles, created_at)          -- user_id từ GoTrue, không có FK
```

- Role được định danh bằng **tên** (khóa chính), không dùng id UUID như bản thiết kế đầu. Lý do: bảng đọc được ngay trong Adminer, URL API dùng tên (`/v1/admin/roles/editor`). Đổi tên role không được hỗ trợ.
- Tên role: `^[a-z][a-z0-9_-]{0,63}$`.

### Quy ước

- Permission có dạng `tài_nguyên:hành_động`: tài nguyên gồm một hoặc nhiều đoạn nối bằng `.`, mỗi đoạn và hành động là chữ thường, số, `_`, bắt đầu bằng chữ; tối đa 100 ký tự.
- Permission của framework có prefix `fw.`: `fw.users:ban`, `fw.roles:manage`. Module dùng prefix này thì app dừng lúc khởi động.
- Module khai báo permission bằng hằng `Permission::new(code, description)` và trả về từ `Module::permissions()`. Lúc khởi động, framework kiểm tra định dạng, trùng lặp giữa các module, rồi upsert vào `fw.permissions` (cập nhật mô tả nếu đổi).
- **`granted_to_member()`**: permission được gán cho `member` **lần đầu** được đăng ký. Admin bỏ đi thì lần khởi động sau không gán lại. Nhờ vậy app mới deploy dùng được ngay mà không cần admin cấu hình.
- Permission bị xóa khỏi code **không** tự bị xóa khỏi DB, chỉ log cảnh báo danh sách (bản cũ có thể vẫn đang chạy khi deploy cuốn chiếu).
- Tên module `fw` dành riêng cho framework.
- Role hệ thống (không xóa được):
  - `admin`: `is_superuser`, luôn qua mọi kiểm tra.
  - `member`: mọi user đã đăng nhập tự có, không cần row trong `fw.user_roles`, không gán hay gỡ được.
- Luôn phải còn ít nhất một user có role `admin`: gỡ admin cuối cùng trả 409 `rbac.last_admin`. Các lần gỡ đồng thời được tuần tự hóa bằng `FOR UPDATE` trên role superuser.
- Gán role kiểm tra user có tồn tại trong GoTrue (vì không có FK).

### Cache quyền

- Quyền hiệu lực của user (role, superuser, danh sách permission) được cache trong Redis, key `fw:rbac:access:<epoch>:<user_id>`, TTL `RBAC_CACHE_TTL_SECS` (mặc định 60, `0` để tắt).
- **Vô hiệu hóa bằng epoch**: mọi thay đổi (quyền của role, gán/gỡ role, xóa role, permission mới lúc khởi động) tăng `fw:rbac:epoch` **sau khi** commit DB. Mọi mục cache cũ không còn được đọc. Đọc epoch và mục cache bằng hai lệnh `GET` riêng (không dùng script), nên hai key có thể nằm ở hai slot khác nhau của Cluster.
- Không có race: request đọc epoch **trước** khi đọc DB. Nếu thay đổi commit ở giữa, kết quả cũ được ghi dưới epoch cũ, không ai đọc nữa.
- Mọi lệnh đi qua `RedisGuard`. Redis lỗi, chậm hơn 50 ms hoặc breaker đang mở: đọc thẳng DB. Lỗi cache không bao giờ từ chối quyền.
- Không tăng được epoch (Redis lỗi lúc admin đổi quyền): instance đó ghi nhớ, **bỏ qua cache** cho tới khi tăng lại được, và thử tăng ở mỗi lần kiểm tra quyền sau đó. Nhờ vậy mục cache cũ không được dùng lại khi Redis sống lại. Instance khác không biết lần tăng bị lỡ, nên có thể dùng mục cache cũ tối đa tới khi hết TTL.

### Kiểm tra trong handler

Framework lo quyền theo **loại hành động**. Kiểm tra **quyền sở hữu** bản ghi do module tự làm.

```rust
mod perms {
    use fw::Permission;
    pub const CREATE:     Permission = Permission::new("posts:create", "Create posts").granted_to_member();
    pub const UPDATE:     Permission = Permission::new("posts:update", "Edit own posts").granted_to_member();
    pub const UPDATE_ANY: Permission = Permission::new("posts:update_any", "Edit any post");
    pub const ALL: &[Permission] = &[CREATE, UPDATE, UPDATE_ANY];
}

impl Module for PostsModule {
    fn permissions(&self) -> &'static [Permission] { perms::ALL }
    // ...
}

async fn update_post(principal: Principal, /* ... */) -> AppResult<...> {
    let post = /* ... */;
    let allowed = principal.has(perms::UPDATE_ANY)
        || (principal.has(perms::UPDATE) && post.author_id == principal.user_id());
    if !allowed {
        return Err(AppError::not_found("post"));   // 404, không lộ việc bản ghi tồn tại
    }
    // ...
}

// Trường hợp đơn giản: 403 forbidden "missing permission 'posts:create'"
principal.require(perms::CREATE)?;
```

- `Principal` = `AuthUser` + quyền đã nạp. `Option<Principal>` cho route khách cũng dùng được. Như `AuthUser`, extractor dùng được với mọi kiểu state (lấy `Rbac` từ request extensions) và cache kết quả trong request.
- Kiểu marker type `RequireRole<Merchant>` của dự án cũ được thay bằng `Principal`, vì kiểu marker không kết hợp được với kiểm tra sở hữu.

### Route có sẵn

| Route | Quyền | Ghi chú |
|---|---|---|
| `GET /v1/auth/me/access` | đã đăng nhập | role, superuser, permission của mình, để frontend ẩn/hiện chức năng |
| `GET /v1/admin/permissions` | `fw.roles:manage` | |
| `GET, POST /v1/admin/roles` | `fw.roles:manage` | tạo role: `{name, description}`, 201; trùng tên 409 `rbac.role_exists` |
| `GET, DELETE /v1/admin/roles/{name}` | `fw.roles:manage` | xóa role hệ thống: 409 `rbac.system_role` |
| `PUT /v1/admin/roles/{name}/permissions` | `fw.roles:manage` | `{permissions: [...]}` thay toàn bộ; code không tồn tại: 422 |
| `GET /v1/admin/users/{user_id}/roles` | `fw.roles:manage` | role gán trực tiếp (không liệt kê `member`) |
| `PUT, DELETE /v1/admin/users/{user_id}/roles/{name}` | `fw.roles:manage` | idempotent, 204 |
| `POST /v1/admin/users/{user_id}/ban` | `fw.users:ban` | body tùy chọn `{duration: "24h"}`, mặc định vĩnh viễn; tự ban mình: 409 `rbac.cannot_ban_self` |
| `POST /v1/admin/users/{user_id}/unban` | `fw.users:ban` | |

Các route này dùng extractor của `fw-http`.

### CLI

- `app create-admin --email <email> [--password <password>]`: không có `--password` thì đọc mật khẩu từ stdin (tránh lưu vào shell history; khi gõ tay vẫn hiện chữ). Tạo user trong GoTrue với email đã xác nhận, rồi gán `admin`. Email đã tồn tại: GoTrue trả 422, dùng `grant-role` thay thế.
- `app grant-role --user-id <uuid> --role <role>`, `app revoke-role --user-id <uuid> --role <role>`.
- Các lệnh này chạy migration trước (trừ khi `DB_MIGRATE_ON_START=false`), nên dùng được trên DB trống.

### Biến môi trường của RBAC

| Biến | Mặc định |
|---|---|
| `RBAC_CACHE_TTL_SECS` | `60`, `0` để tắt cache |

## 7. REST API

### Error response

```json
{
  "error": {
    "code": "validation_failed",
    "message": "Invalid input",
    "details": [
      { "field": "email", "code": "email", "message": "invalid email format" }
    ],
    "request_id": "01JF3K8Z..."
  }
}
```

- `code`: chuỗi cố định, không bao giờ đổi. Frontend xử lý và hiển thị câu chữ dựa trên `code`.
- `message`: mô tả cho dev. Message của framework viết **tiếng Anh**. Module viết bằng ngôn ngữ nào tùy dự án.
- `details`: chỉ có khi lỗi validation.
- `request_id`: khớp với log.
- Lỗi 5xx luôn trả message chung chung, chi tiết chỉ nằm trong log.
- Không dùng RFC 9457 (Problem Details) vì trường `type` bắt buộc dạng URL không cần thiết ở đây.

### Mã lỗi của framework

| HTTP | `code` | Khi nào |
|---|---|---|
| 400 | `bad_request` | JSON sai cú pháp, thiếu header |
| 401 | `unauthorized` | Thiếu hoặc sai token |
| 401 | `token_expired` | Token hết hạn, frontend nên refresh |
| 401 | `session_revoked` | Đã logout hoặc bị ban |
| 403 | `forbidden` | Không đủ permission |
| 404 | `not_found` | Không tìm thấy (cả route không tồn tại) |
| 405 | `method_not_allowed` | Route có nhưng sai method |
| 409 | `conflict` | Xung đột dữ liệu |
| 413 | `payload_too_large` | Body quá lớn |
| 415 | `unsupported_media_type` | Thiếu `Content-Type: application/json` |
| 422 | `validation_failed` | Validate thất bại |
| 429 | `rate_limited` | Vượt rate limit, kèm `Retry-After` |
| 500 | `internal_error` | Lỗi server |
| 503 | `request_timeout` | Xử lý quá `HTTP_REQUEST_TIMEOUT_SECS` |
| 503 | `service_unavailable` | DB, Redis, GoTrue hoặc Centrifugo không sẵn sàng |

Module định nghĩa mã nghiệp vụ có prefix là tên module, ví dụ `orders.invalid_transition`.

### Xử lý lỗi trong code

Dùng `thiserror` ở mọi tầng. Framework **không** phụ thuộc `anyhow`, vì `anyhow` xóa thông tin kiểu lỗi và không hợp với library. Dev vẫn tự do dùng `anyhow` trong module.

1. **Mỗi crate framework có enum lỗi riêng** (`ConfigError`, `GoTrueError`, `RevocationError`, `CentrifugoError`, `JobError`...), không biết gì về HTTP.
2. **`AppError` là lỗi ở ranh giới HTTP**, dạng struct (module không thêm được variant vào enum của framework):

   ```rust
   pub type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

   #[derive(Debug, thiserror::Error)]
   #[error("{code}: {message}")]
   pub struct AppError {
       status: StatusCode,
       code: Cow<'static, str>,
       message: String,
       details: Vec<FieldError>,
       #[source]
       source: Option<BoxError>,   // chỉ ghi log
   }

   AppError::not_found("post")
   AppError::forbidden("cannot edit this post")
   AppError::conflict("posts.slug_taken", "slug already taken")
   AppError::internal(err)
   ```

   Framework có sẵn `From<sqlx::Error>` (→ 500), `From<GoTrueError>` và `From<CentrifugoError>` (→ 503). Khi trả response, `AppError` log cả chuỗi lỗi gốc. Lỗi 4xx log mức `warn`, 5xx mức `error`.
3. **Business Module** dùng enum lỗi riêng ở tầng service/repository, cài `From<ModuleError> for AppError` để handler dùng `?`. Module nhỏ có thể trả thẳng `AppError`.

### Extractor trả lỗi JSON

Extractor mặc định của Axum (`Json`, `Path`, `Query`) trả lỗi dạng text thuần. Crate `fw-http` có `Json`, `Path`, `Query` cùng tên, cùng cách dùng, nhưng lỗi theo format chuẩn. Chúng có trong `fw::prelude`.

| Vấn đề | Status | `code` |
|---|---|---|
| Thiếu `Content-Type: application/json` | 415 | `unsupported_media_type` |
| Body lớn hơn `HTTP_BODY_LIMIT_BYTES` | 413 | `payload_too_large` |
| JSON sai cú pháp, sai kiểu, thiếu field | 400 | `bad_request` |
| Path không parse được (ví dụ không phải UUID) | 400 | `bad_request` |
| Query string không parse được | 400 | `bad_request` |
| Rule validation thất bại (`ValidatedJson`) | 422 | `validation_failed` |

- JSON đúng cú pháp nhưng sai kiểu hay thiếu field là lỗi của client, nên trả 400 chứ không phải 422 như Axum. `validation_failed` chỉ dành cho rule nghiệp vụ, luôn kèm `details`.
- `Option<Json<T>>`: `None` khi request không có header `Content-Type` (body tùy chọn); có header mà body sai thì vẫn 400.
- Route không tồn tại trả 404 `not_found`, sai method trả 405 `method_not_allowed` (kernel).

### Quy ước

- Tài nguyên thuộc người khác: trả **404**, không trả 403, để không lộ việc bản ghi tồn tại.
- Response thành công **không bọc** trong `{ "data": ... }`. `200` trả object, `201` khi tạo mới, `204` không có body.
- Field JSON dạng `snake_case`. Thời gian theo RFC 3339, UTC.
- Mọi API có prefix `/v1`.
- ID của bảng mới dùng **UUID v7** (`DEFAULT uuidv7()`, có sẵn trong Postgres 18): tăng dần theo thời gian, index ít phân mảnh.

### Validation

Dùng crate `validator` (0.21, derive):

```rust
#[derive(Deserialize, Validate)]
struct NewPost {
    #[validate(length(min = 1, max = 200), custom(function = "not_blank"))]
    title: String,
    #[validate(email)]
    contact: String,
    #[validate(nested)]
    items: Vec<Item>,
}

async fn create(ValidatedJson(body): ValidatedJson<NewPost>) -> AppResult<...> { ... }
```

- Lỗi trả 422 `validation_failed`, mỗi rule sai là một mục trong `details`, sắp theo tên field. Field lồng nhau dùng `.`, phần tử danh sách dùng `[i]`: `items[2].quantity`.
- `code` của detail là tên rule (`length`, `range`, `email`...) hoặc code của custom validator. `message` lấy từ `message = "..."` của rule, không có thì framework sinh câu tiếng Anh (`length must be between 1 and 200`).
- `ValidatedQuery<T>` làm tương tự cho query string. `fw::http::validate::validate(&value)` dùng khi cần validate thủ công.
- Macro derive gọi tới `::validator`, nên module dùng `#[derive(Validate)]` phải tự thêm `validator` vào `Cargo.toml` (cùng phiên bản với framework).

### Pagination

Có cả hai kiểu, trong `fw-http`:

```
Cursor:  GET /v1/posts?limit=20&cursor=eyJ...
         → { "items": [...], "next_cursor": "eyJ..." }        // null ở trang cuối

Offset:  GET /v1/posts?page=2&per_page=20
         → { "items": [...], "page": 2, "per_page": 20, "total": 153 }
```

```rust
async fn list(Query(p): Query<CursorParams>, ...) -> AppResult<Json<CursorPage<Post>>> {
    let after: Option<Uuid> = p.decode()?;                  // cursor lạ → 400 "invalid cursor"
    let rows = sqlx::query_as("... WHERE ($1::uuid IS NULL OR id < $1) ORDER BY id DESC LIMIT $2")
        .bind(after).bind(p.fetch_limit())                    // lấy dư 1 dòng để biết còn trang sau
        .fetch_all(&db).await?;
    Ok(Json(CursorPage::new(rows, &p, |post| post.id)))
}
```

- `limit` và `per_page` mặc định 20, bị kẹp vào khoảng 1 đến 100 (không báo lỗi). `page` nhỏ hơn 1 coi như 1.
- Cursor là base64 URL-safe của JSON vị trí, mờ với client. Mọi kiểu `Serialize` dùng được làm vị trí, ví dụ `(created_at, id)`.
- Với id UUID v7 (tăng theo thời gian), `ORDER BY id DESC` và cursor là id là đủ cho "mới nhất trước", không cần cột thời gian riêng.
- Cursor không cần ký: sửa cursor chỉ đưa client tới một vị trí khác mà họ vốn đã xem được.
- Cursor: nhanh, ổn định khi dữ liệu thêm liên tục, dùng cho feed và lịch sử. Offset: có số trang và tổng số, dùng cho bảng quản trị; chậm khi offset lớn, tốn thêm một câu `COUNT`.
- Có `IntoParams`/`ToSchema` cho OpenAPI: `params(CursorParams)`, `body = CursorPage<Post>`.

### Giới hạn request

- **Body**: `HTTP_BODY_LIMIT_BYTES` (mặc định 2 MiB), áp dụng cho mọi extractor đọc body. Vượt quá: 413.
- **Thời gian xử lý**: `HTTP_REQUEST_TIMEOUT_SECS` (mặc định 30, `0` để tắt). Quá hạn: 503 `request_timeout`. Future của handler bị hủy, transaction đang mở bị rollback.

### CORS

- `CORS_ALLOWED_ORIGINS`: rỗng (mặc định) thì không gửi header CORS, trình duyệt chỉ cho gọi cùng origin. Danh sách cách nhau bằng dấu phẩy (`http://localhost:5173,https://app.example.com`), hoặc `*`.
- Mỗi origin phải dạng `scheme://host[:port]`, không có path hay `/` ở cuối; sai thì app dừng lúc khởi động.
- Không cho phép credentials (cookie): API dùng bearer token.
- Method: GET, POST, PUT, PATCH, DELETE. Header: `authorization`, `content-type`, `x-request-id`, `idempotency-key`. Expose: `x-request-id`, `retry-after`. Preflight cache `CORS_MAX_AGE_SECS` (600).
- CORS là layer ngoài cùng (trong request context), nên mọi câu trả lời, kể cả 404, 413, 429, đều có header CORS. Nếu không, trình duyệt giấu body lỗi khỏi frontend.

### IP client và reverse proxy

- `TRUSTED_PROXY_HOPS` = số proxy đứng trước app (mặc định 0). IP client là mục thứ N tính từ bên phải của `X-Forwarded-For`, kể cả TCP peer; dừng sớm nếu thiếu mục hoặc mục không phải IP.
- `0`: dùng TCP peer, bỏ qua header. Đặt quá cao thì client giả được IP; quá thấp thì mọi client chung IP của proxy.
- Extractor `ClientIp` cho handler. Server chạy với `ConnectInfo<SocketAddr>` để có TCP peer.

### Rate limit

Đếm trong Redis, dùng chung giữa mọi instance. Có hai thuật toán, chọn qua `Quota`:

| | Sliding Window Counter (mặc định) | Token Bucket (GCRA) |
|---|---|---|
| Khai báo | `Quota::per_minute(60)` | `Quota::per_minute(60).burst(10)` |
| Ý nghĩa | Tối đa khoảng 60 request trong 60 giây gần nhất | Gửi dồn tối đa 10, sau đó trung bình 1 request/giây |
| Cách tính | `trước × phần còn lại của cửa sổ trước + hiện tại ≤ giới hạn` | Lưu thời điểm dự kiến của request kế tiếp (TAT) |
| Dữ liệu | 1 hash: chỉ số cửa sổ, số đếm hiện tại, số đếm trước | 1 số |
| Phù hợp | Giới hạn kiểu "N lần mỗi phút" cho người dùng | API cho máy gọi, cần lưu lượng đều nhưng cho phép dồn ngắn |

- Fixed Window cũ đã bị bỏ: sát ranh giới cửa sổ nó cho phép gấp đôi giới hạn, và không có ưu điểm nào so với Sliding Window.
- Sliding Window là ước lượng, giả định request của cửa sổ trước phân bố đều; lưu lượng thật có thể lệch nhẹ so với giới hạn. Request bị từ chối không được đếm.
- `Retry-After` được tính tới lúc request kế tiếp được phép. Với Sliding Window, nếu cửa sổ hiện tại đã đầy, thời gian chờ có thể dài hơn một cửa sổ (số đếm hiện tại còn tính vào cửa sổ sau).
- Thời gian lấy từ lệnh `TIME` của Redis trong script, nên các instance lệch đồng hồ vẫn tính giống nhau. Mỗi script chỉ dùng một key qua `KEYS`.

| Cách dùng | Khóa | Cấu hình |
|---|---|---|
| Toàn cục | IP client | `RATE_LIMIT_PER_MINUTE` (mặc định `0` = tắt); không áp dụng cho `/health`, `/ready` |
| Theo nhóm route | IP client | `RateLimit::per_minute("contact.send", 5).apply(router)` |
| Trong handler | tùy ý, ví dụ user id | `ctx.rate_limiter.check("posts.create", user.id(), Quota::per_minute(10)).await?` |
| Theo nhóm route, theo user (Phase 10) | user id nếu token hợp lệ, không thì IP | `RateLimit::per_minute("notes.api", 120).per_user().apply(router)` |

**Theo user (`.per_user()`)**: người dùng mobile qua mạng di động dùng chung IP (CGNAT), nên giới hạn theo IP chặn lẫn nhau. Với `.per_user()`, middleware xác minh token đầy đủ (chữ ký, danh sách thu hồi) **trước** khi đếm, rồi đếm theo `user_id` (key `...:u:<user_id>`); request không có token hoặc token sai đếm theo IP ở key riêng (`...:ip:<ip>`), handler vẫn trả 401 như thường. Người khác không đốt được hạn mức của nạn nhân, vì token phải hợp lệ. User đã xác minh được lưu trong request, nên `AuthUser`/`Principal` của handler không xác minh lần hai. `fw-http` phụ thuộc thêm `fw-auth` (không vòng: `fw-auth` chỉ phụ thuộc kernel).

- Vượt giới hạn: 429 `rate_limited`, header `Retry-After` (giây, tối thiểu 1).
- `RateLimit::per_minute(...).burst(n)` cho nhóm route; `RATE_LIMIT_BURST` cho giới hạn toàn cục (`0` = Sliding Window).
- Key Redis: `fw:rl:sw:<bucket>:<key>` (Sliding Window), `fw:rl:tb:<bucket>:<key>` (Token Bucket). Thuật toán nằm trong key, nên đổi thuật toán của một bucket không gặp giá trị sai kiểu.
- Mọi lệnh đi qua `RedisGuard`. Redis lỗi, chậm hoặc breaker mở: cho request đi qua. Rate limit không bao giờ làm sập API.
- Giới hạn toàn cục mặc định tắt vì sau proxy chưa cấu hình `TRUSTED_PROXY_HOPS`, mọi client chung một IP và cả API sẽ bị chặn cùng lúc. Bật khi đã đặt đúng số proxy.
- Giới hạn toàn cục chỉ theo IP, không theo user: middleware chạy trước khi token được xác minh, và đếm theo `sub` chưa xác minh cho phép kẻ khác đốt hạn mức của nạn nhân.

### Thứ tự middleware

Từ ngoài vào trong:

```
request_context (request id, span, access log)
  CatchPanic
    CORS
      TrustedProxies, RateLimiter (extensions)
        rate limit toàn cục
          timeout
            body limit
              Extension(Auth), Extension(Rbac)
                router + fallback 404/405
                  route_layer của module (RateLimit)
                    handler
```

### Biến môi trường của HTTP

| Biến | Mặc định |
|---|---|
| `HTTP_BODY_LIMIT_BYTES` | `2097152` (2 MiB) |
| `HTTP_REQUEST_TIMEOUT_SECS` | `30`, `0` để tắt |
| `CORS_ALLOWED_ORIGINS` | rỗng (không CORS); danh sách origin hoặc `*` |
| `CORS_MAX_AGE_SECS` | `600` |
| `RATE_LIMIT_PER_MINUTE` | `0` (tắt) |
| `RATE_LIMIT_BURST` | `0`: Sliding Window; `> 0`: Token Bucket với dung lượng này |
| `TRUSTED_PROXY_HOPS` | `0` |

## 8. Background Jobs

Crate `fw-jobs`.

### Nguyên tắc

- Queue nằm trên Postgres, bảng `fw.jobs`. Không thêm hạ tầng mới.
- Job được ghi **trong cùng transaction** với dữ liệu nghiệp vụ: dữ liệu commit thì job tồn tại, rollback thì job mất.
- Đảm bảo **chạy ít nhất một lần**. Có thể chạy hai lần trong trường hợp hiếm (worker chết giữa chừng, job bị hủy vì quá timeout), nên **job phải idempotent**.
- Mọi mốc thời gian (`run_at`, `locked_until`, tick của cron) lấy từ `now()` của Postgres, nên các instance lệch đồng hồ vẫn khớp nhau.

### Bảng

```sql
fw.jobs (
  id            BIGINT identity,      -- số nguyên để gõ trong CLI: app jobs retry 42
  queue         TEXT 'default',       -- có sẵn, bản đầu chỉ dùng 'default'
  name          TEXT,                 -- Job::NAME
  payload       JSONB,
  status        TEXT,                 -- pending | running | done | dead | cancelled
  priority      SMALLINT 0,           -- nhỏ hơn chạy trước
  attempts, max_attempts,
  run_at,                             -- thời điểm sớm nhất được chạy
  locked_until, locked_by,            -- hạn giữ job và worker đang giữ
  last_error, unique_key,
  created_at, started_at, finished_at
)
fw.cron_state (name PK, last_tick)    -- mỗi mốc cron chỉ tạo một job
```

- `id` dùng `BIGINT` thay vì UUID v7 (quy ước chung ở mục 7): bảng ghi xóa liên tục, index nhỏ hơn, và id ngắn để gõ trong CLI.
- Job đang chờ thử lại vẫn là `pending`, với `attempts > 0`, `last_error` và `run_at` ở tương lai. Không có trạng thái `failed` riêng.

### Vòng đời

```
                 ┌──────── lỗi, còn lượt (run_at = now + backoff) ────────┐
                 ▼                                                         │
enqueue ──▶ pending ──worker nhận──▶ running ──thành công──▶ done          │
              │  ▲                     │  └─────────────────────────────────┘
              │  │                     ├── lỗi Permanent / hết lượt ──▶ dead
              │  └─ app tắt: trả lại ──┤
              │     (không tính lượt)  └── quá hạn giữ (worker chết) ──▶ pending hoặc dead
              └── app jobs cancel ──▶ cancelled
dead, cancelled ── app jobs retry ──▶ pending (attempts = 0)
```

### Viết job

Job có state riêng của module, giống cách module tạo state cho route (mục 11). Dependency bên ngoài (mailer, thanh toán) nằm trong state nên mock được khi test.

```rust
#[derive(Serialize, Deserialize)]
pub struct SendWelcomeEmail { pub user_id: Uuid }

impl Job for SendWelcomeEmail {
    const NAME: &'static str = "users.send_welcome_email";
    type State = UsersState;

    // Tùy chọn, có mặc định:
    // const MAX_ATTEMPTS: u32 = 10;
    // const TIMEOUT: Duration = Duration::from_secs(300);
    // const PRIORITY: i16 = 0;
    // fn backoff(attempt: u32) -> Duration { ... }

    async fn run(self, state: &UsersState, ctx: &JobContext) -> Result<(), JobError> {
        state.mailer.send_welcome(self.user_id).await?;   // lỗi bất kỳ qua `?` → thử lại
        Ok(())
    }
}

impl Module for UsersModule {
    fn jobs(&self, ctx: &Ctx) -> Vec<JobHandler> {
        vec![JobHandler::new::<SendWelcomeEmail>(UsersState::new(ctx))]
    }
}
```

`JobError`:

| Biến thể | Tạo bằng | Worker làm gì |
|---|---|---|
| `Retry` | `?` trên lỗi bất kỳ, hoặc `JobError::retry(e)` | Thử lại sau `backoff(attempt)` |
| `RetryAfter` | `JobError::retry_after(duration, e)` | Thử lại sau đúng `duration` (ví dụ dịch vụ ngoài trả `Retry-After`) |
| `Permanent` | `JobError::permanent(e)` | Chuyển thẳng sang `dead` |

- Tên job: `<module>.<việc>`, prefix `fw.` dành cho framework. Trùng tên giữa các module thì app dừng lúc khởi động.
- Payload không đọc được (đổi kiểu field mà job cũ còn trong hàng đợi) là lỗi Permanent: chuyển `dead`, sửa code xong thì `app jobs retry`.
- **Đổi `NAME` của job** thì phải chờ job cũ chạy hết, vì worker chỉ nhận tên nó biết.

### Đẩy job

```rust
// Trong transaction của nghiệp vụ
let mut tx = db.begin().await?;
repo::insert_user(&mut tx, ...).await?;
jobs::enqueue(&mut tx, &SendWelcomeEmail { user_id }).await?;
tx.commit().await?;

// Có tùy chọn
jobs::enqueue_with(&mut tx, &job, Enqueue::new()
    .delay(Duration::from_secs(3600))     // hoặc .run_at(thời_điểm)
    .priority(-10)
    .max_attempts(3)
    .unique_key(format!("reindex:{post_id}"))
).await?;

// Không có transaction
ctx.jobs.enqueue(&job).await?;
```

- Kết quả `Enqueued { id, duplicate }`.
- **`unique_key` chỉ chặn trùng khi job cùng tên cùng key còn `pending` hoặc `running`** (unique index có điều kiện). Trùng thì không tạo job mới, trả id của job đang có (`duplicate: true`). Dùng để gom: 10 lần sửa bài chỉ tạo một job reindex đang chờ. Yêu cầu "chỉ làm một lần" là quy tắc nghiệp vụ, lưu ở dữ liệu của module (ví dụ cột `welcome_sent_at`).

### Worker

1. **Nhận job**: một câu `UPDATE ... FROM (SELECT ... FOR UPDATE SKIP LOCKED)`, sắp theo `priority, run_at, id`, chỉ lấy tên job worker đã đăng ký, đúng số chỗ trống. Đặt `running`, tăng `attempts`, `locked_until = now() + TIMEOUT + 30 giây`, `locked_by = id worker`. Commit ngay.
2. **Chạy job** trong task riêng, không giữ transaction hay lock nào, với `tokio::time::timeout(TIMEOUT)`. Panic trong job được bắt và tính là lỗi có thể thử lại.
3. **Ghi kết quả** bằng một câu UPDATE có điều kiện `locked_by` và `attempts` khớp, để worker chậm không ghi đè kết quả của lần chạy sau.

- **Timeout thay cho heartbeat**: job quá `TIMEOUT` bị hủy. Thời gian giữ dài hơn timeout 30 giây, nên không bao giờ có hai worker chạy cùng một job.
- **Worker chết**: mỗi worker quét định kỳ các job `running` quá hạn giữ, trả về `pending` (hoặc `dead` nếu hết lượt).
- **Deploy cuốn chiếu**: worker chỉ nhận tên job nó đã đăng ký. Job mới do API bản mới tạo nằm chờ worker bản mới, không bị worker cũ chuyển sang `dead`.
- **Tắt app**: ngừng nhận job mới, chờ job đang chạy trong `SHUTDOWN_TIMEOUT_SECS`, rồi trả các job chưa xong về `pending` (không tính lượt thử). Nhờ vậy sau deploy job chạy lại ngay, không phải chờ hết hạn giữ.
- **Backoff mặc định**: `15 giây × 2^(n−1)`, tối đa 1 giờ, lệch ngẫu nhiên ±20% (tính bằng `random()` trong SQL). Với 10 lượt: 15s, 30s, 1m, 2m, 4m, 8m, 16m, 32m, 1h, tổng khoảng 2 giờ trước khi `dead`.
- **Kết nối DB riêng**: worker và state của job dùng pool riêng (`JOBS_DB_MAX_CONNECTIONS`, mặc định số job song song + 2), nên job nặng không chiếm kết nối của request HTTP.
- **Polling** `JOBS_POLL_INTERVAL_MS` (500). Có job vừa xong thì nhận tiếp ngay, không chờ hết chu kỳ. `LISTEN/NOTIFY` để dành cho sau.
- **Log**: mỗi job có span `job_id`, `name`, `attempt`. Thành công log `debug`, lỗi còn lượt `warn`, chuyển `dead` `error`.
- **Dọn dẹp**: job cron có sẵn `fw.jobs.cleanup` chạy mỗi giờ, xóa job `done` và `cancelled` cũ hơn `JOBS_RETENTION_DAYS` (7), theo từng lô để không khóa bảng lâu. Job `dead` giữ cho tới khi xóa bằng CLI.

### Job định kỳ (cron)

```rust
fn schedules(&self) -> Vec<Schedule> {
    vec![
        Schedule::cron("users.cleanup", "0 3 * * *", CleanupJob),       // 3:00 UTC mỗi ngày
        Schedule::every("users.sync", Duration::from_secs(30), SyncJob),
        Schedule::cron("reports.daily", "0 1 * * *", ReportJob).allow_overlap().catch_up(),
    ]
}
```

- Cú pháp 5 trường chuẩn (`phút giờ ngày tháng thứ`), **chỉ UTC**. Chu kỳ dưới một phút dùng `Schedule::every`, mốc căn theo bội số của chu kỳ tính từ epoch nên mọi instance tính cùng mốc.
- Biểu thức sai, trùng tên lịch, hoặc lịch dùng job chưa đăng ký: app dừng lúc khởi động.
- **Đúng một job mỗi mốc** khi chạy nhiều instance: instance nào cập nhật được `fw.cron_state.last_tick` (điều kiện `last_tick < mốc`) thì tạo job, trong cùng transaction.
- **Lần trước chưa xong khi tới mốc mới**: mặc định bỏ qua mốc mới (job dùng `unique_key` theo tên lịch); `.allow_overlap()` để chạy chồng.
- **Bỏ lỡ mốc vì mọi instance đều tắt**: mặc định bỏ qua; `.catch_up()` chạy bù **một** lần cho mốc gần nhất khi khởi động lại. Lịch mới (chưa có trong `fw.cron_state`) không chạy bù lần đầu deploy.
- Bộ lập lịch chạy trong mọi process có worker (`serve` và `worker`).

### Chế độ chạy và CLI

```
app serve            # API + worker + bộ lập lịch (mặc định)
app serve --no-jobs  # chỉ API
app worker           # chỉ worker + bộ lập lịch, không HTTP

app jobs list [--status <s>] [--name <n>] [--limit 50]
app jobs show <id>
app jobs retry <id>                    # dead hoặc cancelled → pending, attempts = 0
app jobs cancel <id>                   # chỉ job pending
app jobs purge-dead [--older-than-days 30]
```

- Job đang `running` không hủy được: Rust không có cách dừng an toàn một future đang chạy ở giữa, ngoài timeout.
- Không có REST API cho job. Xem bảng qua Adminer.

### Biến môi trường

| Biến | Mặc định |
|---|---|
| `JOBS_CONCURRENCY` | `4` |
| `JOBS_POLL_INTERVAL_MS` | `500` |
| `JOBS_DB_MAX_CONNECTIONS` | `JOBS_CONCURRENCY + 2` |
| `JOBS_RETENTION_DAYS` | `7` |

### Chưa làm ở bản đầu

- Nhiều hàng đợi (cột `queue` có sẵn).
- `LISTEN/NOTIFY` để nhận job ngay thay vì polling.
- Job chạy trong cùng transaction với câu đánh dấu `done` (đúng một lần thật sự cho job chỉ ghi DB). Thêm sau không cần đổi schema.
- Múi giờ cho cron.

## 9. Realtime (Centrifugo)

Crate `fw-realtime`. Các chi tiết của Centrifugo v6 bên dưới đã được đối chiếu với tài liệu chính thức (server API, authentication, channel token, channels, codes, configuration).

### Bật hoặc tắt

Realtime là **tùy chọn**. Không đặt `CENTRIFUGO_API_URL` thì tắt:
- Không có route `/v1/realtime/*` (404), không có trong OpenAPI.
- `ctx.realtime.publish(...)` và các hàm khác không làm gì; lúc khởi động log một dòng `realtime disabled`.
- Logout và ban không gọi Centrifugo.
- Job realtime còn sót trong hàng đợi (từ lúc còn bật) chạy xong mà không gửi gì, để không nằm `pending` mãi.

Có đặt `CENTRIFUGO_API_URL` thì mọi biến khác phải hợp lệ, không thì app dừng lúc khởi động.

### Kết nối

- `POST /v1/realtime/token` (cần đăng nhập): connection token sống `REALTIME_CONNECTION_TTL_SECS` (300 giây). Claim: `sub` = user id, `aud = "centrifugo"`, `iss` = tên app, `exp`, `iat`, và `channels = ["user:#<user_id>"]`.
- Ký HS256 bằng `CENTRIFUGO_TOKEN_SECRET` (ít nhất 32 ký tự, **phải khác** `JWT_SECRET`, trùng thì app dừng).
- Cấu hình Centrifugo bật kiểm tra `aud` và `iss`, nên token dành cho dịch vụ khác không dùng được ở đây (code cũ dùng `aud: "authenticated"`, trùng với token GoTrue).
- Client dùng SDK `centrifuge-js`, callback `getToken` tự xin token mới trước khi hết hạn (Centrifugo cho 25 giây ân hạn).

### Channel cá nhân

- Mọi user đã đăng nhập **tự động subscribe** channel `user:#<user_id>` khi kết nối, nhờ claim `channels` (server-side subscription). Frontend không phải gọi subscribe.
- Namespace `user` dành riêng cho framework, bật `allow_user_limited_channels` phòng khi client tự subscribe.
- `ctx.realtime.notify_user(&mut tx, user_id, event)`.

### Namespace và quyền subscribe

Module khai báo namespace bằng hai method:

```rust
// Không cần Ctx: dùng được cả khi sinh cấu hình Centrifugo mà không kết nối DB.
fn namespaces(&self) -> Vec<Namespace> {
    vec![Namespace::new("posts"), Namespace::new("chat").presence().history(50, Duration::from_secs(600))]
}

// Policy cần state của module.
fn channel_policies(&self, ctx: &Ctx) -> Vec<ChannelPolicy> {
    let db = ctx.db.clone();
    vec![
        ChannelPolicy::new("posts", move |principal, channel| {
            let db = db.clone();
            async move {
                let post_id: Uuid = channel.id().parse().map_err(|_| AppError::bad_request("bad id"))?;
                Ok(repo::can_read(&db, post_id, principal.user_id()).await?.into())   // bool → Decision
            }
        }),
        ChannelPolicy::permission("chat", perms::CHAT_READ),   // chỉ cần có permission
    ]
}
```

- `POST /v1/realtime/subscribe-token` `{ "channel": "posts:123" }`: framework tìm policy theo namespace, gọi policy, cho phép thì ký subscription token (`sub`, `channel`, `aud`, `iss`, `exp` = `REALTIME_SUBSCRIPTION_TTL_SECS`, 300 giây). Không cho phép, hoặc namespace không có policy: **403**. Tên channel sai định dạng: 400.
- Policy trả `Decision` (có `From<bool>`), để sau này thêm được `info`/`data` cho subscription mà không đổi API.
- **Mất quyền khi đang subscribe**: mỗi lần làm mới subscription token, policy được kiểm tra lại, nên user mất quyền bị ngắt trong tối đa thời hạn token. Cần ngắt ngay thì gọi `ctx.realtime.unsubscribe(user_id, &channel)`. Framework không tự ngắt khi RBAC đổi, vì không biết hết các subscription bị ảnh hưởng.
- Tên namespace: `[a-z][a-z0-9_]*`, ít nhất 2 ký tự, không trùng nhau, không được là `user`. Policy phải trỏ tới namespace đã khai báo. Sai thì app dừng lúc khởi động. Namespace không có policy thì client không subscribe được (chỉ server publish).
- Tên channel: `<namespace>:<id>`, id gồm `A-Z a-z 0-9 _ - .`, tổng tối đa 255 ký tự (giới hạn mặc định của Centrifugo).
- Không hỗ trợ người chưa đăng nhập ở bản đầu. Thêm sau bằng tùy chọn `Namespace::public()` mà không đổi API.

### Cấu hình Centrifugo sinh từ code

Namespace có ở cả code Rust lẫn cấu hình Centrifugo; lệch nhau thì publish lỗi `102 unknown channel`. Vì vậy cấu hình Centrifugo được **sinh từ code**:

```
app realtime config                   # biến môi trường cho Centrifugo, không có secret
app realtime config --format json     # config.json
app realtime config --include-secrets # thêm secret lấy từ biến môi trường hiện tại
```

- Kết quả gồm: `client.token.audience`/`issuer`, `client.allowed_origins` (lấy từ `CORS_ALLOWED_ORIGINS`), `channel.namespaces` (`user` + của mọi module, mỗi namespace có `publication_data_format: "json_object"` để Centrifugo từ chối dữ liệu không phải object JSON). Secret (`client.token.hmac_secret_key`, `http_api.key`) chỉ có khi thêm `--include-secrets`.
- Lệnh này không cần DB, Redis hay GoTrue.
- Option namespace có sẵn: `.presence()`, `.join_leave()` (kèm đẩy join/leave cho client), `.history(size, ttl)` (kèm `force_recovery`), và `.option("tên", json)` cho mọi option khác của Centrifugo.
- **Presence và history mặc định tắt** ở mọi namespace.

### Message

Mọi message có cùng envelope:

```json
{ "id": "0193...", "event": "posts.updated", "ts": "2026-12-06T03:00:00Z", "data": { "post_id": "..." } }
```

- `event`: tên loại event, `<module>.<việc>`. `data`: dữ liệu của module.
- `id`: UUID v7, dùng làm `idempotency_key` khi gửi tới Centrifugo (Centrifugo bỏ bản trùng trong 5 phút, theo từng channel).
- `ts`: thời điểm tạo event, theo `now()` của Postgres (với `publish_now` là đồng hồ của app).

### Publish

```rust
// Qua outbox: ghi trong transaction, job fw.realtime.publish gửi sau khi commit.
ctx.realtime.publish(&mut tx, &Channel::new("posts", post_id)?, Event::new("posts.updated", json!({ ... }))?).await?;
ctx.realtime.publish_many(&mut tx, &channels, event).await?;      // một job, API broadcast
ctx.realtime.notify_user(&mut tx, user_id, event).await?;         // channel user:#<user_id>

// Gửi ngay, không qua outbox, không đảm bảo: thông tin tạm thời như "đang gõ...".
ctx.realtime.publish_now(&channel, event).await?;                 // trả Result để nơi gọi tự quyết định
```

- **Không đảm bảo thứ tự**: event có thể đến sai thứ tự khi một event phải thử lại. Client coi event là **tín hiệu** có thay đổi và tải lại dữ liệu qua REST khi cần; dùng `ts` để bỏ event cũ hơn dữ liệu đang có.
- **Hạn sống**: event chưa gửi được sau `REALTIME_EVENT_TTL_SECS` (60 giây) kể từ lúc tạo thì bị bỏ, log `warn`. Tuổi event tính bằng đồng hồ Postgres.
- Job `fw.realtime.publish`: ưu tiên −5 (trước job thường), backoff 1s, 2s, 4s rồi 8s mỗi lần. **Số lượt tính theo `REALTIME_EVENT_TTL_SECS` lúc đẩy job**: đủ để tổng thời gian chờ, kể cả khi jitter rút ngắn mọi lần chờ 20%, vượt TTL (TTL 60 giây → 13 lượt). Nhờ vậy, khi Centrifugo lỗi tạm thời, event luôn được thử đủ TTL rồi bị bỏ bởi kiểm tra hạn sống, không chuyển `dead` sớm. Lỗi tạm thời của Centrifugo (mạng, 5xx, mã 100/111, `temporary`) thì thử lại; lỗi do dữ liệu (`102 unknown channel`, `107 bad request`) thì `dead`.
- Client **không** được publish trực tiếp lên Centrifugo (mặc định của Centrifugo, framework giữ nguyên). Mọi hành động đi qua REST API.

### Logout và ban

| | Logout | Ban |
|---|---|---|
| Gọi Centrifugo | `disconnect` mọi kết nối của user | `disconnect` mọi kết nối của user |
| Mã | 3011 (client kết nối lại) | 3503 (client không kết nối lại) |
| Kết quả | Thiết bị khác tự kết nối lại ngay; thiết bị vừa logout xin token mới bị 401 nên dừng | Không thiết bị nào kết nối lại |

- Gọi qua job `fw.realtime.disconnect` (ưu tiên −10, 10 lượt, backoff tối đa 8 giây), nên Centrifugo lỗi thì logout vẫn thành công.
- `fw-auth` chỉ phát sự kiện qua trait `AuthHooks` (`on_logout`, `on_ban`); `fw-realtime` cài trait này, crate `fw` nối hai bên. `fw-auth` không phụ thuộc `fw-realtime`.

### Client HTTP tới Centrifugo

- Một `reqwest::Client` dùng chung, timeout `CENTRIFUGO_API_TIMEOUT_SECS` (3 giây).
- Circuit breaker riêng (dùng lại `Breaker` của kernel), ngưỡng `CENTRIFUGO_BREAKER_FAILURES` (5) và `CENTRIFUGO_BREAKER_COOLDOWN_SECS` (5): Centrifugo sập thì `publish_now` lỗi ngay, job thử lại theo backoff.
- `/ready` **không** kiểm tra Centrifugo: realtime lỗi không nên khiến load balancer gỡ cả API. Lúc khởi động, gọi API `info`; lỗi thì log `warn`.

### Biến môi trường

| Biến | Mặc định |
|---|---|
| `CENTRIFUGO_API_URL` | không đặt = realtime tắt; ví dụ `http://centrifugo:8000` |
| `CENTRIFUGO_API_KEY` | bắt buộc khi bật |
| `CENTRIFUGO_TOKEN_SECRET` | bắt buộc khi bật, ≥ 32 ký tự, khác `JWT_SECRET` |
| `CENTRIFUGO_API_TIMEOUT_SECS` | `3` |
| `CENTRIFUGO_BREAKER_FAILURES` | `5` |
| `CENTRIFUGO_BREAKER_COOLDOWN_SECS` | `5` |
| `REALTIME_CONNECTION_TTL_SECS` | `300` |
| `REALTIME_SUBSCRIPTION_TTL_SECS` | `300` |
| `REALTIME_EVENT_TTL_SECS` | `60` |

## 9b. Push notification (Phase 9)

Crate `fw-push`. Chi tiết FCM đã đối chiếu tài liệu chính thức (HTTP v1 API, mã lỗi, giới hạn kích thước).

### Bật hoặc tắt

Tùy chọn như realtime: không đặt `PUSH_FCM_CREDENTIALS_FILE` thì tắt. Khi tắt: không có route `/v1/push/*` (404, không có trong OpenAPI), `ctx.push.send(...)` không làm gì, job push còn sót chạy xong mà không gửi. Có đặt thì file phải đọc được và hợp lệ, không thì app dừng lúc khởi động.

### Nhà cung cấp

- **Chỉ FCM** (HTTP v1: `POST https://fcm.googleapis.com/v1/projects/{project_id}/messages:send`). iOS cũng đi qua FCM: khóa APNs `.p8` được tải lên Firebase, Firebase chuyển tiếp tới Apple.
- Xác thực bằng **service account** (file JSON tải từ Firebase): app ký một JWT RS256 bằng khóa trong file, đổi lấy access token OAuth2 (sống 1 giờ) ở `token_uri` của file. Access token được cache và làm mới trước khi hết hạn 5 phút. `project_id` đọc từ file. `jsonwebtoken` (đã có, backend `rust_crypto`) ký RS256, không thêm thư viện.
- Trait `PushProvider` (`send(token, message)`), để sau này thêm APNs trực tiếp hoặc nhà cung cấp khác mà không đổi API của module.
- Client có timeout và circuit breaker riêng (dùng lại `Breaker` của kernel), như client Centrifugo.
- Bị loại: APNs trực tiếp (thêm loại bí mật thứ hai), push của Centrifugo PRO (trả phí), dịch vụ ngoài (OneSignal...).

### Thiết bị

Bảng `fw.push_devices`: `token` (khóa chính), `user_id`, `session_id`, `platform` (`android`, `ios`), `locale`, `app_version`, `created_at`, `last_seen_at`. Không có foreign key tới GoTrue (khác database).

- `PUT /v1/push/devices/{token}` `{platform, locale?, app_version?}`: tạo hoặc cập nhật (idempotent), cập nhật `last_seen_at` và `session_id`. App gọi mỗi lần mở và khi SDK đổi token. Token đã thuộc user khác (máy dùng chung): chuyển sang user hiện tại.
- `DELETE /v1/push/devices/{token}`: chỉ xóa được token của mình (token của người khác hoặc không có: vẫn 204, không lộ thông tin).
- `GET /v1/push/devices`: thiết bị của mình.
- Tối đa `PUSH_MAX_DEVICES_PER_USER` (20) thiết bị mỗi user; đăng ký thêm thì xóa thiết bị có `last_seen_at` cũ nhất.
- Thiết bị gắn với **phiên đăng nhập**: logout xóa thiết bị của phiên đó (`AuthHooks::on_logout`), ban xóa mọi thiết bị của user (`on_ban`), xóa tài khoản xóa qua `UserDataEraser`. Điện thoại đã logout không nhận thông báo của user cũ, kể cả khi app quên gọi `DELETE`.
- Cron `fw.push.cleanup` mỗi ngày xóa thiết bị không đăng ký lại sau `PUSH_DEVICE_STALE_DAYS` (60).

### Gửi

```rust
let msg = PushMessage::new("notes.edited", "Ghi chú đã được sửa", "Quản trị viên vừa sửa ghi chú của bạn")?
    .data("note_id", note.id.to_string());
ctx.push.send(&mut tx, owner_id, msg).await?;          // outbox: gửi sau khi commit
ctx.push.send_many(&mut tx, &user_ids, msg).await?;    // một job mỗi user
ctx.push.send_now(user_id, msg).await?;                // gửi ngay, không qua outbox
```

- **Luôn gửi**, không xét user có đang online qua realtime hay không: khi app đang mở, Android không tự hiện thông báo mà đưa vào code của app, iOS cũng để app quyết định. Hỏi presence của Centrifugo dễ sai (iOS giữ WebSocket vài giây sau khi vào nền) và tốn một lần gọi mỗi lần gửi.
- Message gồm `notification` (tiêu đề, nội dung do hệ điều hành hiển thị) và `data`: `id` (UUID v7), `event` (= category), `ts`, cộng các cặp của module. FCM chỉ nhận chuỗi trong `data`; framework kiểm tra lúc tạo message: tên khóa không trống, không bắt đầu bằng `google` hay `gcm`, không là `from`, `message_type`, `collapse_key`, và toàn bộ message không quá 4096 byte.
- `category` bắt buộc (`<module>.<việc>`): chưa dùng ở Phase 9, để sau này user tắt từng loại thông báo mà không đổi API gửi.
- Job `fw.push.send` (ưu tiên −5): một job cho mỗi (message, user). Job lưu danh sách token còn phải gửi; khi thử lại, chỉ gửi tới những thiết bị chưa gửi được. `collapse_key` (Android) và `apns-collapse-id` (iOS) bằng id của message, nên nếu có bản trùng thì máy chỉ giữ một thông báo.
- Hạn sống: `ttl` của FCM là `PUSH_TTL_SECS` (mặc định 86400, tối đa 2419200 = 4 tuần). Job chưa gửi xong sau thời gian đó thì bỏ, log `warn`.

| Lỗi của FCM | Xử lý |
|---|---|
| `UNREGISTERED` (404), `INVALID_ARGUMENT` do token | Xóa token, không gửi lại tới token đó |
| `INVALID_ARGUMENT` do message | Job `dead` (lỗi của code) |
| `UNAVAILABLE` (503), `INTERNAL` (500), lỗi mạng | Thử lại theo backoff; có `Retry-After` thì theo nó |
| `QUOTA_EXCEEDED` (429) | Thử lại sau ít nhất 60 giây |
| `SENDER_ID_MISMATCH`, `THIRD_PARTY_AUTH_ERROR` (khóa APNs trên Firebase sai), `PERMISSION_DENIED` | Log `error`, bỏ thiết bị đó trong lần gửi này, không xóa token |
| Không lấy được access token (401 từ FCM, file sai) | Thử lại; lỗi cấu hình thì log `error` |

### Chưa làm ở Phase 9

Đa ngôn ngữ (cột `locale` có sẵn), user tắt từng loại thông báo (đã có `category`), gửi theo topic hay cho mọi người (topic của FCM không kiểm tra quyền), web push, badge iOS, hẹn giờ theo múi giờ.

### Kiểm tra

`PUSH_FCM_ENDPOINT` và `PUSH_FCM_TOKEN_URL` đổi được, để test dùng FCM giả: unit test dùng `wiremock`, test e2e dùng một server FCM giả trong crate test (ghi lại push nhận được, trả `UNREGISTERED` cho token có tiền tố `unregistered-`). Gửi thật tới máy thật cần project Firebase (hướng dẫn: `template/docs/push.md`).

### Biến môi trường

| Biến | Mặc định |
|---|---|
| `PUSH_FCM_CREDENTIALS_FILE` | không đặt = push tắt; đường dẫn file service account JSON |
| `PUSH_FCM_ENDPOINT` | `https://fcm.googleapis.com` |
| `PUSH_FCM_TOKEN_URL` | `token_uri` trong file (thường `https://oauth2.googleapis.com/token`) |
| `PUSH_TIMEOUT_SECS` | `10` |
| `PUSH_BREAKER_FAILURES` | `5` |
| `PUSH_BREAKER_COOLDOWN_SECS` | `10` |
| `PUSH_TTL_SECS` | `86400` |
| `PUSH_MAX_DEVICES_PER_USER` | `20` |
| `PUSH_DEVICE_STALE_DAYS` | `60` |

## 10. File Storage (giữ chỗ)

Crate `fw-storage` chỉ có phần khung, chưa có implementation thật, biến môi trường, route hay bảng nào.

```rust
#[async_trait]
pub trait Storage: Send + Sync + 'static {
    async fn put(&self, key: &ObjectKey, data: Bytes, content_type: &str) -> Result<(), StorageError>;
    async fn get(&self, key: &ObjectKey) -> Result<Option<Object>, StorageError>; // None: không có
    async fn delete(&self, key: &ObjectKey) -> Result<(), StorageError>;          // key không có vẫn Ok
}
```

- `ObjectKey` kiểm tra lúc tạo: các đoạn ngăn bằng `/`, mỗi đoạn gồm `A-Z a-z 0-9 - _ .`, không có đoạn rỗng, `.` hoặc `..`, tối đa 1024 byte. Implementation lưu trên đĩa sau này không bị path traversal. Tên file của người dùng phải được module chuẩn hóa trước.
- Dữ liệu là `Bytes`, nằm trọn trong bộ nhớ, đủ cho file nhỏ. Upload theo stream sẽ là method mới có mặc định.
- Trait dùng được dạng `Arc<dyn Storage>`. Chưa có trong `Ctx`; thêm khi có implementation đầu tiên (S3, đĩa).
- `fw-testing` có `MemoryStorage` cho test.

## 11. Kiến trúc Business Module và template app

### Mỗi module là một crate

Lý do: khi app có nhiều module, crate giúp chỉ build lại phần bị sửa, và phụ thuộc giữa các module phải khai báo rõ trong `Cargo.toml`. Nhờ `workspace.dependencies`, mỗi `Cargo.toml` của module chỉ khoảng 10 dòng.

### Các tầng trong module

```
modules/notes/
├── Cargo.toml
├── migrations/
└── src/
    ├── lib.rs           # impl Module, chỉ export những gì module khác được dùng
    ├── domain/          # entity, luật nghiệp vụ, lỗi nghiệp vụ. KHÔNG dùng sqlx, axum
    ├── application/     # use case: kiểm tra quyền, transaction, đẩy job, publish
    ├── infrastructure/  # câu SQL, gọi dịch vụ bên ngoài
    ├── http/            # handler Axum, DTO request/response
    ├── perms.rs         # khai báo permission
    └── jobs.rs          # khai báo job (nếu có)
```

Chiều phụ thuộc chỉ đi một hướng:

```
http ──▶ application ──▶ domain
               │
               ▼
        infrastructure ──▶ domain
```

- `domain` không phụ thuộc gì, test được mà không cần DB hay HTTP.
- `application` là nơi duy nhất chứa luồng nghiệp vụ. Handler HTTP, CLI và job đều gọi vào cùng service.
- `http` chỉ nhận request, gọi service, chuyển kết quả thành response. Không có SQL, không có luật nghiệp vụ.

Ví dụ:

```rust
// http/routes.rs
async fn update(
    State(s): State<NotesState>,
    principal: Principal,
    Path(id): Path<Uuid>,
    ValidatedJson(body): ValidatedJson<UpdateNoteRequest>,
) -> Result<Json<NoteResponse>, AppError> {
    let note = s.service.update(&principal, id, body.into()).await?;
    Ok(Json(note.into()))
}

// application/service.rs
pub async fn update(&self, p: &Principal, id: Uuid, input: UpdateNote) -> Result<Note, NotesError> {
    let mut tx = self.db.begin().await?;
    let mut note = repository::lock(&mut tx, id).await?.ok_or(NotesError::NotFound)?;

    if !(p.has(perms::UPDATE_ANY) || (p.has(perms::UPDATE) && note.owner_id == p.user_id())) {
        return Err(NotesError::NotFound);
    }

    note.apply(input)?;
    repository::save(&mut tx, &note).await?;
    realtime::publish(&mut tx, format!("notes:{id}"), json!({ "event": "updated" })).await?;
    tx.commit().await?;
    Ok(note)
}
```

### Không dùng trait cho repository ở mặc định

Đây là chỗ cố ý khác Clean Architecture theo sách.

1. Job và realtime được ghi trong cùng transaction Postgres với dữ liệu. Repository dạng trait độc lập với DB không chia sẻ được transaction đó nếu không viết thêm lớp Unit of Work, vốn phức tạp trong Rust.
2. Repository giả không bắt được lỗi SQL (sai WHERE, thiếu `FOR UPDATE`). Test bằng DB thật với `#[sqlx::test]` đáng tin hơn.

Quy ước:
- Hàm repository nhận `&mut PgConnection`, dùng được với cả connection thường và transaction.
- **Chỉ dùng trait cho dịch vụ bên ngoài** (email, thanh toán, GoTrue, Centrifugo), là những thứ cần mock và có thể đổi nhà cung cấp.
- Module nào thật sự cần đổi DB thì tự thêm trait.

### Phụ thuộc của module

Module nhận `Ctx` từ framework, tự tạo state riêng:

```rust
impl Module for NotesModule {
    fn name(&self) -> &'static str { "notes" }

    fn routes(&self, ctx: &Ctx) -> Router {
        let state = NotesState { service: NoteService::new(ctx.db.clone()) };
        http::routes::router().with_state(state)
    }
}
```

### Quy tắc giữa các module

- Mỗi module sở hữu bảng của mình. Module khác không được ghi vào bảng đó.
- Cần dữ liệu của module khác thì gọi service public của module đó, khai báo phụ thuộc trong `Cargo.toml`.
- Cần phản ứng với thay đổi của module khác mà không phụ thuộc trực tiếp thì dùng job.
- Không có phụ thuộc vòng (Cargo tự báo lỗi).

### Template app

```
my-app/
├── Cargo.toml          # workspace, khai báo phiên bản framework một lần
├── .env.example        # một file duy nhất
├── docker-compose.yml
├── docker/
├── app/                # binary crate: main.rs đăng ký các module
│   └── src/main.rs
├── modules/
│   └── notes/          # module mẫu
└── docs/
```

- Framework và template nằm chung một repo, template ở thư mục `template/`. Dev tạo dự án bằng [cargo-generate](https://github.com/cargo-generate/cargo-generate):
  ```
  cargo install cargo-generate      # một lần
  cargo generate --git https://github.com/tungnguyencg62/rust-backend-framework template --name shop-api
  ```
- cargo-generate chỉ thay placeholder (`{{project-name}}`, `{{crate_name}}`) trong các file liệt kê ở `include` của `template/cargo-generate.toml`. Các file khác được chép nguyên, nên code Rust có `{{` trong `format!` không bị hỏng.
- Template trỏ tới framework qua git kèm tag phiên bản (`tag = "v0.2.0"`). Nâng cấp framework thì đổi tag.
- `scripts/check-template.sh` (ở repo framework) sinh dự án ra thư mục tạm, đổi dependency `fw` sang đường dẫn local, rồi chạy `cargo clippy` và `cargo test`. Template vì vậy luôn biên dịch được với framework hiện tại, kể cả trước khi có tag.
- **Module mẫu `notes`**: CRUD, kiểm tra quyền sở hữu, validation, cả hai kiểu pagination, một job và một lần publish realtime. Mục đích là minh họa cách dùng mọi tính năng, không phải module nghiệp vụ trọng tâm.

## 12. Testing

- `#[sqlx::test]` cho test có DB, mỗi test có database tạm riêng. Repository được test bằng DB thật, không mock.
- Tầng `domain` test thuần, không cần DB.
- Mock qua trait cho dịch vụ bên ngoài: Redis (`RevocationStore`), Centrifugo, GoTrue.
- Crate `testing` cung cấp `MemoryStorage`; sau này thêm hàm tạo JWT giả, tạo `Principal` với permission tùy ý.

### Test tích hợp (end-to-end)

Kiểm tra framework qua HTTP và WebSocket thật, với Postgres, GoTrue, Redis và Centrifugo thật, giống các bảng kiểm tra thủ công của từng Phase.

- Crate riêng `tests/e2e` (`fw-e2e`, không phát hành), là member của workspace. Dùng `reqwest` và `tokio-tungstenite` (client WebSocket theo giao thức JSON của Centrifugo).
- Đối tượng test: example `minimal` (`crates/fw/examples/minimal`), vì nó dùng mọi tính năng của framework. Template được kiểm tra riêng bằng `scripts/check-template.sh`.
- `scripts/e2e.sh` làm mọi bước: dựng hạ tầng bằng `scripts/dev-stack.sh` (compose của template, project và thư mục riêng `target/e2e-stack`), tạo admin, chạy example, chạy test, dừng app và xóa container (giữ lại bằng `--keep`).
- Test đọc địa chỉ từ biến `E2E_*`. Không có `E2E_API_URL` thì test bỏ qua và in một dòng, nên `cargo test --workspace` vẫn chạy được mà không cần Docker. `scripts/e2e.sh` đặt `E2E_REQUIRED=1`: thiếu biến thì test lỗi, không bỏ qua âm thầm.
- Mỗi test tự đăng ký user riêng (email ngẫu nhiên), nên các test chạy song song và không phụ thuộc thứ tự.
- Không dùng testcontainers: phải dựng Postgres kèm init script, GoTrue, Redis, Centrifugo từ code Rust, phức tạp và chậm hơn nhiều.
- Chưa có `#[sqlx::test]` cho tầng SQL; thêm khi cần.

## 13. Docker Compose

### Production (Phase 10)

Kế hoạch chi tiết: `docs/Phase_10_plan.md`. Tóm tắt các quyết định:

```
App mobile ──https/wss──▶ Cloudflare ──Tunnel──▶ cloudflared ──http──▶ Caddy :80 ──▶ app :3000 /v1, /health, /ready
                                                                              ├──▶ GoTrue :9999   /auth/v1/* (bỏ tiền tố)
                                                                              └──▶ Centrifugo :8000 /connection/websocket
```

- **Một domain** (`API_DOMAIN`, ví dụ `api.example.com`), **Cloudflare Tunnel**: service `cloudflared` gọi ra Cloudflare, server không mở cổng nào ra internet, không cần chứng chỉ trên server. Caddy chỉ bind `127.0.0.1:8080` để thử trên chính server (qua SSH).
- **Caddy** (`deploy/Caddyfile`): định tuyến như trên; chặn `/auth/v1/admin*`; không mở `/api` của Centrifugo, `/docs` (app tắt ở production), Adminer. IP thật: `trusted_proxies private_ranges` + `client_ip_headers CF-Connecting-IP`, rồi ghi `X-Forwarded-For` = IP đó cho app và GoTrue. App `TRUSTED_PROXY_HOPS=1`; GoTrue `GOTRUE_RATE_LIMIT_HEADER=X-Forwarded-For` (không đặt thì GoTrue không giới hạn theo IP). Lỗi của Caddy khi app hoặc GoTrue không trả lời (502, 503, 504) được trả dạng JSON của framework (`service_unavailable`).
- **Image của app** (`Dockerfile`): build `rust:1.99-trixie`, chạy `gcr.io/distroless/cc-debian13:nonroot` (cùng Debian, có glibc và chứng chỉ CA, user không phải root, không có shell). Cache của BuildKit cho registry, git và `target`. Migration nằm trong binary. Healthcheck bằng lệnh mới `app healthcheck` (gọi `/ready` của chính nó; image không có `curl`).
- **`deploy/docker-compose.yml`** (production), **`deploy/.env`** riêng (tạo bằng `bash scripts/init-env.sh deploy/.env`), không lẫn với `.env` khi dev. Không có Adminer, Mailpit. Postgres, Redis, GoTrue, Centrifugo không có `ports:`. Build ngay trên server (`up -d --build`); build ở nơi khác rồi đẩy lên registry được ghi trong tài liệu.
- Email: **bắt buộc** SMTP thật, `AUTOCONFIRM=false`, giới hạn gửi email mặc định của GoTrue. Push: file service account đặt ở `secrets/` trên server, mount chỉ-đọc vào `/run/secrets` của container app; file phải đọc được bởi uid `65532` (user `nonroot` của image).
- Sao lưu: `deploy/backup.sh` (`pg_dump` database `app` và `postgres` của GoTrue, giữ 14 bản), chạy bằng cron.
- Kiểm tra: `scripts/check-deploy.sh` (repo framework) sinh dự án, build image, chạy stack production trên máy (thay Cloudflare bằng header `CF-Connecting-IP` giả lập), kiểm tra định tuyến, chặn, IP thật, rate limit theo user, JSON khi app tắt, tắt êm, CLI qua `docker compose run`, push với FCM giả.

### Dev

File `docker-compose.yml` nằm trong template (dự án sinh ra có sẵn). Các service: PostgreSQL, GoTrue, Redis, Centrifugo, Adminer. App **không** chạy trong compose: khi dev, app chạy trên máy bằng `cargo run`. Mọi port chỉ bind `127.0.0.1`.

**Một file `.env` duy nhất** cho cả compose và app:

| File | Commit | Nội dung |
|---|---|---|
| `.env.example` | Có | Mọi biến, secret để trống. Đóng vai trò tài liệu |
| `.env` | Không | Giá trị thật, do `scripts/init-env.sh` tạo |

- `scripts/init-env.sh` chép `.env.example` thành `.env`, điền mọi secret bằng `openssl rand -hex 32` và ghép `DATABASE_URL`, `REDIS_URL` từ mật khẩu vừa sinh. `.env` đã có thì không ghi đè.
- Compose lấy secret từ `.env` và truyền cho từng container (`GOTRUE_JWT_SECRET: ${JWT_SECRET}`), nên các giá trị phải trùng nhau (JWT secret, mật khẩu DB, secret Centrifugo) chỉ khai báo một lần. Thiếu biến thì compose dừng và báo tên biến.
- Cấu hình namespace của Centrifugo nằm trong `docker/centrifugo/centrifugo.env`, sinh bằng `cargo run -- realtime config > docker/centrifugo/centrifugo.env`. File này không có secret nên được commit; chạy lại lệnh khi thêm namespace. Secret của Centrifugo lấy từ `.env`.
- Sửa so với compose cũ: healthcheck Postgres dùng TCP (`pg_isready -h 127.0.0.1`), vì lúc init Postgres chỉ nghe qua socket và báo healthy quá sớm; GoTrue đặt `GOTRUE_JWT_DEFAULT_GROUP_NAME=authenticated`, vì không có thì claim `role` rỗng.
- Ở production không dùng file `.env`; đặt biến môi trường trên nền tảng deploy.

## 14. Lỗi trong code cũ cần sửa khi chuyển sang framework

- `outbox_worker::run` không được `tokio::spawn` trong `main.rs`, nên event không bao giờ được publish.
- Outbox worker giữ transaction trong lúc gọi HTTP sang Centrifugo.
- Outbox JOIN cứng vào bảng `orders`.
- URL GoTrue `http://127.0.0.1:9999` bị hardcode trong `logout.rs` và `admin.rs`. URL này sai khi app chạy trong container.
- `reqwest::Client::new()` được tạo lại ở mỗi request logout và ban.
- `AppError` log mọi lỗi ở mức `error`, kể cả 401/404.
- Pool DB cố định 5 connection. Migration không chạy lúc khởi động.
- `huong_dan.txt` sinh biến `CENTRIFUGO_HMAC_SECRET` trong khi template dùng `CENTRIFUGO_CLIENT_TOKEN_SECRET`, nên secret trong `config.json` bị rỗng.
- `allowed_origins: ["*"]` trong config Centrifugo.
- Có hai file `.env.example` (ở thư mục gốc cho docker-compose, ở `api/` cho app) với các biến trùng nhau như `JWT_SECRET`, dễ lệch giá trị. Framework gộp về một file.

## 15. Lộ trình

| Phase | Nội dung |
|---|---|
| 0 | Dựng workspace, chuyển `order-api` sang `examples/` |
| 1 | Kernel: config, error, logging + request-id, DB pool, migration gộp, health/ready, shutdown, `AppBuilder`, trait `Module`, CLI, khung OpenAPI |
| 2 | Auth: `GoTrueClient`, verify JWT, `AuthUser`, logout, ban, revocation |
| 3 | RBAC: bảng `fw.*`, `Principal`, đồng bộ permission, cache Redis, `create-admin`, `grant-role` |
| 4 | HTTP utilities: `ValidatedJson`, pagination, CORS, rate limit |
| 4.5 | Redis: `RedisGuard` (timeout chung + circuit breaker), key/script theo quy tắc Cluster, bỏ Lua ở RBAC; rate limit Sliding Window + Token Bucket (GCRA) |
| 5 | Jobs: queue, retry, dead, cron, worker, CLI `jobs` |
| 6 | Realtime: outbox, subscription token, channel policy, config Centrifugo |
| 7 | Storage giữ chỗ, số lượt publish theo TTL, template app + module mẫu `notes`, docker-compose + một `.env`, test end-to-end, tài liệu. Phát hành `v0.1.0` |
| 8 | Xác thực cho production: xác nhận email (mã OTP và link, mẫu tiếng Việt, Mailpit khi dev), quên mật khẩu, Google và Apple (native và chuyển hướng), mật khẩu tối thiểu 8 ký tự, xóa tài khoản `DELETE /v1/auth/me` + `UserDataEraser` cho module |
| 9 | Push notification qua FCM (Android và iOS): thiết bị gắn với phiên đăng nhập, gửi qua outbox, xử lý lỗi của FCM, dọn token cũ, FCM giả cho test |
| 10 | Deploy: rate limit theo user, lệnh `healthcheck`, Dockerfile, compose production với Caddy và Cloudflare Tunnel, sao lưu, tài liệu deploy, `check-deploy.sh` (kế hoạch: `docs/Phase_10_plan.md`). Phát hành `v0.2.0` |

Phase 0–10 đã xong (`v0.1.0` sau Phase 7, `v0.2.0` sau Phase 10); nhật ký từng phase nằm trong `docs/Phase_N.md`.
