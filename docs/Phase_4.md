# Phase 4: HTTP utilities (`fw-http`)

> **Cập nhật ở Phase 4.5:** rate limit dùng Sliding Window Counter (mặc định) hoặc Token Bucket, API `check` nhận `Quota`, mọi lệnh Redis đi qua `RedisGuard`; biến `RATE_LIMIT_TIMEOUT_MS` đã bỏ. Xem `docs/Phase_4.5.md`.

Tài liệu tóm tắt Phase 4: kết quả là gì, code nằm ở đâu, và một request đi qua những lớp middleware nào. Lý do chi tiết nằm trong `docs/design.md`, mục 7.

## 1. Kết quả của Phase 4

- `Json`, `Path`, `Query` cùng tên với Axum nhưng mọi lỗi đầu vào trả JSON theo format chuẩn. `Option<Json<T>>` cho body tùy chọn.
- `ValidatedJson<T>` và `ValidatedQuery<T>` với crate `validator`: lỗi 422 liệt kê từng field.
- Pagination cursor (`CursorParams`, `CursorPage`) và offset (`OffsetParams`, `OffsetPage`).
- Giới hạn kích thước body và thời gian xử lý request.
- CORS cấu hình bằng biến môi trường, áp dụng cho cả câu trả lời lỗi.
- Xác định IP client sau reverse proxy (`TRUSTED_PROXY_HOPS`).
- Rate limit trên Redis: toàn cục theo IP, theo nhóm route, hoặc trong handler với khóa tùy ý.
- `AppError::with_header`, và `rate_limited` tự gắn `Retry-After`.
- Các route admin của RBAC chuyển sang extractor mới, bỏ code tự parse.

Hạn chế của Phase 1 đến 3 về lỗi dạng text đã được giải quyết: không còn đường nào trả `text/plain` cho lỗi đầu vào.

## 2. Cấu trúc code

```
crates/
├── http/                         ← crate mới
│   └── src/
│       ├── lib.rs
│       ├── extract.rs            # Json, Path, Query, Option<Json>  (+ test)
│       ├── validate.rs           # ValidatedJson, ValidatedQuery, validation_error  (+ test)
│       ├── pagination.rs         # CursorParams/Page, OffsetParams/Page, encode/decode_cursor  (+ test)
│       ├── config.rs             # HttpConfig, CorsConfig, CorsOrigins  (+ test)
│       ├── layers.rs             # apply(): body limit, timeout, rate limit, CORS  (+ test)
│       ├── client_ip.rs          # ClientIp, TrustedProxies  (+ test)
│       └── rate_limit.rs         # RateLimiter, RateLimit
├── kernel/src/
│   ├── request.rs                # wrap() tách thành fallbacks() + context()
│   ├── server.rs                 # ConnectInfo<SocketAddr>
│   └── error.rs                  # with_header, rate_limited(retry_after)
├── rbac/src/routes.rs            # dùng fw_http::{Json, Path}
└── fw/src/
    ├── app.rs                    # HttpConfig, RateLimiter, thứ tự layer mới
    ├── module.rs                 # Ctx.rate_limiter
    └── lib.rs                    # fw::http, prelude có extractor và pagination
```

Chiều phụ thuộc giữa các crate:

```mermaid
flowchart BT
    kernel[fw-kernel]
    auth[fw-auth] --> kernel
    http[fw-http] --> kernel
    rbac[fw-rbac] --> auth
    rbac --> http
    fw[fw] --> rbac
    fw --> http
    fw --> auth
```

`fw-http` chỉ phụ thuộc `fw-kernel`, nên mọi crate khác dùng được nó. Vì vậy rate limit theo user được làm bằng `RateLimiter::check` trong handler, thay vì một layer phải biết tới `AuthUser`.

## 3. Thứ tự commit

| Commit | Nội dung | File chính |
|---|---|---|
| 4.1 | Kernel tách `fallbacks`/`context`, server có `ConnectInfo` | `kernel/src/request.rs`, `server.rs` |
| 4.2 | `Json`, `Path`, `Query` | `http/src/extract.rs` |
| 4.3 | `ValidatedJson`, `ValidatedQuery` | `validate.rs` |
| 4.4 | Pagination | `pagination.rs` |
| 4.5 | `HttpConfig`, body limit, timeout | `config.rs`, `layers.rs` |
| 4.6 | CORS | `config.rs`, `layers.rs` |
| 4.7 | `AppError::with_header`, `Retry-After` | `kernel/src/error.rs` |
| 4.8 | IP client sau proxy | `client_ip.rs` |
| 4.9 | Rate limiter | `rate_limit.rs`, `layers.rs` |
| 4.10 | Nối vào crate `fw` | `fw/src/app.rs`, `module.rs`, `lib.rs` |
| 4.11 | `Option<Json<T>>`, route admin dùng extractor mới | `extract.rs`, `rbac/src/routes.rs` |
| 4.12 | Ví dụ dùng validation, pagination, rate limit | `fw/examples/minimal/main.rs` |
| 4.13 | Cập nhật `design.md` | `docs/design.md` |

## 4. Thứ tự middleware

Phase 1 có một hàm `request::wrap` thêm mọi thứ. Phase 4 cần chen các layer HTTP vào giữa, nên `wrap` được tách:

- `request::fallbacks(router)`: gắn handler 404/405, gọi **trước** các layer để chúng cũng bọc câu trả lời 404/405.
- `request::context(router)`: request id, span, access log, bắt panic, gọi **sau cùng**.

```rust
// crates/fw/src/app.rs
let router = request::fallbacks(router);
let router = router.layer(Extension(auth)).layer(Extension(rbac));
let router = fw_http::layers::apply(router, &http_config, Some(&rate_limiter));
let router = request::context(router);
```

Một request đi từ ngoài vào trong:

```mermaid
flowchart TD
    A[request_context: request id, span, access log] --> B[CatchPanic]
    B --> C[CORS]
    C --> D[Extension TrustedProxies, RateLimiter]
    D --> E{rate limit toàn cục}
    E -->|vượt| E1[429 + Retry-After]
    E --> F[timeout]
    F -->|quá hạn| F1[503 request_timeout]
    F --> G[body limit]
    G --> H[Extension Auth, Rbac]
    H --> I[router]
    I -->|không có route| I1[404 / 405]
    I --> J[route_layer của module: RateLimit]
    J --> K[extractor: Principal, ValidatedJson, Query...]
    K --> L[handler]
```

Vì sao CORS nằm ngoài rate limit và timeout: trình duyệt chỉ cho frontend đọc body nếu câu trả lời có header CORS. Nếu CORS nằm bên trong, câu trả lời 429 hay 503 sinh ra ở lớp ngoài sẽ thiếu header, frontend chỉ thấy "network error".

## 5. Luồng lỗi đầu vào

```mermaid
flowchart LR
    R[request] --> CT{Content-Type JSON?}
    CT -->|không| E415[415 unsupported_media_type]
    CT -->|có| SZ{body ≤ limit?}
    SZ -->|không| E413[413 payload_too_large]
    SZ -->|có| P{parse JSON + đúng kiểu?}
    P -->|không| E400[400 bad_request]
    P -->|có| V{ValidatedJson: rule OK?}
    V -->|không| E422[422 validation_failed + details]
    V -->|có| H[handler]
```

Ví dụ câu trả lời 422:

```json
{
  "error": {
    "code": "validation_failed",
    "message": "invalid input",
    "details": [
      { "field": "items[1].quantity", "code": "range", "message": "value must be between 1 and 10" },
      { "field": "text", "code": "blank", "message": "must not be blank" }
    ],
    "request_id": "01a24465-..."
  }
}
```

JSON đúng cú pháp nhưng sai kiểu hoặc thiếu field trả 400, không phải 422 như Axum: đó là lỗi của code client. `validation_failed` chỉ dành cho rule nghiệp vụ và luôn có `details`.

## 6. Pagination

### Cursor

```mermaid
sequenceDiagram
    participant C as Client
    participant H as Handler
    participant D as PostgreSQL
    C->>H: GET /v1/greetings?limit=4
    H->>D: ... ORDER BY id DESC LIMIT 5   (fetch_limit = limit + 1)
    D-->>H: 5 dòng
    H-->>C: 4 dòng + next_cursor = base64(id của dòng thứ 4)
    C->>H: GET /v1/greetings?limit=4&cursor=...
    H->>H: decode cursor → id
    H->>D: ... WHERE id < $1 ORDER BY id DESC LIMIT 5
    D-->>H: 2 dòng
    H-->>C: 2 dòng + next_cursor = null
```

- Lấy dư một dòng để biết còn trang sau mà không cần `COUNT`.
- Id UUID v7 tăng theo thời gian, nên `ORDER BY id DESC` với cursor là id cho kết quả "mới nhất trước".
- Cursor sai định dạng hoặc sai kiểu: 400 `invalid cursor`.

### Offset

`LIMIT per_page OFFSET (page - 1) * per_page` cộng một câu `COUNT(*)` cho `total`. Dùng cho bảng quản trị cần số trang.

`limit` và `per_page` mặc định 20, bị kẹp vào 1..100 mà không báo lỗi.

## 7. Rate limit

```mermaid
sequenceDiagram
    participant M as Middleware / handler
    participant R as Redis
    M->>R: Lua: INCR fw:rl:<bucket>:<key>; nếu = 1 thì PEXPIRE window; trả (count, pttl)
    alt count ≤ limit
        R-->>M: cho qua
    else count > limit
        R-->>M: 429 rate_limited, Retry-After = pttl
    else Redis lỗi / chậm > 100 ms
        M-->>M: cho qua, log warn
    end
```

| Cách dùng | Ví dụ | Khóa |
|---|---|---|
| Toàn cục | `RATE_LIMIT_PER_MINUTE=300` | IP client; bỏ qua `/health`, `/ready` |
| Nhóm route | `RateLimit::per_minute("greetings.read", 120).apply(reads)` | IP client |
| Trong handler | `limiter.check("greetings.create", user_id, 10, 60s).await?` | tùy ý |

Mỗi `bucket` có bộ đếm riêng, nên giới hạn toàn cục và giới hạn của route không ảnh hưởng nhau.

### IP client

```
X-Forwarded-For: 9.9.9.9, 1.1.1.1      ← 9.9.9.9 do client tự ghi (giả), 1.1.1.1 do nginx thêm
TCP peer:        10.0.0.5 (nginx)

TRUSTED_PROXY_HOPS=0 → 10.0.0.5   (bỏ qua header)
TRUSTED_PROXY_HOPS=1 → 1.1.1.1    (mục cuối, do nginx thêm)
```

Chỉ các mục do proxy của mình thêm vào (tính từ bên phải) mới đáng tin. Mục bên trái do client kiểm soát.

## 8. Viết handler

Ví dụ đầy đủ: `crates/fw/examples/minimal/main.rs`.

```rust
use fw::prelude::*;                 // Json, Path, Query, ValidatedJson, CursorPage, RateLimit...
use validator::{Validate, ValidationError};

#[derive(Deserialize, Validate)]
struct NewGreeting {
    #[validate(length(min = 1, max = 200), custom(function = "not_blank"))]
    text: String,
}

fn routes(&self, ctx: &Ctx) -> Router {
    let reads = Router::new()
        .route("/v1/greetings", get(list))
        .route("/v1/greetings/{id}", get(get_one));
    let reads = RateLimit::per_minute("greetings.read", 120).apply(reads);
    let writes = Router::new().route("/v1/greetings", post(create));
    reads.merge(writes).with_state(state)
}

async fn create(
    State(s): State<GreetingsState>,
    principal: Principal,
    ValidatedJson(body): ValidatedJson<NewGreeting>,
) -> AppResult<(StatusCode, Json<Greeting>)> {
    principal.require(perms::CREATE)?;
    s.limiter.check("greetings.create", principal.user_id(), 10, Duration::from_secs(60)).await?;
    // ...
}

async fn list(Query(page): Query<CursorParams>, /* ... */) -> AppResult<Json<CursorPage<Greeting>>> {
    let after: Option<Uuid> = page.decode()?;
    let rows = /* WHERE ($1::uuid IS NULL OR id < $1) ORDER BY id DESC LIMIT page.fetch_limit() */;
    Ok(Json(CursorPage::new(rows, &page, |g| g.id)))
}
```

Module dùng `#[derive(Validate)]` phải thêm `validator` vào `Cargo.toml` của mình, vì macro derive gọi thẳng `::validator`.

## 9. Đã kiểm tra

**Unit test** (`cargo test`, 15 test trong `fw-http`): lỗi của `Json`/`Path`/`Query`, `Option<Json>`, `ValidatedJson` với field lồng nhau và message tùy chỉnh, kẹp limit, cursor qua nhiều trang và cursor sai, timeout, body quá lớn, CORS cho origin được phép và không được phép (kể cả câu trả lời lỗi), parse `CORS_ALLOWED_ORIGINS`, IP client với proxy và header giả.

**Chạy thật** với Postgres 18, GoTrue v2.197 và Redis 8.6 trong container tạm (đã xóa sau khi xong):

| Tình huống | Kết quả |
|---|---|
| `GET /v1/greetings/not-a-uuid` | 400 JSON (trước Phase 4 là `text/plain`) |
| POST không `Content-Type` / JSON hỏng / sai kiểu | 415 / 400 / 400 |
| Text toàn khoảng trắng / dài 201 ký tự | 422 `blank` / 422 `length must be between 1 and 200` |
| `?limit=abc` | 400 JSON |
| Body 2,2 MB | 413 `payload_too_large` |
| Tạo 11 greeting trong 1 phút | 10 lần 201, lần 11 là 429 với `Retry-After: 60` và header CORS |
| Cursor `limit=4` với 10 dòng | 3 trang (4, 4, 2), trang cuối `next_cursor: null` |
| Cursor `abc` | 400 `invalid cursor` |
| `page=2&per_page=3` / `per_page=1000` | Đúng 3 dòng, `total: 10` / kẹp còn 100 |
| Preflight từ `http://localhost:5173` / origin khác | Có `access-control-allow-origin` / không có |
| 404 với origin được phép | Có header CORS |
| Route admin: tạo role không `Content-Type` / user id sai / ban JSON hỏng | 415 / 400 JSON / 400 |
| Ban không body / có `{"duration":"1h"}` | 204 / 204 |
| `RATE_LIMIT_PER_MINUTE=5`, `TRUSTED_PROXY_HOPS=1`, 7 request từ `1.1.1.1` | 5 lần 200, rồi 429 |
| Client `2.2.2.2` | Bộ đếm riêng, 200 |
| `X-Forwarded-For: 9.9.9.9, 1.1.1.1` | Tính là `1.1.1.1`, 429 (giả IP bên trái không có tác dụng) |
| `/health`, `/ready` từ client bị chặn | Luôn 200 |
| Redis tạm dừng | Request đi qua, log `rate limit check timed out, request allowed` |

## 10. Hạn chế còn lại

- ~~Rate limit dùng cửa sổ cố định: sát ranh giới cửa sổ, client có thể gửi tới gấp đôi giới hạn.~~ Đã thay bằng Sliding Window Counter (mặc định) và Token Bucket ở Phase 4.5.
- ~~Lua script dùng tên key động, chỉ chạy với Redis đơn, không hỗ trợ Redis Cluster (giống cache RBAC).~~ Ghi sai: script rate limit chỉ dùng `KEYS[1]`, vốn đúng quy tắc Cluster. Chỉ script RBAC có vấn đề, đã sửa ở Phase 4.5.
- Không có header `RateLimit-Remaining` cho request còn trong giới hạn, chỉ có `Retry-After` khi bị chặn.
- Phân trang offset không giới hạn `page`; offset rất lớn làm Postgres quét nhiều dòng.
- ~~Khi Redis chậm, một request có thể chịu tới ba lần timeout 100 ms: revocation, cache quyền và rate limit.~~ Đã sửa ở Phase 4.5 bằng circuit breaker dùng chung và timeout 50 ms.
- Chưa có integration test tự động; bảng ở mục 9 làm thủ công.
- Khi kiểm tra, healthcheck của Postgres trong compose cũ báo healthy quá sớm (trong lúc image chạy init script), làm app kết nối thất bại một lần. Đã ghi lại để sửa ở Phase 7.
