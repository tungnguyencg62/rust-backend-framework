# Phase 2: Authentication (`fw-auth`)

Tài liệu tóm tắt Phase 2: kết quả là gì, code nằm ở đâu, và một request có token, một lần logout hay một lần ban đi qua những bước nào. Lý do chi tiết nằm trong `docs/design.md`, mục 5.

## 1. Kết quả của Phase 2

- Kết nối Redis dùng chung, có trong `Ctx.redis` và được `/ready` kiểm tra.
- Xác minh access token do GoTrue phát (HS256, audience, hạn dùng, thời gian sống tối đa).
- Extractor `AuthUser` (bắt buộc đăng nhập) và `Option<AuthUser>` (không bắt buộc), dùng được với mọi kiểu state.
- Danh sách thu hồi trong Redis cho logout (theo session) và ban (theo user), với chế độ fail-open hoặc fail-closed khi Redis lỗi.
- `GoTrueClient` dùng chung: logout, ban, unban.
- Route `GET /v1/auth/me` và `POST /v1/auth/logout`, có mô tả OpenAPI.

Phase 2 **chưa có**: route ban/unban (cần quyền `fw.users:ban` của Phase 3), lệnh `create-admin` (Phase 3), ngắt kết nối Centrifugo khi logout/ban (Phase 6, **đã làm**, xem `Phase_6.md`).

GoTrue vẫn lo đăng ký, đăng nhập và refresh. Client gọi thẳng GoTrue (`/signup`, `/token`), framework không làm proxy.

## 2. Cấu trúc code

```
crates/
├── kernel/src/
│   ├── config.rs        # thêm RedisConfig (REDIS_URL, REDIS_TIMEOUT_MS)
│   └── redis.rs         # connect(), ping(), RedisCheck          ← mới
├── auth/src/                                                   ← crate mới
│   ├── lib.rs
│   ├── config.rs        # AuthConfig, FailMode, revocation_ttl()
│   ├── claims.rs        # Claims, JwtVerifier, TokenError
│   ├── revocation.rs    # trait RevocationStore, RedisRevocationStore
│   ├── gotrue.rs        # GoTrueClient, GoTrueError, PERMANENT_BAN
│   ├── error.rs         # AuthError → AppError
│   ├── user.rs          # AuthUser
│   ├── service.rs       # Auth: authenticate, logout, ban_user, unban_user
│   ├── extractor.rs     # FromRequestParts cho AuthUser và Option<AuthUser>
│   └── routes.rs        # /v1/auth/me, /v1/auth/logout, openapi()
└── fw/src/
    ├── app.rs           # nối Redis + Auth vào luồng serve
    ├── module.rs        # Ctx thêm redis, auth
    ├── docs.rs          # merge OpenAPI của auth
    └── lib.rs           # re-export fw::auth, fw::AuthUser, fw::redis
```

Chiều phụ thuộc trong `fw-auth`:

```mermaid
flowchart LR
    config --> claims
    config --> gotrue
    claims --> error
    revocation --> error
    gotrue --> error
    claims --> service
    revocation --> service
    gotrue --> service
    error --> service
    user --> service
    service --> extractor
    extractor --> routes
    service --> routes
```

## 3. Thứ tự commit

| Commit | Nội dung | File chính |
|---|---|---|
| 2.1 | Redis trong kernel | `kernel/src/redis.rs`, `kernel/src/config.rs` |
| 2.2 | Manifest và config của `fw-auth` | `auth/Cargo.toml`, `auth/src/config.rs` |
| 2.3 | Claims và xác minh JWT | `claims.rs` |
| 2.4 | Danh sách thu hồi | `revocation.rs` |
| 2.5 | Client GoTrue | `gotrue.rs` |
| 2.6 | Lỗi auth và ánh xạ sang HTTP | `error.rs` |
| 2.7 | Service `Auth` và `AuthUser` | `service.rs`, `user.rs` |
| 2.8 | Extractor | `extractor.rs` |
| 2.9 | Route `/v1/auth/*` | `routes.rs` |
| 2.10 | Nối vào crate `fw` | `fw/src/app.rs`, `module.rs`, `docs.rs`, `lib.rs` |
| 2.11 | Ví dụ dùng `AuthUser` | `fw/examples/minimal/` |
| 2.12 | Cập nhật `design.md` | `docs/design.md` |

## 4. Thay đổi trong luồng khởi động

So với Phase 1, lệnh `serve` có thêm các bước được đánh dấu **mới**:

```mermaid
flowchart TD
    S1[check_modules] --> S2[AuthConfig::from_env  — mới]
    S2 --> S2b[đọc DOCS_ENABLED]
    S2b --> S3[db::connect, migrations]
    S3 --> S4[redis::connect + PING — mới]
    S4 --> S5[Auth::new: JwtVerifier, GoTrueClient, RedisRevocationStore — mới]
    S5 --> S6[signal handler]
    S6 --> S7[Ctx: db, redis, auth, config, shutdown]
    S7 --> S8[router = health + auth routes + module routes]
    S8 --> S9[docs nếu bật]
    S9 --> S10[router.layer Extension auth — mới]
    S10 --> S11[request::wrap → server::serve]
```

- Mọi config (kernel, auth, docs) được đọc **trước** khi kết nối bất cứ đâu, nên thiếu biến nào cũng được báo cùng lúc.
- Redis không kết nối được thì app dừng ngay lúc khởi động, vì Redis là bắt buộc.
- Lệnh `migrate` không cần Redis hay cấu hình auth.

## 5. Luồng một request có token

```mermaid
sequenceDiagram
    participant C as Client
    participant X as AuthUser extractor
    participant A as Auth
    participant V as JwtVerifier
    participant R as Redis
    C->>X: Authorization: Bearer <token>
    X->>X: đã có AuthUser trong extensions? → dùng lại
    X->>X: tách "Bearer <token>"
    X->>A: authenticate(token)  (Auth lấy từ Extension)
    A->>V: verify: HS256, chữ ký, aud, exp (+leeway), exp - iat ≤ max
    V-->>A: Claims
    A->>R: EXISTS fw:revoked:sid:<sid> fw:revoked:uid:<uid>  (timeout 100 ms)
    alt bị thu hồi
        R-->>A: 1 → 401 session_revoked
    else không
        R-->>A: 0 → AuthUser
    else Redis lỗi / quá hạn
        A-->>A: fail-open: cho qua + warn / fail-closed: 503
    end
    A-->>X: AuthUser
    X->>X: cache vào extensions
    X-->>C: handler chạy với AuthUser
```

| Tình huống | `user: AuthUser` | `user: Option<AuthUser>` |
|---|---|---|
| Không có header `Authorization` | 401 `unauthorized` | `None`, handler chạy cho khách |
| Header sai dạng | 401 `unauthorized` | 401 `unauthorized` |
| Token sai chữ ký, sai audience, sống quá lâu | 401 `unauthorized` | 401 `unauthorized` |
| Token hết hạn | 401 `token_expired` | 401 `token_expired` |
| Session bị logout hoặc user bị ban | 401 `session_revoked` | 401 `session_revoked` |
| Redis lỗi, fail-closed | 503 `service_unavailable` | 503 `service_unavailable` |

`token_expired` tách riêng để frontend biết nên refresh token rồi gọi lại, còn hai mã 401 kia thì đưa user về trang đăng nhập.

## 6. Luồng logout

```mermaid
sequenceDiagram
    participant C as Client
    participant F as fw (POST /v1/auth/logout)
    participant R as Redis
    participant G as GoTrue
    C->>F: Bearer <token>
    F->>F: AuthUser extractor (như mục 5)
    F->>R: SET fw:revoked:sid:<sid> EX 335
    F->>G: POST /logout?scope=local (Bearer <token>)
    G-->>F: 204 (refresh token của session bị hủy)
    F-->>C: 204
```

- Chỉ session hiện tại bị đăng xuất, các thiết bị khác vẫn đăng nhập.
- Redis lỗi hoặc GoTrue lỗi thì trả 503 để client thử lại. Không bao giờ trả 204 khi refresh token vẫn còn dùng được.

## 7. Luồng ban và unban

Ban và unban hiện được gọi từ code qua `ctx.auth`; route HTTP sẽ có ở Phase 3.

```mermaid
sequenceDiagram
    participant M as Code gọi ctx.auth.ban_user
    participant R as Redis
    participant G as GoTrue
    M->>R: SET fw:revoked:uid:<uid> EX 335   (chặn ngay mọi token)
    M->>G: PUT /admin/users/<uid> {"ban_duration": "876000h"}  (token service_role)
    G-->>M: 200 (không đăng nhập, không refresh được nữa)
```

- `unban_user`: GoTrue `ban_duration: "none"` rồi `DEL` mục Redis. Token cũ còn hạn dùng lại được ngay.
- GoTrue trả 404 (user không tồn tại) thì lỗi thành 404 `not_found`.

### Vì sao TTL là 335 giây

`revocation_ttl = JWT_MAX_LIFETIME_SECS (300) + JWT_LEEWAY_SECS (30) + GOTRUE_TIMEOUT_SECS (5)`.

Redis được ghi trước, GoTrue được gọi sau. Trong khoảng chờ GoTrue (tối đa 5 giây), client vẫn có thể refresh và nhận một token mới mang cùng `session_id`. Token đó sống thêm tối đa 300 + 30 giây. Mục thu hồi phải sống đủ lâu để phủ cả token đó. Bản `order-api` cũ dùng thời gian còn lại của token hiện tại cho logout và bỏ qua leeway, nên có khe hở này.

## 8. Vì sao `AuthUser` dùng được với mọi state

Mỗi module có kiểu state riêng (`GreetingsState`, `NotesState`...). Nếu extractor đọc `Auth` từ state, mọi module sẽ phải chứa `Auth` trong state của mình. Thay vào đó:

1. `fw` gọi `router.layer(Extension(auth))` cho toàn bộ router, sau khi đã merge xong route của mọi module.
2. Extractor đọc `Auth` từ `parts.extensions`, nên cài `FromRequestParts<S>` cho mọi `S`.

Module chỉ cần viết `user: AuthUser` trong handler.

## 9. Viết handler có xác thực

Ví dụ: `crates/fw/examples/minimal/main.rs`.

```rust
// Bắt buộc đăng nhập
async fn create(
    State(s): State<GreetingsState>,
    user: AuthUser,
    Json(body): Json<NewGreeting>,
) -> AppResult<(StatusCode, Json<Greeting>)> {
    // user.id(), user.session_id(), user.email(), user.claims()
}

// Khách cũng xem được; có token hợp lệ thì biết là ai
async fn list(State(s): State<GreetingsState>, user: Option<AuthUser>) -> AppResult<Json<Vec<Greeting>>> {
    // ...
}

// Ban từ code (route có kiểm tra quyền sẽ có ở Phase 3)
ctx.auth.ban_user(user_id, fw::auth::gotrue::PERMANENT_BAN).await?;
```

Chạy ví dụ cần thêm Redis và GoTrue:

```bash
DATABASE_URL=postgres://app_user:...@127.0.0.1:5432/app \
REDIS_URL=redis://:...@127.0.0.1:6379/ \
JWT_SECRET=<giống GoTrue, ≥ 32 ký tự> \
GOTRUE_URL=http://127.0.0.1:9999 \
  cargo run -p fw --example minimal --features openapi
```

## 10. Đã kiểm tra

Chạy với Postgres 18, GoTrue v2.197 và Redis 8.6 trong container tạm (dựng từ `examples/order-api/docker-compose.yml`, đã xóa sau khi xong). User thật được tạo bằng `POST /signup` của GoTrue.

| Tình huống | Kết quả |
|---|---|
| `/ready` | `{"database":"ok","redis":"ok"}` |
| Không có token / header sai dạng / token rác | 401 `unauthorized`, message tương ứng |
| Token GoTrue thật, scheme `bearer` viết thường | 200, `/v1/auth/me` trả id, session, email |
| `POST /v1/greetings` không token / có token | 401 / 201 với `author_id` của user |
| `GET /v1/greetings` khách / user khác / token sai | 200 / 200 với `mine` đúng / 401 |
| Logout session 2 | 204; token session 2 bị 401 `session_revoked`; session 1 vẫn 200; refresh token session 2 bị GoTrue từ chối; key Redis có TTL 334 giây |
| Token hết hạn 10 giây (trong leeway) / 60 giây | 200 / 401 `token_expired` |
| Token sống 1 giờ | 401, log ghi `token lifetime 3600s exceeds the allowed maximum 300s` |
| Sai secret / sai audience | 401 `unauthorized` |
| Ban | 204; token cũ 401 `session_revoked`; đăng nhập GoTrue bị `user_banned` |
| Ban user không tồn tại | 404 `not_found` |
| Unban | 204; token cũ và đăng nhập đều dùng lại được |
| Redis tạm dừng, fail-open | 200 sau khoảng 100 ms, log `warn`; `/ready` 503 `redis: failed` |
| Redis tạm dừng, fail-closed | 503 `service_unavailable`; Redis chạy lại thì 200 |
| Config sai (secret ngắn, URL thiếu scheme, fail mode lạ) | Báo cả 3 lỗi một lần, thoát mã 1 |

Ban/unban được kiểm tra bằng route tạm thêm vào ví dụ, route này đã gỡ trước khi commit.

## 11. Hạn chế còn lại

- Chưa có route ban/unban và chưa kiểm tra quyền (Phase 3).
- Chưa ngắt WebSocket Centrifugo khi logout/ban. **Đã làm ở Phase 6**: logout ngắt bằng mã 3011, ban bằng mã 3503, xem `Phase_6.md`.
- Chưa có unit test hay integration test; kiểm tra ở mục 10 làm thủ công.
- `Json`, `Path`, `Query` của Axum vẫn trả lỗi dạng text (Phase 4).
- Compose của `order-api` chưa đặt `GOTRUE_JWT_DEFAULT_GROUP_NAME`, nên claim `role` là chuỗi rỗng. Sẽ sửa khi làm compose của framework ở Phase 7.
