# Module trong dự án: cách hoạt động, sửa và thêm module

Tài liệu này dùng module mẫu `notes` của template (`template/modules/notes/`, trong dự án sinh ra là `modules/notes/`) để giải thích: file nào là đầu vào, các file dùng nhau ra sao, một request hay một job chạy qua những file nào, và phải sửa ở đâu khi thay đổi module hoặc thêm module mới.

Đọc kèm: `docs/fw.md` (framework gọi module lúc nào), `docs/design.md` mục 11 (lý do chia tầng).

## 1. Bức tranh chung

```
shop-api/
├── Cargo.toml              # workspace: phiên bản fw, danh sách module (notes = { path = ... })
├── app/
│   ├── Cargo.toml          # app dùng fw và các module
│   └── src/main.rs         # ① đầu vào của chương trình: đăng ký module
└── modules/notes/
    ├── Cargo.toml          # crate notes, chỉ phụ thuộc fw và vài thư viện
    ├── migrations/         # SQL tạo bảng notes
    └── src/
        ├── lib.rs          # ② đầu vào của module: impl Module
        ├── perms.rs        #    permission
        ├── jobs.rs         #    khai báo job
        ├── http.rs         #    route, handler, request/response, OpenAPI
        ├── application.rs  #    NoteService: luồng nghiệp vụ
        ├── domain.rs       #    Note và luật nghiệp vụ
        └── infrastructure.rs  # câu SQL
```

Có hai đầu vào:

1. **`app/src/main.rs`** là đầu vào của chương trình. Nó chỉ liệt kê module rồi giao cho framework:
   ```rust
   App::builder()
       .name(env!("CARGO_PKG_NAME"))
       .version(env!("CARGO_PKG_VERSION"))
       .module(notes::NotesModule)    // NotesModule lấy từ modules/notes/src/lib.rs
       .run()
       .await
   ```
2. **`modules/notes/src/lib.rs`** là đầu vào của module. Framework không biết gì về các file khác; nó chỉ gọi các method của `impl Module for NotesModule`. Từ đó `lib.rs` chỉ đường tới route, job, permission...

### `mod` và `use` trong Rust

- `mod http;` trong `lib.rs` nghĩa là "file `http.rs` là một phần của crate này". **File không có `mod` thì không được biên dịch**, dù nằm trong `src/`.
- `use crate::domain::Note;` trong một file nghĩa là "dùng `Note` của file `domain.rs`". `crate::` là gốc của crate, tức `lib.rs`.
- `pub use application::NoteService;` trong `lib.rs` cho **crate khác** (app, module khác) dùng được `notes::NoteService`. Những gì không được `pub use` là chuyện nội bộ của module.

Trong `notes`, các file được khai báo private (`mod`, không phải `pub mod`). Bên ngoài chỉ thấy `NotesModule`, `NoteService` và `Note`.

## 2. File nào dùng file nào

```mermaid
flowchart TD
    main["app/src/main.rs"] -->|".module(NotesModule)"| lib
    lib["lib.rs<br/>impl Module"] -->|"routes() → http::router"| http
    lib -->|"openapi() → http::openapi"| http
    lib -->|"jobs() → CountWords"| jobs
    lib -->|"permissions() → perms::ALL"| perms
    lib -->|"service(ctx) → NoteService::new<br/>channel_policies() → can_read"| app
    http["http.rs<br/>handler"] -->|"gọi NoteService"| app
    http -->|"Changes, Note → NoteResponse"| domain
    jobs["jobs.rs<br/>CountWords"] -->|"service.count_words"| app
    app["application.rs<br/>NoteService"] -->|"repo::insert, lock, update..."| infra
    app -->|"Draft, Note::apply, count_words"| domain
    app -->|"perms::CREATE, UPDATE..."| perms
    app -->|"enqueue(CountWords)"| jobs
    infra["infrastructure.rs<br/>SQL"] -->|"NoteRow → Note"| domain
    domain["domain.rs<br/>Note, luật"]
    perms["perms.rs"]
```

| File | Dùng (`use`) | Được dùng bởi |
|---|---|---|
| `lib.rs` | `application::NoteService`, `http::{router, openapi}`, `jobs::CountWords`, `perms::ALL`, thư mục `migrations/`, `erase_sql` của `fw` | `app/src/main.rs` |
| `perms.rs` | `fw::Permission` | `lib.rs` (`ALL`, khai báo với framework), `application.rs` (kiểm tra quyền) |
| `http.rs` | `application::NoteService`, `domain::{Changes, Note}`, extractor của `fw` | `lib.rs` |
| `jobs.rs` | `application::NoteService` (là `State` của job) | `lib.rs` (đăng ký handler), `application.rs` (đẩy job) |
| `application.rs` | `domain`, `infrastructure`, `perms`, `jobs::CountWords`, `crate::NAMESPACE`, `fw::realtime::Realtime` | `lib.rs`, `http.rs`, `jobs.rs` |
| `infrastructure.rs` | `domain::{Draft, Note}`, `sqlx` | chỉ `application.rs` |
| `domain.rs` | chỉ `chrono`, `uuid` | `application.rs`, `infrastructure.rs`, `http.rs` |

Hai quy tắc giữ cho cấu trúc này dễ sửa:

- **`domain.rs` không dùng file nào khác** của module, cũng không dùng `fw`, `sqlx`, `axum`. Test của nó chạy không cần DB (`cargo test -p notes`).
- **Chỉ `application.rs` gọi `infrastructure.rs`.** Handler HTTP và job không viết SQL; chúng gọi `NoteService`. Nhờ vậy luật về quyền và transaction chỉ nằm ở một chỗ.

`jobs.rs` và `application.rs` dùng lẫn nhau (job gọi service, service đẩy job). Rust cho phép điều này giữa các file trong cùng một crate.

## 3. Các luồng

### Lúc khởi động

Framework gọi các method trong `lib.rs` (chi tiết ở `docs/fw.md`, mục 4):

```mermaid
sequenceDiagram
    participant F as Framework (App::run)
    participant L as lib.rs (NotesModule)
    F->>L: name() → "notes"
    F->>L: permissions() → perms::ALL
    F->>L: namespaces() → [Namespace "notes"]
    F->>L: migrations() → MIGRATOR (migrations/)
    F->>F: chạy migration, ghi permission vào DB
    F->>L: channel_policies(ctx) → policy cho "notes"
    F->>L: jobs(ctx của worker) → [CountWords]
    F->>L: user_data_erasers(ctx của worker) → [xóa note của user]
    F->>L: routes(ctx) → http::router(NoteService)
    F->>L: openapi() → http::openapi()
```

`NoteService` được tạo trong `lib.rs::service(ctx)` từ `ctx.db` và `ctx.realtime`. Route và policy nhận service dùng pool của HTTP; job nhận service dùng pool của worker.

### Một request: `PATCH /v1/notes/{id}`

```mermaid
sequenceDiagram
    participant C as Client
    participant FW as Framework
    participant H as http.rs::update
    participant A as application.rs::update
    participant D as domain.rs
    participant I as infrastructure.rs
    participant DB as PostgreSQL
    C->>FW: PATCH /v1/notes/{id} {"title":"Mới"} + Bearer token
    FW->>FW: request id, CORS, rate limit "notes.api" (theo user)
    FW->>H: Principal (JWT + permission), Path(id), ValidatedJson
    Note over FW,H: độ dài sai → 422, token sai → 401 (handler không chạy)
    H->>A: service.update(&principal, id, Changes)
    A->>DB: BEGIN
    A->>I: lock(id) → SELECT ... FOR UPDATE
    A->>A: may_change: chủ note + notes:update, hoặc notes:manage (không đạt → 404)
    A->>D: note.apply(changes) (tiêu đề rỗng → 422)
    A->>I: update(note)
    A->>DB: INSERT job notes.count_words, INSERT job fw.realtime.publish (notes.changed)
    A->>DB: COMMIT
    A-->>H: Note
    H-->>C: 200 NoteResponse
```

### Job: `notes.count_words`

1. `application.rs` đẩy `CountWords { note_id }` trong transaction của `create` hoặc `update`. Rollback thì job cũng không có.
2. Worker của framework nhận job, gọi `jobs.rs::CountWords::run`.
3. `run` gọi `NoteService::count_words` (`application.rs`): khóa note, đếm từ bằng `domain::count_words`, lưu `word_count`, publish `notes.word_counted` lên channel `notes:<id>`, commit.
4. Lỗi (DB tạm mất kết nối...) thì framework thử lại với backoff. Job viết idempotent: chạy hai lần vẫn đúng.

### Subscribe realtime: `notes:<id>`

1. Frontend gọi `POST /v1/realtime/subscribe-token {"channel":"notes:<id>"}` (route của framework).
2. Framework tìm policy của namespace `notes` (khai báo trong `lib.rs::channel_policies`) và gọi nó.
3. Policy gọi `NoteService::can_read`, cùng luật với `GET /v1/notes/{id}`. Đọc được thì framework ký token, không thì 403.

## 4. Sửa module hiện tại

Nguyên tắc chung: xác định thay đổi thuộc tầng nào (bảng dưới), rồi sửa từ trong ra ngoài: **migration → domain → infrastructure → application → http → lib.rs**.

| Thay đổi | File |
|---|---|
| Cột mới, bảng mới | `migrations/` (file mới), `domain.rs`, `infrastructure.rs` |
| Luật nghiệp vụ | `domain.rs` (+ test), cách đổi lỗi thành HTTP ở `application.rs` |
| Ai được làm gì | `perms.rs`, kiểm tra ở `application.rs` |
| Route, JSON vào/ra, validation độ dài | `http.rs` |
| Giới hạn request | `http.rs`: `RateLimit::per_minute("notes.api", 120).per_user()` (bỏ `.per_user()` để đếm theo IP) |
| Việc chạy nền | `jobs.rs`, đăng ký ở `lib.rs::jobs`, đẩy ở `application.rs` |
| Event realtime | `application.rs`; namespace mới ở `lib.rs` |
| Push notification | `application.rs` (`self.push.send`) |
| Bảng mới có dữ liệu của user | migration, và thêm câu xóa vào `lib.rs::user_data_erasers` |

### Ví dụ 1: thêm field `pinned` (ghim note)

1. **Migration mới**, không sửa file cũ. Migration đã chạy thì không chạy lại; sửa nội dung của nó thì app dừng lúc khởi động (`migration ... was previously applied but has been modified`):
   ```
   modules/notes/migrations/20261210000000_add_pinned_to_notes.up.sql
       ALTER TABLE notes ADD COLUMN pinned BOOLEAN NOT NULL DEFAULT false;
   modules/notes/migrations/20261210000000_add_pinned_to_notes.down.sql
       ALTER TABLE notes DROP COLUMN pinned;
   ```
   Version (phần số) là thời điểm tạo `YYYYMMDDHHMMSS`, lớn hơn mọi migration đã có.
2. **`domain.rs`**: thêm `pub pinned: bool` vào `Note`; thêm `pinned: Option<bool>` vào `Changes` và xử lý trong `Note::apply`.
3. **`infrastructure.rs`**: thêm `pinned` vào `NoteRow`, `From<NoteRow>`, macro `columns!()`, và câu `UPDATE` (`pinned = $4`).
4. **`application.rs`**: không đổi, vì `update` đã dùng `Changes`.
5. **`http.rs`**: thêm `pinned` vào `NoteResponse` (và `From<Note>`), thêm `pinned: Option<bool>` vào `UpdateNoteRequest`, truyền vào `Changes` trong handler `update`.
6. `cargo run`: log `database migrations up to date known=...` tăng thêm một.

Sửa `domain.rs` trước: compiler báo những chỗ tạo `Note` mà thiếu field mới (`infrastructure.rs`, test). Field trong JSON trả về (`NoteResponse`) thì compiler không nhắc, phải tự thêm.

### Ví dụ 2: thêm route `POST /v1/notes/{id}/archive`

1. `infrastructure.rs`: hàm SQL mới, ví dụ `archive(conn, id)`.
2. `application.rs`: `pub async fn archive(&self, p: &Principal, id: Uuid) -> AppResult<Note>`: khóa note, kiểm tra quyền (dùng `may_change`), gọi repo, publish event, commit. Copy cấu trúc của `delete`.
3. `perms.rs` (nếu cần quyền riêng): `pub const ARCHIVE: Permission = Permission::new("notes:archive", "Archive own notes").granted_to_member();` và thêm vào `ALL`.
4. `http.rs`: handler `archive` (có `#[utoipa::path(...)]`), thêm `.route("/v1/notes/{id}/archive", post(archive))` trong `router`, thêm `archive` vào `paths(...)` của `ApiDoc`.
5. `lib.rs`: không đổi.

### Ví dụ 3: thêm permission

- Khai báo trong `perms.rs` và thêm vào `ALL`. Lần chạy sau, framework ghi vào `fw.permissions` (log `permissions synchronized new=[...]`).
- `.granted_to_member()`: mọi user đăng nhập có quyền này ngay. Không có thì phải cấp: admin tạo role chứa permission (`PUT /v1/admin/roles/{name}/permissions`) rồi gán role cho user (`PUT /v1/admin/users/{id}/roles/{name}` hoặc `cargo run -- grant-role`). Role `admin` có mọi quyền.
- Tên dạng `<resource>:<action>`, chữ thường, `_`; không bắt đầu bằng `fw.`. Xóa permission khỏi code thì framework log `warn` nhắc xóa trong DB.

### Ví dụ 4: thêm job hoặc lịch chạy định kỳ

1. `jobs.rs`: struct mới `#[derive(Serialize, Deserialize)]`, `impl Job` với `NAME = "notes.<việc>"`, `type State = NoteService`, `run` gọi một hàm của service.
2. `lib.rs::jobs`: thêm `JobHandler::new::<JobMới>(service(ctx))`.
3. Đẩy job: `fw::jobs::enqueue(&mut tx, &JobMới { ... })` trong transaction ở `application.rs`.
4. Chạy định kỳ: trong `lib.rs` thêm method
   ```rust
   fn schedules(&self) -> Vec<Schedule> {
       vec![Schedule::cron("notes.cleanup", "0 3 * * *", CleanupNotes)]   // 03:00 UTC mỗi ngày
   }
   ```
   Job của lịch cũng phải được đăng ký ở `jobs()`.

### Ví dụ 5: thêm event realtime

- Gửi cho mọi thiết bị của một user: `self.realtime.notify_user(&mut tx, user_id, event)` trong `application.rs`. Không cần cấu hình gì thêm.
- Gửi lên channel của namespace đã có: `self.realtime.publish(&mut tx, &Channel::new(NAMESPACE, id)?, event)`.
- **Namespace mới**: thêm `Namespace::new("tên")` vào `lib.rs::namespaces`, policy vào `channel_policies` (nếu client được subscribe), rồi sinh lại cấu hình Centrifugo:
  ```sh
  cargo run -- realtime config > docker/centrifugo/centrifugo.env
  docker compose up -d centrifugo
  ```
  Quên bước này thì Centrifugo từ chối channel (`unknown channel`) và job publish chuyển `dead`.

### Ví dụ 6: dữ liệu của user khi user xóa tài khoản

`DELETE /v1/auth/me` xóa user trong GoTrue rồi chạy `user_data_erasers` của **mọi** module trong một transaction (job `fw.users.delete`, thử lại khi lỗi). Mỗi bảng có cột trỏ tới user cần một câu xóa:

```rust
// lib.rs
fn user_data_erasers(&self, _ctx: &Ctx) -> Vec<Arc<dyn UserDataEraser>> {
    vec![
        erase_sql("DELETE FROM notes WHERE owner_id = $1"),
        erase_sql("DELETE FROM note_shares WHERE user_id = $1"),   // ví dụ bảng thứ hai
    ]
}
```

- `$1` là user id. Câu xóa phải chạy lại được nhiều lần (job có thể chạy lại cả transaction).
- Dữ liệu ở ngoài Postgres (file, chỉ mục tìm kiếm): tự cài trait `UserDataEraser` (`async fn erase(&self, user_id, conn)`).
- Quên khai báo thì dữ liệu của user còn lại sau khi tài khoản bị xóa; app vẫn chạy, nên đây là việc phải tự kiểm tra khi thêm bảng.

### Ví dụ 7: gửi push notification

`NoteService` đã có `push` (tạo từ `ctx.push` trong `lib.rs::service`). Gửi trong transaction của thay đổi, như job và realtime:

```rust
// application.rs
let message = PushMessage::new("notes.shared", "Có người chia sẻ ghi chú", format!("\"{}\"", note.title))
    .and_then(|m| m.data("note_id", note.id.to_string()))
    .map_err(AppError::internal)?;
self.push.send(&mut tx, recipient_id, message).await?;
tx.commit().await?;
```

- `category` (`notes.shared`) theo dạng `<module>.<việc>`; app mobile đọc nó ở `data.event`.
- Push tắt (chưa có file Firebase) thì lệnh gửi không làm gì: không cần `if`.
- Ví dụ có sẵn: `push_if_moderated` trong `application.rs`. Firebase và phía app mobile: `docs/push.md` của dự án.
## 5. Thêm module mới

Ví dụ thêm module `tasks`.

### Bước 1: tạo thư mục

```sh
cp -r modules/notes modules/tasks
rm modules/tasks/migrations/*          # migration của notes không được chép (trùng version → app dừng)
```

Hoặc tạo từ đầu, tối thiểu là `Cargo.toml` và `src/lib.rs` có `impl Module` (method nào không dùng thì bỏ, đều có mặc định).

### Bước 2: đổi tên trong module

| Ở đâu | Đổi |
|---|---|
| `modules/tasks/Cargo.toml` | `name = "tasks"`, `description` |
| `lib.rs` | `NotesModule` → `TasksModule`, `fn name()` → `"tasks"`, `NAMESPACE` → `"tasks"` |
| `perms.rs` | `notes:*` → `tasks:*` |
| `jobs.rs` | `NAME = "notes.count_words"` → `"tasks.<việc>"` |
| `http.rs` | đường dẫn `/v1/notes` → `/v1/tasks`, tên rate limit `"notes.api"` → `"tasks.api"` |
| `infrastructure.rs` | tên bảng `notes` → `tasks` |
| `lib.rs::user_data_erasers` | `DELETE FROM tasks WHERE owner_id = $1` (xóa dữ liệu khi user xóa tài khoản) |
| `migrations/` | migration mới: `<YYYYMMDDHHMMSS>_create_tasks.up.sql` và `.down.sql` |
| `domain.rs`, `application.rs` | đổi `Note`, `NoteService` và logic theo nghiệp vụ mới |

### Bước 3: đăng ký với app

```toml
# Cargo.toml (gốc), mục [workspace.dependencies]
tasks = { path = "modules/tasks" }
```

```toml
# app/Cargo.toml, mục [dependencies]
tasks.workspace = true
```

```rust
// app/src/main.rs
App::builder()
    .name(env!("CARGO_PKG_NAME"))
    .version(env!("CARGO_PKG_VERSION"))
    .module(notes::NotesModule)
    .module(tasks::TasksModule)     // thêm dòng này
    .run()
    .await
```

`members = ["app", "modules/*"]` trong `Cargo.toml` gốc đã bao gồm mọi thư mục trong `modules/`, không cần thêm.

### Bước 4: chạy

```sh
cargo run -- realtime config > docker/centrifugo/centrifugo.env   # nếu module có namespace
docker compose up -d centrifugo
cargo run
```

Kiểm tra trong log: `modules=["notes", "tasks"]`, `database migrations up to date`, `permissions synchronized new=["tasks:..."]`, và `/docs` có route `/v1/tasks`.

### Những tên phải khác nhau giữa các module

| Tên | Trùng thì |
|---|---|
| `name()` của module | app dừng lúc khởi động |
| Permission | app dừng |
| Tên job | app dừng |
| Namespace realtime | app dừng |
| Version migration | app dừng, báo tên cả hai module |
| Cùng method + đường dẫn route | axum dừng app lúc ghép route |
| Tên bảng | lỗi SQL khi chạy migration |
| Tên rate limit (`RateLimit::per_minute("...")`) | không báo lỗi, hai module dùng chung một bộ đếm |

Quy ước để không trùng: mọi thứ của module bắt đầu bằng tên module (`tasks`, `tasks:*`, `tasks.*`, `/v1/tasks`, bảng `tasks...`).

### Module dùng module khác

Ví dụ `tasks` cần biết note có tồn tại:

1. `modules/tasks/Cargo.toml`: thêm `notes.workspace = true`.
2. Trong `tasks`: `use notes::NoteService;` và gọi hàm public của nó (`notes` đã `pub use` `NoteService` và `Note`). Tạo `NoteService::new(ctx.db.clone(), ctx.realtime.clone())` trong `lib.rs` của `tasks`.
3. Không đọc hay ghi trực tiếp bảng `notes` từ `tasks`. Cần phản ứng khi note đổi mà không phụ thuộc trực tiếp thì dùng job.

Cargo không cho phụ thuộc vòng: nếu `tasks` dùng `notes` thì `notes` không dùng được `tasks`.

## 6. Bỏ module `notes`

1. Xóa `.module(notes::NotesModule)` trong `app/src/main.rs`, `notes.workspace = true` trong `app/Cargo.toml`, `notes = { path = ... }` trong `Cargo.toml` gốc, rồi xóa `modules/notes/`.
2. Sinh lại cấu hình Centrifugo như ở mục 4, ví dụ 5.
3. **Database vẫn ghi là migration của `notes` đã chạy** (bảng `fw._sqlx_migrations`), trong khi code không còn các migration đó. Framework kiểm tra điều này và **dừng lúc khởi động** với lỗi `migration <version> was previously applied but is missing`. Cách xử lý:
   - Khi dev: `docker compose down -v && docker compose up -d` để làm lại DB từ đầu (mất mọi dữ liệu dev).
   - Khi đã có dữ liệu thật: sao lưu, rồi chạy SQL có chủ đích trong database `app`:
     ```sql
     DROP TABLE notes;
     DELETE FROM fw._sqlx_migrations WHERE version IN (20261207000000);  -- version các migration của notes
     ```
4. Permission `notes:*` còn trong DB; framework log `warn` để nhắc xóa.

## 7. Kiểm tra sau khi sửa

```sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace            # unit test của domain
cargo run                         # migration, permission, route mới trong log và /docs
```
