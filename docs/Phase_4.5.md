# Phase 4.5: Redis guard và thuật toán rate limit

Phase 4.5 sửa ba hạn chế của Phase 3 và Phase 4. Lý do chi tiết nằm trong `docs/design.md`, mục 4 (Redis), mục 6 (cache quyền) và mục 7 (rate limit).

| Hạn chế cũ | Cách sửa |
|---|---|
| Rate limit cửa sổ cố định, sát ranh giới cho phép gấp đôi giới hạn | Sliding Window Counter làm mặc định, Token Bucket (GCRA) tùy chọn, bỏ Fixed Window |
| Script cache quyền ghép tên key từ `ARGV`, không theo quy tắc Redis Cluster | Bỏ Lua, dùng hai lệnh `GET`; mọi script còn lại chỉ dùng một key qua `KEYS` |
| Redis treo thì mỗi request chờ tới ba lần timeout 100 ms (khoảng 300 ms) | `RedisGuard`: timeout chung 50 ms và circuit breaker dùng chung |

Phạm vi hỗ trợ Redis không đổi: một endpoint, chạy đơn hoặc managed ở chế độ không cluster. Key và script đã theo quy tắc Cluster, nên sau này chuyển sang Cluster chỉ cần đổi loại kết nối.

## 1. Cấu trúc code

```
crates/
├── kernel/src/
│   ├── breaker.rs        # Breaker: máy trạng thái Closed/Open/HalfOpen (+ test)   ← mới
│   ├── redis.rs          # RedisGuard, GuardError                                ← thêm
│   └── config.rs         # REDIS_GUARD_TIMEOUT_MS, REDIS_BREAKER_*
├── auth/src/
│   ├── revocation.rs     # RedisRevocationStore dùng RedisGuard, pipeline 2 EXISTS
│   ├── service.rs        # bỏ timeout riêng
│   └── config.rs         # bỏ AUTH_REVOCATION_TIMEOUT_MS
├── rbac/src/
│   ├── service.rs        # bỏ Lua, 2 GET, ghi nhớ lần tăng epoch bị lỡ
│   └── config.rs         # bỏ RBAC_CACHE_TIMEOUT_MS
├── http/src/
│   ├── rate_limit.rs     # Quota, Sliding Window, Token Bucket (GCRA)
│   ├── config.rs         # RATE_LIMIT_BURST, bỏ RATE_LIMIT_TIMEOUT_MS
│   └── layers.rs         # giới hạn toàn cục dùng Quota
└── fw/src/
    ├── app.rs            # tạo một RedisGuard, truyền cho 3 thành phần
    └── module.rs         # Ctx.redis_guard
```

## 2. Thứ tự commit

| Commit | Nội dung |
|---|---|
| 4.5.1 | Máy trạng thái circuit breaker (thuần, có test với đồng hồ giả) |
| 4.5.2 | `RedisGuard` và cấu hình |
| 4.5.3 | Revocation đi qua guard, `Ctx.redis_guard` |
| 4.5.4 | Cache quyền bỏ Lua, đi qua guard, thử lại lần tăng epoch bị lỡ |
| 4.5.5 | Rate limit Sliding Window Counter, kiểu `Quota` |
| 4.5.6 | Token Bucket (GCRA) qua `.burst(n)` và `RATE_LIMIT_BURST` |
| 4.5.7 | Ví dụ dùng Token Bucket cho việc tạo greeting |
| 4.5.8 | Cập nhật `design.md` |
| 4.5.9 | Ghi chú các hạn chế đã sửa trong `Phase_3.md`, `Phase_4.md`; sửa ghi chú sai về Cluster |

## 3. `RedisGuard`

```mermaid
stateDiagram-v2
    [*] --> Closed
    Closed --> Open: 5 lỗi hạ tầng liên tiếp
    Open --> HalfOpen: sau 5 giây
    HalfOpen --> Closed: lệnh thử thành công
    HalfOpen --> Open: lệnh thử thất bại
```

```rust
// Mọi lệnh Redis có phương án dự phòng đi qua guard:
let result = guard
    .run(|mut conn| async move { redis::cmd("GET").arg(key).query_async(&mut conn).await })
    .await;
match result {
    Ok(value) => { /* dùng giá trị */ }
    Err(GuardError::Open) => { /* breaker mở: dự phòng ngay, log debug */ }
    Err(e) => { /* timeout hoặc lỗi: dự phòng, log warn */ }
}
```

- Một guard duy nhất cho cả app, dùng chung giữa revocation, cache quyền và rate limit. Module có cache riêng cũng dùng được qua `ctx.redis_guard`.
- Chỉ lỗi hạ tầng (timeout, I/O, kết nối bị từ chối hoặc đứt) mới tính vào bộ đếm. Lỗi lệnh như `WRONGTYPE` không mở breaker.
- `Breaker` tách riêng khỏi Redis và nhận thời gian qua tham số, nên được test bằng đồng hồ giả: mở sau đúng N lỗi liên tiếp, một lần thành công đặt lại bộ đếm, chỉ một lệnh thử mỗi lần, thử thành công thì đóng, thử thất bại thì mở lại.

Phương án dự phòng của từng thành phần:

| Thành phần | Khi Redis lỗi, chậm hoặc breaker mở |
|---|---|
| Revocation | `AUTH_REVOCATION_FAIL_MODE=open`: cho qua; `closed`: 503 |
| Cache quyền | Đọc thẳng DB |
| Rate limit | Cho request đi qua |
| Logout, ban (ghi revocation) | 503, không bao giờ báo thành công giả |

### Ngưỡng mặc định

| Biến | Mặc định | Lý do |
|---|---|---|
| `REDIS_GUARD_TIMEOUT_MS` | `50` | Redis cùng mạng trả lời dưới 5 ms; 50 ms dư gấp 10 lần |
| `REDIS_BREAKER_FAILURES` | `5` | Một request gọi tới 3 lệnh Redis. Ngưỡng 3 khiến một trục trặc thoáng qua của một request đã mở breaker (kéo theo 5 giây fail-open cho revocation). Ngưỡng 5 cần ít nhất 2 request lỗi liên tiếp |
| `REDIS_BREAKER_COOLDOWN_SECS` | `5` | Mỗi lần thử chỉ tốn một lệnh và tối đa 50 ms; Redis sống lại thì tối đa 5 giây là hệ thống bình thường |

## 4. Cache quyền

```mermaid
sequenceDiagram
    participant R as Rbac::access
    participant G as RedisGuard
    participant D as PostgreSQL
    R->>R: có lần tăng epoch bị lỡ? → thử INCR; vẫn lỗi thì đọc DB
    R->>G: GET fw:rbac:epoch, rồi GET fw:rbac:access:<epoch>:<uid>
    alt có cache
        G-->>R: UserAccess
    else không có / lỗi / breaker mở
        R->>D: đọc quyền
        R->>G: SET ... EX 60 (nếu đọc được epoch)
    end
```

**Lần tăng epoch bị lỡ.** Trước Phase 4.5, nếu Redis lỗi đúng lúc admin đổi quyền, lệnh `INCR` thất bại và mục cache cũ được dùng tiếp khi Redis sống lại, tới khi hết TTL. Giờ instance đó ghi nhớ lần tăng bị lỡ, bỏ qua cache và thử `INCR` ở mỗi lần kiểm tra quyền tiếp theo. Instance khác không biết lần tăng bị lỡ, nên vẫn có thể dùng mục cũ tối đa tới khi hết TTL.

## 5. Rate limit

```rust
Quota::per_minute(60)             // Sliding Window: khoảng 60 request trong 60 giây gần nhất
Quota::per_minute(60).burst(10)   // Token Bucket: dồn tối đa 10, sau đó trung bình 1/giây

RateLimit::per_minute("greetings.read", 120).apply(router)          // theo IP, Sliding Window
RateLimit::per_minute("api.import", 60).burst(10).apply(router)      // theo IP, Token Bucket
limiter.check("greetings.create", user_id, Quota::per_minute(10).burst(3)).await?;
```

Biến cho giới hạn toàn cục: `RATE_LIMIT_PER_MINUTE` (0 = tắt), `RATE_LIMIT_BURST` (0 = Sliding Window).

### Sliding Window Counter

```
cửa sổ trước (đếm p)        cửa sổ hiện tại (đếm c)
|──────────────────────|──────────────────────|
            ◀──────── 60 giây gần nhất ────────▶
                        ▲ now, đã qua 30% cửa sổ hiện tại

ước lượng = p × 0,7 + c        cho qua nếu ước lượng + 1 ≤ giới hạn
```

- Key: một hash `fw:rl:sw:<bucket>:<key>` gồm chỉ số cửa sổ `w`, số đếm `c`, số đếm cửa sổ trước `p`; sống 2 cửa sổ.
- Request bị từ chối không được đếm.
- `Retry-After` là lúc ước lượng giảm đủ. Nếu cửa sổ hiện tại đã đầy, số đếm của nó còn tính sang cửa sổ sau, nên thời gian chờ có thể dài hơn một cửa sổ (đo được 72 giây cho giới hạn 5/phút).

### Token Bucket (GCRA)

```
interval = window / limit         (ví dụ 60 s / 60 = 1 s)
tat      = thời điểm dự kiến của request kế tiếp (lưu trong Redis)

cho qua nếu  now ≥ tat + interval − burst × interval
khi cho qua: tat = max(tat, now) + interval
```

- Key: `fw:rl:tb:<bucket>:<key>` chứa một số, hết hạn khi bucket đầy lại.
- Không cần tiến trình nạp token; `Retry-After` chính xác tới lúc có token.

Cả hai script lấy thời gian từ lệnh `TIME` của Redis và chỉ dùng một key qua `KEYS`. Thuật toán nằm trong tên key, nên đổi thuật toán của một bucket không gặp giá trị sai kiểu.

## 6. Thay đổi API và biến môi trường

| Trước | Sau |
|---|---|
| `limiter.check(bucket, key, 10, Duration::from_secs(60))` | `limiter.check(bucket, key, Quota::per_minute(10))` |
| `RateLimit::new(bucket, limit, window)` | `RateLimit::new(bucket, quota)`; `per_minute` giữ nguyên |
| `RateLimiter::new(conn, timeout)` | `RateLimiter::new(guard)` |
| `RedisRevocationStore::new(conn)` | `RedisRevocationStore::new(guard)` |
| `Rbac::new(db, conn, config)` | `Rbac::new(db, guard, config)` |
| `AUTH_REVOCATION_TIMEOUT_MS`, `RBAC_CACHE_TIMEOUT_MS`, `RATE_LIMIT_TIMEOUT_MS` | Bỏ, thay bằng `REDIS_GUARD_TIMEOUT_MS` |
| | Mới: `REDIS_BREAKER_FAILURES`, `REDIS_BREAKER_COOLDOWN_SECS`, `RATE_LIMIT_BURST` |
| `Ctx` | Thêm `redis_guard` |

Key Redis của rate limit đổi từ `fw:rl:<bucket>:<key>` sang `fw:rl:sw:...` và `fw:rl:tb:...`. Key cũ tự hết hạn trong một phút.

## 7. Đã kiểm tra

**Unit test**: 3 test mới cho máy trạng thái breaker.

**Script trên Redis 8.6 thật** (gọi thẳng `EVALSHA`):

| Tình huống | Kết quả |
|---|---|
| Sliding Window 5 / 2 giây, 7 request trong một cửa sổ | 5 cho qua, 2 bị từ chối với thời gian chờ |
| Đầu cửa sổ kế tiếp (cửa sổ trước đầy, trọng số gần 1) | Bị từ chối; Fixed Window cũ sẽ cho qua (lỗ hổng gấp đôi) |
| Giữa cửa sổ kế tiếp (ước lượng 2,5) | 3 request tiếp theo cho qua |
| Token Bucket burst 3, 1 token/giây, 5 request cùng lúc | 3 cho qua, 2 bị từ chối |
| Sau 1 giây | 1 cho qua, request kế tiếp bị từ chối |
| Sau 3 giây không gửi | Bucket đầy lại: 3 cho qua |

**Chạy thật** với Postgres 18, GoTrue v2.197 và Redis 8.6 trong container tạm (đã xóa sau khi xong):

| Tình huống | Kết quả |
|---|---|
| Redis bình thường | `/v1/auth/me/access` khoảng 3 ms |
| Redis treo (`docker pause`), 8 request liên tiếp | 106 ms, 110 ms, 64 ms, rồi 9 ms, 3 ms, 3 ms...; log `redis circuit breaker opened` một lần |
| Sau 5 giây, Redis vẫn treo | Một lệnh thử tốn khoảng 57 ms, log `redis probe failed`, các request sau lại khoảng 6 ms |
| Redis sống lại, sau 5 giây | Log `redis circuit breaker closed`, trở lại khoảng 5 ms |
| `AUTH_REVOCATION_FAIL_MODE=closed`, Redis treo | 3 request đầu 503 sau khoảng 108 ms, các request sau 503 trong khoảng 4 ms |
| Alice có quyền tạo (đã cache) → Redis treo → admin bỏ `greetings:create` của `member` | Admin nhận 200, log `cannot invalidate rbac cache`; Alice bị 403 (đọc DB) |
| Redis sống lại, Alice tạo tiếp | 403: mục cache cũ không được dùng; log `pending rbac cache invalidation done`, epoch tăng |
| Tạo greeting theo user (`per_minute(10).burst(3)`), 5 lần liên tiếp | 201, 201, 201, 429, 429 với `Retry-After: 6`; sau 6 giây được thêm đúng 1 lần |
| Giới hạn toàn cục 5/phút (Sliding Window), 7 request | 5 lần 200, rồi 429 với `Retry-After: 72`; `/health` không bị chặn |
| Key Redis | `fw:rl:sw:global:127.0.0.1` dạng hash `{w, c: 5, p: 0}` |

## 8. Hạn chế còn lại

- Sentinel và Redis Cluster chưa hỗ trợ (cần đổi `ConnectionManager` sang client tương ứng); key và script đã sẵn sàng cho Cluster.
- Sliding Window là ước lượng: lưu lượng thật có thể lệch nhẹ so với giới hạn khi request của cửa sổ trước dồn vào cuối cửa sổ.
- Một instance bỏ lỡ lần tăng epoch thì instance khác vẫn có thể dùng cache cũ tới khi hết TTL (mặc định 60 giây).
- Khi breaker mở, mọi lần kiểm tra quyền đọc DB, nên tải DB tăng trong thời gian Redis lỗi.
- Breaker nằm trong từng process: mỗi instance tự phát hiện Redis lỗi, không chia sẻ trạng thái với nhau.
- Chưa có integration test tự động; bảng ở mục 7 làm thủ công.
