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

Framework là các library crate trong một Cargo workspace. Template app là một app mỏng dùng các crate đó. Sửa lỗi framework thì các dự án chỉ cần `cargo update`, không phải vá tay từng bản copy.

```
crates/
  kernel/    # config, error, logging, db, migration, AppBuilder, trait Module, shutdown, CLI
  auth/      # GoTrueClient, verify JWT, AuthUser, session, revocation
  rbac/      # roles, permissions, Principal
  http/      # middleware request-id, CORS, rate limit, ValidatedJson, pagination
  jobs/      # job queue trên Postgres, retry, cron, worker
  realtime/  # Centrifugo client, publish qua outbox, cấp token
  storage/   # trait Storage (giữ chỗ)
  testing/   # test helpers, mock store, JWT giả
template/    # template app cho cargo-generate (xem mục 11)
docker/      # docker-compose, init script, cấu hình Centrifugo
examples/    # code order-api hiện tại, chỉ để tham khảo
```

### Trait Module

Mọi Business Module đăng ký với framework qua một trait. Module nhận `Ctx` (db, jobs, realtime, rbac, config...), tự tạo state riêng và trả về `Router` đã gắn state. Không có một `AppState` chung chứa mọi thứ.

```rust
trait Module {
    fn name(&self) -> &'static str;
    fn routes(&self, ctx: &Ctx) -> Router;
    fn migrations(&self) -> Option<Migrator> { None }
    fn permissions(&self) -> &'static [Permission] { &[] }
    fn jobs(&self) -> Vec<JobHandler> { vec![] }
    fn schedules(&self) -> Vec<Schedule> { vec![] }
    fn channel_policies(&self) -> Vec<ChannelPolicy> { vec![] }
}
```

`main.rs` của app:

```rust
App::builder()
    .module(PostsModule)
    .module(CommentsModule)
    .run()
    .await
```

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
- `AppBuilder` gom tất cả thành **một chuỗi migration duy nhất**, sắp theo version, chạy lúc khởi động. Lý do: sqlx ghi lịch sử vào một bảng `_sqlx_migrations`. Nếu chạy hai migrator riêng vào cùng bảng thì sqlx báo lỗi khi gặp migration do bên kia đã chạy. **[CẦN XÁC MINH]** API gộp migration của sqlx 0.9.

## 4. Kernel

- **Config**: đọc từ biến môi trường và `.env`. Mỗi crate có struct config riêng, validate một lần lúc khởi động, thiếu biến thì dừng ngay. Secret bị ẩn khi in `Debug` (giữ cách làm hiện tại).
- **Error**: xem mục 7.
- **Logging**: `tracing`. Log dạng dễ đọc khi dev, JSON khi production. Middleware `request-id` gắn id vào mọi dòng log của một request và trả về trong header response.
- **DB pool**: số connection lấy từ config, không cố định.
- **Health**: `/health` (process còn sống), `/ready` (DB và Redis sẵn sàng).
- **Graceful shutdown**: Ctrl+C và SIGTERM. Dừng nhận request, chờ request và job đang chạy xong trong thời gian cấu hình được.
- **OpenAPI**: cargo feature tùy chọn `openapi`, dùng `utoipa`. Kernel ghép docs của các module và phục vụ Swagger UI ở `/docs`. Module nào muốn thì annotate handler. Template bật sẵn feature này.

### CLI

Một binary duy nhất. Không có subcommand thì là `serve`.

```
app serve                 # API + worker (mặc định)
app serve --no-jobs       # chỉ API
app worker                # chỉ worker
app migrate               # chạy migration rồi thoát
app create-admin --email <email> --password <password>
app grant-role --user-id <uuid> --role <role>
app jobs list --dead
app jobs retry <job_id>
```

## 5. Authentication và Session

- GoTrue lo đăng ký, đăng nhập, cấp JWT. JWT ký **HS256** bằng shared secret `JWT_SECRET`, sống 300 giây (`GOTRUE_JWT_EXP`).
- `GoTrueClient` dùng chung một `reqwest::Client`, URL lấy từ config.
- Extractor `AuthUser`: đọc header `Authorization: Bearer`, verify JWT, kiểm tra revocation trong Redis.
- **Revocation** (Redis):
  - Logout: thu hồi `session_id`, TTL bằng thời gian sống còn lại của token.
  - Ban: thu hồi `user_id`, TTL bằng thời gian sống tối đa của token, đồng thời ban trong GoTrue.
  - Cả hai đều ngắt kết nối Centrifugo của user.
  - Khi Redis lỗi hoặc quá thời gian chờ: hành vi **cấu hình được**, mặc định fail-open (cho qua), vì token chỉ sống 5 phút.

## 6. Authorization (RBAC)

### Khái niệm

```
Permission  "posts:update"           ← một hành động, do code khai báo
Role        "editor"                 ← nhóm permission, do admin tạo lúc vận hành
RolePerm    editor → posts:update    ← admin gán permission cho role
UserRole    user An → editor         ← admin gán role cho user
```

Code chỉ biết tới permission. Role là dữ liệu, admin thêm role mới không cần deploy lại.

### Bảng

```sql
fw.roles            (id, name UNIQUE, description, is_superuser, is_system)
fw.permissions      (code PK, description, module)
fw.role_permissions (role_id, permission_code)
fw.user_roles       (user_id UUID, role_id)   -- user_id từ GoTrue, không có FK
```

### Quy ước

- Permission có dạng `tài_nguyên:hành_động`. Permission của framework có prefix `fw.` (ví dụ `fw.users:ban`, `fw.roles:manage`).
- Module khai báo permission trong code. Lúc khởi động, framework ghi chúng vào `fw.permissions`.
- Permission bị xóa khỏi code **không** tự bị xóa khỏi DB, chỉ log cảnh báo (bản cũ có thể vẫn đang chạy khi deploy cuốn chiếu).
- Role hệ thống:
  - `admin`: `is_superuser`, luôn qua mọi kiểm tra.
  - `member`: mọi user đã đăng nhập tự có, không cần row trong `fw.user_roles`.
- Quyền của user được cache trong Redis với TTL ngắn, xóa cache khi đổi role.
- Admin đầu tiên tạo bằng `app create-admin`: ký token `service_role`, gọi `POST /admin/users` của GoTrue, rồi ghi `fw.user_roles`.

### Kiểm tra trong handler

Framework lo quyền theo **loại hành động**. Kiểm tra **quyền sở hữu** bản ghi do module tự làm.

```rust
pub const UPDATE:     Permission = Permission::new("posts:update",     "Sửa bài viết của chính mình");
pub const UPDATE_ANY: Permission = Permission::new("posts:update_any", "Sửa bài viết của bất kỳ ai");

async fn update_post(principal: Principal, /* ... */) -> Result<_, AppError> {
    let post = /* ... */;
    let allowed = principal.has(perms::UPDATE_ANY)
        || (principal.has(perms::UPDATE) && post.author_id == principal.user_id());
    if !allowed {
        return Err(AppError::forbidden("không có quyền sửa bài viết này"));
    }
    // ...
}

// Trường hợp đơn giản:
principal.require(perms::CREATE)?;
```

Kiểu marker type `RequireRole<Merchant>` của dự án cũ được thay bằng `Principal`, vì kiểu marker không kết hợp được với kiểm tra sở hữu.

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
| 404 | `not_found` | Không tìm thấy |
| 409 | `conflict` | Xung đột dữ liệu |
| 422 | `validation_failed` | Validate thất bại |
| 429 | `rate_limited` | Vượt rate limit |
| 500 | `internal_error` | Lỗi server |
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

Extractor mặc định của Axum (`Json`, `Path`, `Query`) trả lỗi dạng text thuần, route không tồn tại trả 404 body rỗng. Framework cung cấp `Json`, `Path`, `Query` riêng và fallback route để **mọi** lỗi theo format trên. Dev import từ `fw_http` thay vì `axum`.

### Quy ước

- Tài nguyên thuộc người khác: trả **404**, không trả 403, để không lộ việc bản ghi tồn tại.
- Response thành công **không bọc** trong `{ "data": ... }`. `200` trả object, `201` khi tạo mới, `204` không có body.
- Field JSON dạng `snake_case`. Thời gian theo RFC 3339, UTC.
- Mọi API có prefix `/v1`.
- ID của bảng mới dùng **UUID v7** (`DEFAULT uuidv7()`, có sẵn trong Postgres 18): tăng dần theo thời gian, index ít phân mảnh.

### Pagination

Có cả hai kiểu:

```
Cursor:  GET /v1/posts?limit=20&cursor=eyJ...
         → { "items": [...], "next_cursor": "eyJ..." }        // null khi hết

Offset:  GET /v1/posts?page=2&per_page=20
         → { "items": [...], "page": 2, "per_page": 20, "total": 153 }
```

- Cursor: nhanh, ổn định khi dữ liệu thay đổi. Dùng cho feed, lịch sử.
- Offset: có số trang và tổng số. Dùng cho bảng quản trị. Chậm khi offset lớn.

### HTTP utilities khác

- `ValidatedJson<T>`: deserialize và validate bằng crate `validator`, lỗi trả 422.
- CORS, rate limit: cấu hình qua config.

## 8. Background Jobs

### Nguyên tắc

- Queue nằm trên Postgres, bảng `fw.jobs`. Không thêm phụ thuộc mới.
- Job được ghi **trong cùng transaction** với dữ liệu nghiệp vụ: dữ liệu commit thì job tồn tại, rollback thì job mất.
- Đảm bảo **chạy ít nhất một lần**. Có thể chạy hai lần trong trường hợp hiếm, nên **job phải idempotent**.

### Bảng

```sql
fw.jobs (
  id, queue, name, payload JSONB,
  status,          -- pending | running | done | failed | dead
  attempts, max_attempts,
  run_at,          -- thời điểm sớm nhất được chạy
  locked_until,    -- hạn worker giữ job
  last_error, unique_key, created_at, finished_at
)
```

Cột `queue` có sẵn nhưng bản đầu chỉ dùng một hàng đợi `default`. Thêm nhiều hàng đợi sau này không cần migrate.

### Vòng đời

```
pending ──worker nhận──▶ running ──thành công──▶ done
   ▲                        │
   └── lỗi, còn lượt thử ───┤ (run_at = now + backoff)
                            └── lỗi, hết lượt ──▶ dead
```

### Worker

1. **Nhận job**: `UPDATE ... WHERE id IN (SELECT ... FOR UPDATE SKIP LOCKED)`, đặt `running` và `locked_until`, **commit ngay**.
2. **Chạy job** khi không giữ transaction hay lock nào.
3. **Ghi kết quả** bằng một câu UPDATE ngắn.

- Worker chết giữa chừng thì `locked_until` hết hạn và worker khác nhận lại job.
- Phát hiện job mới bằng polling 500ms (cấu hình được). `LISTEN/NOTIFY` để dành cho sau.
- Số job chạy song song: `JOBS_CONCURRENCY`, mặc định 4.
- Graceful shutdown: ngừng nhận job mới, chờ job đang chạy trong thời gian cấu hình được.
- Job `done` bị xóa sau 7 ngày (cấu hình được). Job `dead` được giữ lại.
- Xử lý job `dead`: chỉ bằng CLI, xem bảng qua Adminer. Không có REST API.

### API cho dev

```rust
#[derive(Serialize, Deserialize)]
pub struct SendWelcomeEmail { pub user_id: Uuid }

#[async_trait]
impl Job for SendWelcomeEmail {
    const NAME: &'static str = "users.send_welcome_email";
    async fn run(&self, ctx: &JobContext) -> Result<(), JobError> { /* ... */ }
}

// Đẩy job trong transaction
jobs::enqueue(&mut tx, SendWelcomeEmail { user_id }).await?;

// Có tùy chọn
jobs::enqueue_with(&mut tx, job, EnqueueOptions {
    run_at: Some(later),
    max_attempts: 5,
    unique_key: Some(format!("welcome:{user_id}")),
    ..Default::default()
}).await?;
```

`JobError` có hai loại để worker biết có nên thử lại:

```rust
pub enum JobError {
    Retryable(BoxError),  // lỗi mạng, timeout → thử lại theo backoff
    Permanent(BoxError),  // dữ liệu sai, không thể thành công → chuyển thẳng sang dead
}
```

### Job định kỳ (cron)

```rust
fn schedules(&self) -> Vec<Schedule> {
    vec![Schedule::cron("0 3 * * *", CleanupJob)]
}
```

Khi chạy nhiều instance, mỗi mốc thời gian chỉ tạo một job nhờ `unique_key` theo mốc đó.

## 9. Realtime (Centrifugo)

### Kết nối

- `POST /v1/realtime/token`: connection token, `sub = user_id`, sống 60 giây, ký bằng secret riêng (không dùng `JWT_SECRET`).
- Client dùng SDK `centrifuge-js`, callback `getToken` tự xin lại token khi hết hạn.
- Logout và ban ngắt kết nối của user.

### Quyền subscribe

Hỗ trợ hai cách, **không dùng subscribe proxy**:

1. **User-limited channel** `ns:xxx#<user_id>`: Centrifugo tự kiểm tra, dùng cho thông báo cá nhân.
2. **Subscription token**: `POST /v1/realtime/subscribe-token` với body `{ "channel": "posts:123" }`. Framework tìm policy theo namespace, gọi policy, cho phép thì ký token, không thì trả 403. Namespace không có policy thì **mặc định từ chối**.

```rust
fn channel_policies(&self) -> Vec<ChannelPolicy> {
    vec![ChannelPolicy::new("posts", |ctx, principal, channel| async move {
        let post_id: Uuid = channel.id()?;
        let post = repo::find(&ctx.db, post_id).await?;
        Ok(post.is_some_and(|p| p.is_public || p.author_id == principal.user_id()))
    })]
}
```

### Publish

```rust
// Qua outbox, đảm bảo gửi: event gắn với thay đổi dữ liệu.
realtime::publish(&mut tx, "posts:123", json!({ /* ... */ })).await?;

// Gửi ngay, không đảm bảo: thông tin tạm thời như "đang gõ...".
state.realtime.publish_now("posts:123", json!({ /* ... */ })).await?;

// Thông báo cá nhân, channel "user:#<user_id>".
realtime::notify_user(&mut tx, user_id, json!({ /* ... */ })).await?;
```

- Outbox là job có sẵn `fw.realtime.publish`, payload `{ channel, data }`. Không còn JOIN vào bảng nghiệp vụ.
- Client **không** được publish trực tiếp lên Centrifugo. Mọi hành động đi qua REST API.

### Cấu hình Centrifugo

- Namespace khai báo trong config Centrifugo. Template có sẵn namespace `user`. Tài liệu hướng dẫn thêm namespace khi tạo module.
- **Presence và history mặc định tắt** ở mọi namespace. App nào cần thì bật cho namespace của mình (`presence`, `history_size`, `history_ttl`).
- `allowed_origins` lấy từ biến môi trường, mặc định chỉ `localhost` khi dev.
- Bỏ bước `envsubst` thủ công, truyền cấu hình qua biến môi trường của Centrifugo v6. **[CẦN XÁC MINH]** tên biến chính xác.
- Log cảnh báo nếu module đăng ký policy cho namespace mà Centrifugo không có. **[CẦN XÁC MINH]** Centrifugo có API cho việc này không.

## 10. File Storage (giữ chỗ)

Crate `storage` chỉ có trait `Storage` và ghi chú TODO. Chưa có implementation, endpoint hay bảng nào.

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

- Framework và template nằm chung một repo. Dev tạo dự án bằng `cargo generate`.
- Template trỏ tới framework qua git kèm tag phiên bản (`tag = "v0.1.0"`). Nâng cấp framework thì đổi tag.
- **Module mẫu `notes`**: CRUD, kiểm tra quyền sở hữu, validation, cả hai kiểu pagination, một job và một lần publish realtime. Mục đích là minh họa cách dùng mọi tính năng, không phải module nghiệp vụ trọng tâm.

## 12. Testing

- `#[sqlx::test]` cho test có DB, mỗi test có database tạm riêng. Repository được test bằng DB thật, không mock.
- Tầng `domain` test thuần, không cần DB.
- Mock qua trait cho dịch vụ bên ngoài: Redis (`RevocationStore`), Centrifugo, GoTrue.
- Crate `testing` cung cấp hàm tạo JWT giả, tạo `Principal` với permission tùy ý.
- Test tích hợp chạy với docker-compose.

## 13. Docker Compose

Các service: Axum app, PostgreSQL, GoTrue, Redis, Centrifugo, Adminer. Mọi port chỉ bind `127.0.0.1`. Secret nằm trong `.env`, không commit.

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
| 5 | Jobs: queue, retry, dead, cron, worker, CLI `jobs` |
| 6 | Realtime: outbox, subscription token, channel policy, config Centrifugo |
| 7 | Storage giữ chỗ, template app + module mẫu `notes`, tài liệu, test tích hợp |
