# Phase 8: Xác thực cho production (email, Google, Apple, xóa tài khoản)

Tài liệu tóm tắt Phase 8: kết quả là gì, code nằm ở đâu, các luồng đăng ký và xóa tài khoản chạy thế nào, đã kiểm tra gì. Quyết định thiết kế nằm trong `docs/design.md`, mục 5. Hướng dẫn cho người làm app mobile: `template/docs/auth.md`.

## 1. Kết quả của Phase 8

- **Xác nhận email bắt buộc** (cả khi dev): email có mã 6 số và link; app mobile nhập mã qua `POST /verify`. Mẫu email tiếng Việt cho xác nhận, quên mật khẩu, đổi email, magic link.
- **Mailpit** làm SMTP khi dev: bắt mọi email, có giao diện và REST API (test e2e đọc mã từ đây).
- **Quên mật khẩu** bằng mã, như xác nhận.
- **Google** và **Apple**: cấu hình sẵn cho cả đăng nhập native (ID token từ SDK của hệ điều hành) lẫn chuyển hướng qua trình duyệt; tắt mặc định.
- Mật khẩu tối thiểu 8 ký tự; GoTrue ghi cùng `X-Request-Id` với app.
- **Xóa tài khoản** `DELETE /v1/auth/me` (framework): xóa user trong GoTrue, dữ liệu ở mọi module, role, ngắt realtime. Module khai báo dữ liệu cần xóa bằng `user_data_erasers`.
- Lộ trình đổi: 9 = push notification, 10 = deploy (kế hoạch đã duyệt nằm ở `docs/Phase_10_plan.md`).

Ngoài xóa tài khoản, mọi thứ đều là cấu hình của GoTrue: framework không phải viết lại đăng ký hay đăng nhập.

## 2. Cấu trúc code

```
crates/auth/src/
├── erase.rs               ← mới: trait UserDataEraser, SqlEraser, erase_sql()
├── gotrue.rs              # + delete_user (DELETE /admin/users/{id}, xóa hẳn)
└── service.rs             # + Auth::revoke_user
crates/rbac/src/
├── store.rs               # + is_last_superuser (khóa role superuser), delete_user_roles
└── service.rs             # + Rbac::invalidate_cache
crates/fw/src/
├── account.rs             ← mới: route DELETE /v1/auth/me, job fw.users.delete
├── module.rs              # + Module::user_data_erasers(ctx)
├── app.rs                 # ghép route, đăng ký job với erasers của mọi module
├── docs.rs, lib.rs        # OpenAPI; prelude: UserDataEraser, erase_sql
└── examples/minimal       # xóa greeting của user
template/
├── docker-compose.yml     # GoTrue: xác nhận email, SMTP, mẫu, Google, Apple; + mail-templates, mailpit
├── .env.example           # nhóm "Xác thực": AUTH_*, SMTP_*
├── docker/gotrue/templates/  ← mới: 4 mẫu email tiếng Việt
├── modules/notes/src/lib.rs  # + user_data_erasers: xóa note của user
└── docs/auth.md           ← mới
tests/e2e/
├── src/lib.rs             # + Mailpit (mail_text, mail_code), new_user xác nhận email
└── tests/                 # + email.rs, providers.rs, account.rs
```

`fw-auth` thêm phụ thuộc `sqlx` (cho `PgConnection` trong `UserDataEraser`). Trait nằm ở `fw-auth` thay vì `fw`, để crate khác của framework (push notification ở Phase 9) cài được mà không phụ thuộc vòng vào `fw`.

## 3. Thứ tự commit

| Commit | Nội dung |
|---|---|
| 8.1 | Quyết định vào `design.md`; lộ trình 8/9/10; kế hoạch deploy thành `Phase_10_plan.md` |
| 8.2 | Template: xác nhận email, Mailpit, mẫu email tiếng Việt, `mail-templates`, mật khẩu 8 ký tự, request id |
| 8.3 | Template: cấu hình Google và Apple (tắt mặc định) |
| 8.4 | Framework: xóa tài khoản, `UserDataEraser`, `erase_sql`, `Module::user_data_erasers` |
| 8.5 | Example xóa greeting của user |
| 8.6 | Template `notes` xóa note của user |
| 8.7 | e2e: user xác nhận email qua Mailpit; test email, provider, xóa tài khoản; sửa test 413 |
| 8.8 | `template/docs/auth.md`; cập nhật `built-in.md`, README, quickstart, `module.md`, `fw.md` |
| 8.9 | Tài liệu này |

## 4. Các luồng

### Đăng ký có xác nhận email

```mermaid
sequenceDiagram
    participant App as App mobile
    participant G as GoTrue
    participant T as mail-templates
    participant M as SMTP (Mailpit khi dev)
    App->>G: POST /signup {email, password}
    G->>T: GET /confirmation.html (mẫu)
    G->>M: "Mã xác nhận tài khoản": {{ .Token }} + {{ .ConfirmationURL }}
    G-->>App: 200, user, không có phiên
    App->>G: POST /token?grant_type=password → 400 email_not_confirmed
    App->>G: POST /verify {type: "signup", email, token}
    G-->>App: 200, access_token, refresh_token
```

Mẫu mặc định của GoTrue chỉ có link và bằng tiếng Anh, và GoTrue chỉ đọc mẫu riêng qua URL; vì vậy có service `mail-templates` (Caddy `file_server`, chỉ trong mạng nội bộ).

### Xóa tài khoản

```mermaid
sequenceDiagram
    participant App
    participant A as App server (fw)
    participant D as Postgres
    participant W as Worker
    participant G as GoTrue
    participant R as Redis
    App->>A: DELETE /v1/auth/me (Principal)
    A->>D: BEGIN; khóa role superuser; admin cuối cùng? → 409
    A->>D: INSERT job fw.users.delete (unique_key theo user); COMMIT
    A->>R: thu hồi mọi phiên của user
    A-->>App: 202
    W->>G: DELETE /admin/users/{id} (404 = đã xóa: tiếp tục)
    W->>D: BEGIN; UserDataEraser của mọi module; DELETE fw.user_roles; job ngắt realtime 3503; COMMIT
    W->>R: làm mới cache quyền
```

- Đẩy job trước, thu hồi sau: nếu đẩy job lỗi, user không bị khóa ngoài mà không có gì được lên lịch.
- Xóa GoTrue trước dữ liệu: tài khoản biến mất ngay; dữ liệu được xóa sau, có thử lại. Eraser của module lỗi mãi thì job `dead`, sửa rồi `jobs retry`.
- Kiểm tra "admin cuối cùng" khóa các role superuser như `remove_role`, nên hai admin xóa tài khoản cùng lúc không thể cùng qua.

### Google

```mermaid
flowchart LR
    subgraph native["Native (mobile)"]
        S["SDK Google<br/>Credential Manager / Google Sign-In"] -->|ID token| T["POST /token?grant_type=id_token<br/>{provider: google, id_token, nonce}"]
    end
    subgraph redirect["Chuyển hướng (trình duyệt)"]
        AU["GET /authorize?provider=google"] --> GG["accounts.google.com"] --> CB["{AUTH_EXTERNAL_URL}/callback"] --> RT["redirect_to (deep link)"]
    end
    T --> P["phiên GoTrue"]
    RT --> P
```

GoTrue chấp nhận ID token có `aud` thuộc `AUTH_GOOGLE_CLIENT_IDS` (danh sách). Native không cần secret; chuyển hướng cần secret và redirect URI.

## 5. Đã kiểm tra

**Bằng tay** với GoTrue v2.197, Mailpit v1.34.1, Postgres, Redis, Centrifugo thật:

| Tình huống | Kết quả |
|---|---|
| `/settings` | `email: true`, `google`/`apple: false`, `mailer_autoconfirm: false` |
| Đăng ký | 200, không có `access_token`; email tiếng Việt tới Mailpit, tiêu đề "Mã xác nhận tài khoản", có mã 6 số và link |
| Mật khẩu 7 ký tự | 422 `weak_password` "at least 8 characters" |
| Đăng nhập trước khi xác nhận | 400 `email_not_confirmed` |
| Mã đúng / dùng lại mã | Phiên đăng nhập / 403 `otp_expired` |
| Bấm link | 303 về `SITE_URL` kèm phiên; đăng nhập được |
| Quên mật khẩu | `/recover` → mã → `/verify recovery` → `PUT /user`; mật khẩu cũ `invalid_credentials`, mới đăng nhập được |
| `/recover` với email không tồn tại | 200, không gửi email |
| Bật Google (client giả) | `/settings` `google: true`; `/authorize` → 302 tới `accounts.google.com` đúng `client_id` và `redirect_uri=.../callback`; ID token giả → 400 `Bad ID token` |
| Xóa tài khoản (user có greeting, role `helper`, hai phiên) | 202; cả hai phiên 401 `session_revoked`; vài giây sau: đăng nhập `invalid_credentials`, greeting 404, role rỗng, `auth.users` không còn; jobs `fw.users.delete` và `fw.realtime.disconnect` `done` |
| Admin duy nhất xóa tài khoản | 409 `rbac.last_admin` |
| Đăng ký lại cùng email sau khi xóa | User mới, id mới |
| GoTrue tắt khi job chạy | Job `pending` với lỗi kết nối; bật GoTrue lại → lần thử thứ hai `done` |
| Lệnh trong README của dự án sinh ra (đăng ký, lấy mã từ Mailpit, CRUD note, xóa tài khoản) | Chạy đúng như viết; note của user bị xóa cùng tài khoản |

**Test e2e** (`bash scripts/e2e.sh`): 30 test, 10 mới, chạy hai lần liên tiếp đều qua.

| File | Mới | Kiểm tra |
|---|---|---|
| `email.rs` | 4 | Đăng ký cần mã (từ chối trước khi xác nhận, mã sai 403, mã đúng cho phiên dùng được với API, mã chỉ dùng một lần); link xác nhận (303, có phiên); quên mật khẩu; mật khẩu ngắn bị từ chối |
| `providers.rs` | 3 | `/settings`; chuyển hướng tới Google đúng client và callback; ID token giả bị từ chối |
| `account.rs` | 3 | Xóa tài khoản (hai phiên bị thu hồi, realtime đóng 3503, GoTrue xóa user, greeting 404, email đăng ký lại được); admin cuối cùng 409; không có token 401 |

Mọi test cũ giờ dùng user đã xác nhận email qua Mailpit. Kiểm tra rằng test bắt được lỗi thật: bỏ qua các eraser trong job → `deleting_an_account_removes_the_user_and_their_data` thất bại (greeting còn, `left: 200`); trả lại code thì qua.

**Sửa một test không ổn định** (`bad_bodies`, 413): gửi body 3 MB thì server trả 413 và đóng kết nối khi client còn đang gửi, client đôi khi nhận reset thay vì câu trả lời (2/3 lần chạy). Test giờ gửi đúng giới hạn + 1 byte: server đọc hết body rồi mới trả lời; 6/6 lần qua.

## 6. Hạn chế còn lại

- **Template trên `main` cần framework mới hơn `v0.1.0`**: module `notes` dùng `erase_sql`, chưa có ở `v0.1.0`. Dự án tạo bằng `--tag v0.1.0` vẫn đúng (template cũ); tạo từ `main` mà không đổi tag `fw` thì không biên dịch được. Cần phát hành tag mới (xem báo cáo cuối phase).
- Đăng nhập Google và Apple thật chưa thử: cần client ID của bạn và app thử trên máy thật.
- SMTP thật, SPF/DKIM, tên miền gửi email: làm ở Phase 10.
- `DELETE /v1/auth/me` chỉ cần access token, không hỏi lại mật khẩu. Token sống 5 phút và bị thu hồi khi logout, nhưng token bị lộ vẫn đủ để xóa tài khoản trong thời gian đó.
- Chưa có lệnh CLI hay route admin để xóa user khác (ví dụ khi nhận yêu cầu qua email); có thể thêm, dùng lại cùng job.
- Magic link và đổi email có mẫu tiếng Việt nhưng chưa có test e2e.
- Đổi mẫu email phải `docker compose restart auth`.
