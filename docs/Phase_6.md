# Phase 6: Realtime (`fw-realtime`, Centrifugo)

Tài liệu tóm tắt Phase 6: kết quả là gì, code nằm ở đâu, và một event đi qua những bước nào từ lúc module publish tới lúc client nhận. Các quyết định đã bàn trước khi code nằm trong `docs/design.md`, mục 9.

## 1. Kết quả của Phase 6

- Realtime là **tùy chọn**: không đặt `CENTRIFUGO_API_URL` thì tắt, không có route `/v1/realtime/*`, `ctx.realtime` không làm gì.
- Publish qua outbox: event được ghi vào `fw.jobs` trong cùng transaction với dữ liệu nghiệp vụ, job `fw.realtime.publish` gửi tới Centrifugo sau khi commit. Có thêm `publish_now` cho thông tin tạm thời.
- Envelope chung `{id, event, ts, data}`; `id` cũng là `idempotency_key` của Centrifugo nên lần thử lại không gửi trùng.
- Event quá `REALTIME_EVENT_TTL_SECS` mà chưa gửi được thì bị bỏ.
- Channel cá nhân `user:#<id>` được tự động subscribe qua claim `channels` của connection token.
- Module khai báo namespace (`Module::namespaces`) và policy subscribe (`Module::channel_policies`); route `/v1/realtime/subscribe-token` gọi policy rồi ký subscription token.
- Cấu hình Centrifugo được sinh từ code bằng `app realtime config`, nên namespace không lệch giữa app và Centrifugo.
- Logout ngắt kết nối bằng mã 3011 (thiết bị khác kết nối lại), ban bằng mã 3503 (không kết nối lại), qua trait `AuthHooks` của `fw-auth`.
- Client HTTP tới Centrifugo có timeout và circuit breaker riêng.

## 2. Cấu trúc code

```
crates/realtime/                         ← crate mới, không có migration
└── src/
    ├── lib.rs
    ├── config.rs             # RealtimeConfig: Option khi chưa đặt CENTRIFUGO_API_URL, kiểm tra secret
    ├── error.rs              # RealtimeError, SetupError → AppError
    ├── channel.rs            # Channel (namespace:id, user:#id), Event, envelope  (+ test)
    ├── namespace.rs          # Namespace, ChannelPolicy, Decision, Namespaces (registry)  (+ test)
    ├── centrifugo_config.rs  # sinh cấu hình Centrifugo dạng env hoặc JSON  (+ test)
    ├── client.rs             # CentrifugoClient: publish, broadcast, disconnect, unsubscribe, info  (+ test)
    ├── token.rs              # TokenSigner: connection token, subscription token  (+ test)
    ├── realtime.rs           # Realtime: handle cho module (publish, publish_many, notify_user, publish_now, unsubscribe)
    ├── jobs.rs               # fw.realtime.publish, fw.realtime.disconnect  (+ test)
    ├── hooks.rs              # DisconnectOnAuthEvents: cài AuthHooks
    └── routes.rs             # /v1/realtime/token, /v1/realtime/subscribe-token (+ OpenAPI)
crates/auth/src/hooks.rs      # trait AuthHooks (on_logout, on_ban)
crates/jobs/src/job.rs        # JobContext::created_at(), age() theo đồng hồ Postgres
crates/fw/src/
├── app.rs                    # dựng Realtime, kiểm tra namespace/policy, gắn route, job, hook
├── module.rs                 # Ctx.realtime, Module::namespaces(), Module::channel_policies(ctx)
├── cli.rs                    # app realtime config
└── lib.rs                    # fw::realtime, prelude: Channel, Event, Namespace, ChannelPolicy, Decision
```

```mermaid
flowchart LR
    config[config.rs] --> client[client.rs]
    config --> token[token.rs]
    channel[channel.rs] --> namespace[namespace.rs]
    namespace --> cfg[centrifugo_config.rs]
    client --> realtime[realtime.rs]
    token --> realtime
    channel --> realtime
    realtime --> jobs[jobs.rs]
    jobs --> hooks[hooks.rs]
    realtime --> routes[routes.rs]
    namespace --> routes
```

`fw-realtime` phụ thuộc `fw-kernel`, `fw-auth`, `fw-rbac`, `fw-http`, `fw-jobs`. Chiều ngược lại không có: `fw-auth` chỉ biết trait `AuthHooks`, crate `fw` nối hook của realtime vào `Auth`.

## 3. Thứ tự commit

| Commit | Nội dung |
|---|---|
| 6.1 | Ghi các quyết định đã bàn vào `design.md` |
| 6.2 | `AuthHooks` (`on_logout`, `on_ban`) trong `fw-auth` |
| 6.3 | `JobContext::created_at()` và `age()` (đồng hồ Postgres) |
| 6.4 | Manifest `fw-realtime`, `RealtimeConfig` |
| 6.5 | `Channel`, `Event`, envelope |
| 6.6 | `Namespace`, `ChannelPolicy`, `Decision`, registry, bộ sinh cấu hình Centrifugo |
| 6.7 | `CentrifugoClient` với circuit breaker |
| 6.8 | `TokenSigner` |
| 6.9 | `Realtime`, job publish và disconnect, hook logout/ban |
| 6.10 | Route token và subscribe-token (+ OpenAPI) |
| 6.11 | Nối vào crate `fw`: `Ctx.realtime`, `Module::namespaces/channel_policies`, route, job, hook |
| 6.12 | Lệnh `app realtime config` |
| 6.13 | Ví dụ publish `greetings.created` lên `greetings:feed` và báo cho tác giả |
| 6.14 | Cập nhật `design.md` và `Phase_2.md` |
| 6.15 | Tài liệu này |

## 4. Kết nối và subscribe

```mermaid
sequenceDiagram
    participant C as Client (centrifuge-js)
    participant A as API
    participant P as Policy của module
    participant F as Centrifugo
    C->>A: POST /v1/realtime/token (Bearer JWT GoTrue)
    A-->>C: token {sub, aud=centrifugo, iss=app, exp=+300s, channels=[user:#id]}
    C->>F: connect(token)
    F-->>C: connected, đã subscribe user:#id
    C->>A: POST /v1/realtime/subscribe-token {channel: "greetings:feed"}
    A->>A: kiểm tra định dạng channel (sai → 400)
    A->>P: policy của namespace "greetings" (không có policy → 403)
    P-->>A: Decision (từ chối → 403)
    A-->>C: token {sub, channel, aud, iss, exp=+300s}
    C->>F: subscribe(channel, token)
```

- Hai token được ký HS256 bằng `CENTRIFUGO_TOKEN_SECRET`, có `aud` và `iss` để Centrifugo không nhận token của dịch vụ khác.
- SDK xin token mới trước khi hết hạn. Mỗi lần xin subscription token, policy được gọi lại, nên user mất quyền bị ngắt trong tối đa 300 giây; cần ngắt ngay thì gọi `ctx.realtime.unsubscribe(user_id, &channel)`.

## 5. Một event đi từ module tới client

```mermaid
sequenceDiagram
    participant H as Handler HTTP
    participant D as PostgreSQL
    participant W as Worker
    participant F as Centrifugo
    participant C as Client
    H->>D: BEGIN; INSERT dữ liệu; INSERT fw.jobs (fw.realtime.publish, id=UUID v7); COMMIT
    W->>D: nhận job (ưu tiên −5)
    alt realtime tắt
        W->>D: done, không gửi gì
    else tuổi job > REALTIME_EVENT_TTL_SECS
        W->>D: done, log "realtime event expired before delivery, dropped"
    else
        W->>F: publish/broadcast {id, event, ts=created_at, data}, idempotency_key=id
        alt thành công
            F-->>C: publication
            W->>D: done
        else lỗi tạm thời (mạng, 5xx, 100, 111, temporary, breaker mở)
            W->>D: pending, thử lại sau 1s, 2s, 4s, 8s
        else lỗi do dữ liệu (102 unknown channel, 107 bad request)
            W->>D: dead
        end
    end
```

Điểm chính:
- Event chỉ được gửi khi transaction commit; rollback thì không có event.
- `ts` là thời điểm tạo job theo đồng hồ Postgres, nên cả `ts` lẫn tuổi event không phụ thuộc đồng hồ của từng instance.
- `broadcast` tới nhiều channel: một channel lỗi tạm thời thì thử lại cả job; channel đã nhận rồi không nhận lại nhờ `idempotency_key`.
- Không đảm bảo thứ tự. Client coi event là tín hiệu, tải lại qua REST khi cần.

### Viết code publish

Ví dụ đầy đủ: `crates/fw/examples/minimal/main.rs`.

```rust
impl Module for GreetingsModule {
    fn namespaces(&self) -> Vec<Namespace> {
        vec![Namespace::new("greetings")]
    }
    fn channel_policies(&self, _ctx: &Ctx) -> Vec<ChannelPolicy> {
        vec![ChannelPolicy::new("greetings", |_principal, channel| async move {
            Ok((channel.id() == FEED).into())          // bool → Decision
        })]
    }
}

// Handler tạo greeting
let mut tx = s.db.begin().await?;
let row = /* INSERT ... */;
let event = Event::new("greetings.created", json!({ "id": row.id, "text": row.text }))?;
s.realtime.publish(&mut tx, &Channel::new("greetings", FEED)?, event).await?;
tx.commit().await?;

// Trong job: báo riêng cho tác giả, cùng transaction với UPDATE
state.realtime.notify_user(&mut tx, author_id, event).await.map_err(JobError::retry)?;
```

## 6. Logout và ban

```mermaid
sequenceDiagram
    participant U as Thiết bị 1
    participant U2 as Thiết bị 2
    participant A as API
    participant D as PostgreSQL
    participant W as Worker
    participant F as Centrifugo
    U->>A: POST /v1/auth/logout
    A->>A: thu hồi session (Redis), GoTrue logout
    A->>D: AuthHooks::on_logout → INSERT fw.realtime.disconnect (ưu tiên −10)
    A-->>U: 204
    W->>F: disconnect(user, 3011)
    F-->>U: close 3011
    F-->>U2: close 3011
    U->>A: POST /v1/realtime/token → 401 session_revoked, dừng
    U2->>A: POST /v1/realtime/token → 200, kết nối lại
```

Ban giống vậy nhưng dùng mã 3503, client không kết nối lại, và mọi token của user bị từ chối. Disconnect đi qua job nên Centrifugo lỗi không làm logout thất bại.

## 7. Chạy và vận hành

```
app realtime config                    # biến môi trường cho Centrifugo, không có secret
app realtime config --format json      # config.json
app realtime config --include-secrets  # thêm CENTRIFUGO_TOKEN_SECRET và CENTRIFUGO_API_KEY
```

Ví dụ với app mẫu:

```
CENTRIFUGO_CLIENT_TOKEN_AUDIENCE=centrifugo
CENTRIFUGO_CLIENT_TOKEN_ISSUER=minimal
# CENTRIFUGO_CLIENT_ALLOWED_ORIGINS not set: CORS_ALLOWED_ORIGINS is empty
CENTRIFUGO_CHANNEL_NAMESPACES=[{"allow_user_limited_channels":true,"name":"user","publication_data_format":"json_object"},{"name":"greetings","publication_data_format":"json_object"}]
```

Lệnh này không cần DB, Redis hay GoTrue. Kết quả dạng env dùng trực tiếp được với `docker run --env-file` hoặc `env_file` của Compose.

## 8. Đã kiểm tra

**Unit test** (13 test trong `fw-realtime`): tạo và đọc tên channel, từ chối channel sai, envelope, tùy chọn namespace, kiểm tra registry (tên sai, trùng tên, namespace `user`, policy trỏ tới namespace chưa khai báo, hai policy cho một namespace), sinh cấu hình dạng env và JSON có và không có secret, đọc lỗi của Centrifugo, phân loại lỗi tạm thời và lỗi do dữ liệu, chỉ lỗi hạ tầng mới tính cho breaker, claim của hai loại token, backoff ngắn.

**Chạy thật** với Postgres 18, GoTrue v2.197, Redis 8.6.4 và Centrifugo v6.8.1 trong container tạm (đã xóa sau khi xong). Centrifugo chạy bằng biến môi trường sinh từ `app realtime config --include-secrets`. Client WebSocket là một script Node dùng giao thức JSON của Centrifugo, có kết nối lại như SDK với mã 3000–3499. Hai route thử (`/tmp/now`, `/tmp/unsub/{user}`) được thêm tạm vào ví dụ và gỡ trước khi commit.

| Tình huống | Kết quả |
|---|---|
| `POST /v1/realtime/token` | 200, claim `aud=centrifugo`, `iss=minimal`, `exp` +300s, `channels=["user:#<id>"]` |
| Kết nối WebSocket | Đã subscribe `user:#<id>` ngay khi kết nối, không cần gọi subscribe |
| Subscribe token `greetings:feed` / `user:#<chính mình>` | 200 |
| `greetings:x` / `user:#<người khác>` / `nope:feed` (namespace không có) | 403 `forbidden` |
| `bad channel` / `greetings` (thiếu id) | 400 `bad_request` |
| Không có Bearer | 401 `unauthorized` |
| Alice tạo greeting, 3 client (Alice 2 thiết bị, Bob) | Cả 3 nhận `greetings.created` trên `greetings:feed` sau khoảng 0,4 giây; chỉ 2 thiết bị của Alice nhận `greetings.announced` trên `user:#<alice>` |
| `publish_now` | Mọi subscriber nhận ngay, không có job |
| `unsubscribe(bob, greetings:feed)` | Bob nhận unsubscribe mã 2000, không nhận event tiếp theo; Alice vẫn nhận |
| Alice logout trên thiết bị 1 | Cả hai thiết bị bị đóng với 3011; thiết bị 1 xin token bị 401 `session_revoked` và dừng; thiết bị 2 kết nối lại và subscribe lại trong 0,4 giây |
| Admin ban Bob | Bob bị đóng với 3503, không kết nối lại; xin token bị 401 |
| Tắt Centrifugo 7 giây khi tạo greeting | Job lỗi `Connection refused`, breaker mở sau 5 lỗi (`Centrifugo circuit breaker open`), lỗi tiếp theo trả ngay `breaker open`; bật lại thì breaker đóng, 2 job `done` ở lượt 5 |
| `REALTIME_EVENT_TTL_SECS=3`, tắt Centrifugo 10 giây | Sau 3–4 giây: `realtime event expired before delivery, dropped`, job `done`, không gửi gì |
| Job publish còn `pending`, khởi động lại không có `CENTRIFUGO_API_URL` | Log `realtime disabled`, 2 job còn sót chạy xong (`done`) |
| Realtime tắt | `/v1/realtime/*` 404; OpenAPI không có route realtime (khi bật thì có); tạo greeting 201, không tạo job realtime; không có log lỗi |
| `app realtime config` không có hạ tầng | In cấu hình, không kết nối DB hay Redis |

## 9. Hạn chế còn lại

- Không đảm bảo thứ tự event; client phải coi event là tín hiệu.
- ~~Job publish có 5 lượt (tổng khoảng 15 giây chờ), Centrifugo sập lâu hơn thì event chuyển `dead` trước TTL.~~ **Đã sửa ở Phase 7.2**: số lượt tính theo `REALTIME_EVENT_TTL_SECS` (60 giây → 13 lượt), event luôn được thử đủ TTL rồi mới bị bỏ. Job disconnect có 10 lượt (khoảng 55 giây); Centrifugo sập lâu hơn thì kết nối cũ sống tới lúc connection token hết hạn (tối đa 300 giây) rồi xin token mới bị 401.
- Event đi qua hàng đợi chờ tối đa `JOBS_POLL_INTERVAL_MS` (500 ms) mới được gửi.
- Không hỗ trợ người chưa đăng nhập; sẽ thêm bằng `Namespace::public()`.
- Framework không tự unsubscribe khi RBAC đổi; mất quyền có hiệu lực khi subscription token hết hạn hoặc khi module gọi `unsubscribe`.
- Chưa có API cho presence và history (chỉ bật được bằng option namespace).
- `CENTRIFUGO_CLIENT_ALLOWED_ORIGINS` lấy từ `CORS_ALLOWED_ORIGINS`; để trống thì Centrifugo không có danh sách origin, nên trang web ở origin khác Centrifugo không kết nối được (client không gửi `Origin`, như script Node khi kiểm tra, thì luôn được). Phase 7 đặt giá trị này trong `.env.example`.
- `/ready` không kiểm tra Centrifugo (cố ý); sự cố chỉ thấy qua log `warn`.
- Chưa có integration test tự động; bảng ở mục 8 làm thủ công.
