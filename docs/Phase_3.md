# Phase 3: Authorization (`fw-rbac`)

> **Cập nhật ở Phase 4.5:** cache quyền không còn dùng Lua và đi qua `RedisGuard` (timeout 50 ms, circuit breaker); biến `RBAC_CACHE_TIMEOUT_MS` đã bỏ. Xem `docs/Phase_4.5.md`.

Tài liệu tóm tắt Phase 3: kết quả là gì, code nằm ở đâu, và việc kiểm tra quyền, đổi quyền, tạo admin đi qua những bước nào. Lý do chi tiết nằm trong `docs/design.md`, mục 6.

## 1. Kết quả của Phase 3

- Module khai báo permission trong code (`Permission`), framework ghi vào `fw.permissions` lúc khởi động.
- Role, quyền của role và role của user nằm trong PostgreSQL (schema `fw`), admin quản lý lúc vận hành.
- Hai role hệ thống: `admin` (qua mọi kiểm tra) và `member` (mọi user đã đăng nhập tự có).
- Extractor `Principal` với `has()` và `require()`, dùng được với mọi kiểu state.
- Cache quyền trong Redis, đổi quyền có hiệu lực ngay ở request tiếp theo.
- REST API quản lý role và ban/unban, có mô tả OpenAPI.
- Lệnh CLI `create-admin`, `grant-role`, `revoke-role`.

Phase 3 **chưa có**: extractor JSON/Path chung (Phase 4, hiện admin route tự parse), test tự động.

## 2. Cấu trúc code

```
crates/
├── rbac/                                   ← crate mới
│   ├── migrations/
│   │   └── 20261204000001_fw_rbac.*.sql    # 4 bảng fw.*, seed admin + member
│   └── src/
│       ├── lib.rs           # MIGRATOR, ADMIN_ROLE, MEMBER_ROLE
│       ├── permission.rs    # Permission, validate_code, check_declarations (+ unit test)
│       ├── perms.rs         # fw.users:ban, fw.roles:manage
│       ├── config.rs        # RbacConfig
│       ├── error.rs         # RbacError → AppError
│       ├── store.rs         # SQL: nạp quyền, role, gán role, sync permission
│       ├── service.rs       # Rbac: store + cache Redis theo epoch
│       ├── principal.rs     # Principal + extractor
│       └── routes.rs        # /v1/auth/me/access, /v1/admin/* (+ unit test duration)
├── auth/src/gotrue.rs       # thêm create_user, get_user
└── fw/src/
    ├── app.rs               # migration fw, kiểm tra + sync permission, lệnh CLI mới
    ├── cli.rs               # create-admin, grant-role, revoke-role
    ├── module.rs            # Module::permissions, Ctx.rbac
    ├── docs.rs              # merge OpenAPI của rbac
    └── lib.rs               # re-export fw::rbac, fw::Permission, fw::Principal
```

Chiều phụ thuộc giữa các crate:

```mermaid
flowchart BT
    kernel[fw-kernel]
    auth[fw-auth] --> kernel
    rbac[fw-rbac] --> auth
    rbac --> kernel
    fw[fw] --> rbac
    fw --> auth
    fw --> kernel
```

`fw-rbac` phụ thuộc `fw-auth` vì `Principal` được dựng từ `AuthUser`, và route ban/unban gọi `Auth`.

## 3. Thứ tự commit

| Commit | Nội dung | File chính |
|---|---|---|
| 3.1 | Kiểu `Permission`, kiểm tra định dạng, permission của framework | `permission.rs`, `perms.rs` |
| 3.2 | Migration 4 bảng `fw.*` | `migrations/` |
| 3.3 | Config, lỗi, SQL | `config.rs`, `error.rs`, `store.rs` |
| 3.4 | Service `Rbac` với cache theo epoch | `service.rs` |
| 3.5 | Extractor `Principal` | `principal.rs` |
| 3.6 | GoTrue `create_user`, `get_user` | `auth/src/gotrue.rs` |
| 3.7 | Route quản lý role, `/v1/auth/me/access` | `routes.rs` |
| 3.8 | Route ban/unban | `routes.rs` |
| 3.9 | Nối vào crate `fw` | `fw/src/app.rs`, `module.rs`, `docs.rs`, `lib.rs` |
| 3.10 | Lệnh CLI | `fw/src/cli.rs`, `fw/src/app.rs` |
| 3.11 | Ví dụ dùng permission và `Principal` | `fw/examples/minimal/main.rs` |
| 3.12 | Cập nhật `design.md` | `docs/design.md` |

## 4. Mô hình dữ liệu

```mermaid
erDiagram
    roles ||--o{ role_permissions : "có"
    permissions ||--o{ role_permissions : "được gán"
    roles ||--o{ user_roles : "được gán"
    roles {
        text name PK
        text description
        bool is_superuser
        bool is_system
    }
    permissions {
        text code PK
        text description
        text module
    }
    role_permissions {
        text role_name FK
        text permission_code FK
    }
    user_roles {
        uuid user_id "GoTrue user id, không FK"
        text role_name FK
    }
```

- Role định danh bằng tên, nên bảng đọc được ngay trong Adminer.
- Xóa role hoặc permission thì các dòng gán liên quan tự xóa theo (`ON DELETE CASCADE`).
- `member` không có dòng trong `user_roles`: câu truy vấn quyền luôn cộng thêm `member`.

## 5. Thay đổi trong luồng khởi động

```mermaid
flowchart TD
    A[check_modules] --> A1[tên module 'fw' bị cấm]
    A1 --> A2[check_declarations: định dạng, prefix fw., trùng lặp]
    A2 --> B[AuthConfig, RbacConfig, DOCS_ENABLED]
    B --> C[db::connect]
    C --> D["migrations: nguồn 'fw' (rbac) + các module, một chuỗi"]
    D --> E[redis::connect, Auth::new]
    E --> F[Rbac::new]
    F --> G[sync_permissions]
    G --> G1[log permission mới; warn permission thừa]
    G1 --> H[Ctx có thêm rbac]
    H --> I[router: health + auth + rbac + module]
    I --> J["layer Extension(auth), Extension(rbac)"]
    J --> K[serve]
```

### Đồng bộ permission

Với mỗi permission khai báo (của framework trước, rồi của từng module):

1. `INSERT ... ON CONFLICT (code) DO UPDATE SET description, module`, trả về `xmax = 0` để biết dòng vừa được thêm mới hay đã có.
2. Nếu **mới thêm** và có `granted_to_member()`, gán cho `member`.
3. Sau cùng, liệt kê các code có trong DB nhưng không còn được khai báo, log `warn`, không xóa.

Vì chỉ gán cho `member` ở lần thêm đầu tiên, quyết định của admin (bỏ quyền khỏi `member`) được giữ qua các lần khởi động.

## 6. Luồng kiểm tra quyền trong một request

```mermaid
sequenceDiagram
    participant H as Handler (principal: Principal)
    participant X as Principal extractor
    participant U as AuthUser extractor
    participant R as Rbac
    participant C as Redis
    participant D as PostgreSQL
    H->>X: extract
    X->>X: đã có Principal trong extensions? → dùng lại
    X->>U: AuthUser (verify JWT + revocation, Phase 2)
    X->>R: access(user_id)
    R->>C: Lua: GET epoch, GET fw:rbac:access:<epoch>:<uid>  (timeout 100 ms)
    alt có cache
        C-->>R: JSON → UserAccess
    else không có cache
        C-->>R: epoch, nil
        R->>D: role của user + member, kèm permission
        R->>C: SET fw:rbac:access:<epoch>:<uid> EX 60
    else Redis lỗi / chậm
        R->>D: đọc thẳng DB (warn), không ghi cache
    end
    R-->>X: UserAccess
    X->>X: Principal::new, cache vào extensions
    X-->>H: principal
    H->>H: principal.require(perm)? / principal.has(perm)
```

| Tình huống | Kết quả |
|---|---|
| Không có token (với `Principal`) | 401 `unauthorized` |
| Không có token (với `Option<Principal>`) | `None` |
| Thiếu permission khi `require` | 403 `forbidden`, message `missing permission '<code>'` |
| User có role `admin` | `has()` luôn `true` |
| Không có quyền với bản ghi của người khác | module tự trả 404 (quy ước, không lộ bản ghi tồn tại) |

## 7. Luồng đổi quyền và vô hiệu hóa cache

```mermaid
sequenceDiagram
    participant A as Admin (PUT /v1/admin/roles/member/permissions)
    participant R as Rbac
    participant D as PostgreSQL
    participant C as Redis
    A->>R: set_role_permissions
    R->>D: transaction: khóa role, kiểm tra code tồn tại, xóa + chèn lại
    D-->>R: commit
    R->>C: INCR fw:rbac:epoch
    Note over C: mọi key fw:rbac:access:<epoch cũ>:* không còn được đọc,<br/>tự hết hạn sau TTL
    A-->>A: 200 + role mới
```

Vì sao không có race:

- Request đọc epoch **trước** khi đọc DB, còn admin tăng epoch **sau** khi commit.
- Nếu admin commit đúng lúc một request đang đọc DB, request đó có thể đọc dữ liệu cũ. Nhưng nó ghi kết quả dưới epoch cũ, mà epoch đã tăng nên không ai đọc lại kết quả đó.

Cách này đơn giản hơn việc xóa từng key của từng user: một thay đổi quyền của `member` ảnh hưởng tới mọi user, nhưng chỉ cần một lệnh `INCR`.

## 8. Rào chắn an toàn

| Hành động | Kết quả |
|---|---|
| Xóa role `admin` hoặc `member` | 409 `rbac.system_role` |
| Gán hoặc gỡ `member` | 409 `rbac.member_implicit` |
| Gỡ `admin` của admin cuối cùng | 409 `rbac.last_admin` (khóa `FOR UPDATE` để hai admin không gỡ nhau cùng lúc) |
| Gán role cho user không có trong GoTrue | 404 `not_found` |
| Gán permission không tồn tại cho role | 422, liệt kê từng code sai |
| Admin tự ban chính mình | 409 `rbac.cannot_ban_self` |
| Module khai báo permission `fw.*`, sai định dạng hoặc trùng | App dừng lúc khởi động |

## 9. Tạo admin đầu tiên

```bash
# Mật khẩu đọc từ stdin, không lưu vào shell history
echo 'mat-khau-manh' | app create-admin --email admin@example.com
# → admin created: user_id=<uuid> email=admin@example.com
```

```mermaid
sequenceDiagram
    participant CLI as app create-admin
    participant D as PostgreSQL
    participant G as GoTrue
    CLI->>CLI: đọc config, mật khẩu
    CLI->>D: chạy migration (nếu DB_MIGRATE_ON_START)
    CLI->>G: POST /admin/users {email, password, email_confirm: true} (token service_role)
    G-->>CLI: user id
    CLI->>D: INSERT fw.user_roles (user_id, 'admin')
```

- Email đã tồn tại: GoTrue trả 422, dùng `grant-role --user-id <uuid> --role admin`.
- Tạo user thành công nhưng gán role lỗi: lệnh in user id và câu lệnh `grant-role` để chạy lại.
- `grant-role` kiểm tra user tồn tại trong GoTrue trước khi gán. `revoke-role` có cùng rào chắn admin cuối cùng như API.

## 10. Viết module có phân quyền

Ví dụ đầy đủ: `crates/fw/examples/minimal/main.rs`.

```rust
mod perms {
    use fw::Permission;
    pub const CREATE: Permission =
        Permission::new("greetings:create", "Create greetings").granted_to_member();
    pub const DELETE: Permission =
        Permission::new("greetings:delete", "Delete own greetings").granted_to_member();
    pub const DELETE_ANY: Permission =
        Permission::new("greetings:delete_any", "Delete any greeting");
    pub const ALL: &[Permission] = &[CREATE, DELETE, DELETE_ANY];
}

impl Module for GreetingsModule {
    fn permissions(&self) -> &'static [Permission] { perms::ALL }
    // ...
}

async fn create(State(s): State<GreetingsState>, principal: Principal, /* ... */) -> AppResult<...> {
    principal.require(perms::CREATE)?;
    // ...
}

async fn delete_one(State(s): State<GreetingsState>, principal: Principal, Path(id): Path<Uuid>) -> AppResult<StatusCode> {
    let author: Option<Option<Uuid>> = /* SELECT author_id ... */;
    let allowed = match author {
        None => false,
        Some(author) => principal.has(perms::DELETE_ANY)
            || (principal.has(perms::DELETE) && author == Some(principal.user_id())),
    };
    if !allowed {
        return Err(AppError::not_found("greeting"));
    }
    // ...
}
```

Muốn có "moderator" xóa được mọi greeting, admin làm lúc vận hành, không cần sửa code:

```bash
POST /v1/admin/roles                          {"name":"moderator"}
PUT  /v1/admin/roles/moderator/permissions    {"permissions":["greetings:delete_any"]}
PUT  /v1/admin/users/<user_id>/roles/moderator
```

## 11. Đã kiểm tra

Chạy với Postgres 18, GoTrue v2.197 và Redis 8.6 trong container tạm (đã xóa sau khi xong). User thật tạo qua GoTrue.

Unit test (`cargo test`): định dạng permission code, prefix `fw.`, trùng lặp, định dạng duration của ban.

| Tình huống | Kết quả |
|---|---|
| `create-admin` trên DB trống | Migration `fw rbac` chạy trước migration của module; user tạo trong GoTrue; `fw.user_roles` có dòng `admin` |
| `create-admin` lần hai cùng email / mật khẩu rỗng | Lỗi 422 từ GoTrue / `password is empty` |
| Khởi động lần đầu | 5 permission được đăng ký; `member` có `greetings:create`, `greetings:delete` |
| `/v1/auth/me/access` của member / admin | `["member"]` + 2 quyền / `["admin","member"]`, `superuser: true` |
| Bob xóa greeting của Alice / Alice xóa của mình | 404 / 204 |
| Member gọi `/v1/admin/roles` / khách gọi | 403 `missing permission 'fw.roles:manage'` / 401 |
| Tạo role, trùng tên, tên sai, JSON sai | 201 / 409 / 422 / 400 JSON |
| Gán permission không tồn tại | 422 liệt kê `nope:x` |
| Gán `moderator` (có `delete_any`) cho Bob khi quyền cũ của Bob đang nằm trong cache | Request kế tiếp xóa được: 204; epoch Redis tăng từ 2 lên 4 |
| Bỏ `greetings:create` khỏi `member` | Request kế tiếp của Alice: 403; gán lại: 201 |
| Xóa role `admin` / gỡ admin cuối cùng | 409 `rbac.system_role` / 409 `rbac.last_admin` |
| Xóa role `moderator` | Bob mất role ngay |
| Gán cho user không tồn tại / gán `member` / role không tồn tại / user id sai | 404 / 409 / 404 / 400 |
| Member ban / admin tự ban / duration sai | 403 / 409 / 422 |
| Ban 24h, unban, ban không body | 204; token bị 401 `session_revoked`; unban dùng lại được |
| CLI `grant-role admin` rồi `revoke-role admin` cho Bob | Bob được vào `/v1/admin/roles` ngay, rồi bị 403 ngay |
| CLI grant cho user không tồn tại / UUID sai | `user ... not found in GoTrue` / clap báo lỗi |
| Redis tạm dừng | Request vẫn chạy (~200 ms do hai timeout 100 ms), log `rbac cache unavailable, reading database` |
| Thêm tay permission `old:feature` rồi khởi động lại | Log `warn` liệt kê `old:feature`, không xóa |
| Admin bỏ `greetings:delete` khỏi `member` rồi khởi động lại | Không bị gán lại |
| `/openapi.json` | Có đủ 14 route của auth và admin, cùng 4 route của ví dụ |

## 12. Hạn chế còn lại

- Admin route tự parse JSON body và UUID trong path. Phase 4 sẽ chuyển sang extractor chung của `fw-http`.
- Chưa có integration test tự động; kiểm tra ở mục 11 làm thủ công. Unit test chỉ phủ phần không cần DB.
- ~~Lua script dùng tên key động nên chỉ chạy với Redis đơn, không hỗ trợ Redis Cluster.~~ Đã sửa ở Phase 4.5: bỏ Lua, dùng hai lệnh `GET`.
- ~~Khi Redis chậm, mỗi request chịu thêm tối đa hai lần timeout (revocation và cache quyền), mỗi lần 100 ms.~~ Thực tế là tối đa ba lần (thêm rate limit ở Phase 4). Đã sửa ở Phase 4.5 bằng circuit breaker dùng chung và timeout 50 ms.
- Không đổi tên được role (tên là khóa chính).
- `create-admin` khi gõ mật khẩu trực tiếp trên terminal vẫn hiện chữ (không dùng thêm crate để ẩn input).
