# Phase 8: Xác thực cho production (email, Google, Apple, xóa tài khoản)

Tài liệu tóm tắt Phase 8: kết quả là gì, code nằm ở đâu, các luồng đăng ký và xóa tài khoản chạy thế nào, đã kiểm tra gì, và **hướng dẫn đăng ký đăng nhập Google trên Google Cloud Console** (mục 7). Quyết định thiết kế nằm trong `docs/design.md`, mục 5. Hướng dẫn cho người làm app mobile: `template/docs/auth.md`.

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
| 8.10 | Hướng dẫn đăng ký Google từng bước (mục 7, và `template/docs/auth.md` mục 5) |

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
- Đăng nhập Google và Apple thật chưa thử: cần client ID của bạn (mục 7) và app thử trên máy thật. Có thể thử Google trước bằng trình duyệt (mục 7.7).
- SMTP thật, SPF/DKIM, tên miền gửi email: làm ở Phase 10.
- `DELETE /v1/auth/me` chỉ cần access token, không hỏi lại mật khẩu. Token sống 5 phút và bị thu hồi khi logout, nhưng token bị lộ vẫn đủ để xóa tài khoản trong thời gian đó.
- Chưa có lệnh CLI hay route admin để xóa user khác (ví dụ khi nhận yêu cầu qua email); có thể thêm, dùng lại cùng job.
- Magic link và đổi email có mẫu tiếng Việt nhưng chưa có test e2e.
- Đổi mẫu email phải `docker compose restart auth`.

## 7. Hướng dẫn: đăng ký đăng nhập Google (Google Cloud Console)

Bản này giống hệt `template/docs/auth.md`, mục 5 (dự án sinh ra có file đó ở `docs/auth.md`). Google chỉ cấp ID token cho app đã đăng ký: phải có một **project trên Google Cloud** và các **OAuth client** trong đó. Không tốn phí. Giao diện Google đổi theo thời gian; tên menu dưới đây theo tài liệu Google hiện tại (khu vực **Google Auth Platform**: Branding, Audience, Clients).

**Kết quả cần có:**

| Thứ | Dùng ở đâu |
|---|---|
| Client ID loại **Web application** (+ client secret) | Server: `AUTH_GOOGLE_CLIENT_IDS`, `AUTH_GOOGLE_SECRET`. App Android: `serverClientId` |
| Client ID loại **Android** (package + SHA-1) | Không ghi vào đâu cả: Google dùng nó để nhận ra app Android là thật |
| Client ID loại **iOS** (bundle ID) | Server: `AUTH_GOOGLE_CLIENT_IDS`. App iOS: `GIDClientID`, URL scheme |

### 7.1 Bước 1: chọn project

- **Đã làm push notification** (Phase 9, `docs/Phase_9.md` mục 7): project Firebase **chính là** một project Google Cloud. Mở https://console.cloud.google.com, chọn project đó ở ô chọn project trên cùng. Dùng chung một project cho push và đăng nhập là bình thường.
- Chưa có: https://console.cloud.google.com → ô chọn project → **New project** → đặt tên (ví dụ `shop-api`) → **Create**.

Nên tách project dev và production, như push (Phase 9).

### 7.2 Bước 2: màn hình đồng ý (Branding, Audience)

1. Menu ☰ → **APIs & Services** → **OAuth consent screen** (Google chuyển sang **Google Auth Platform**). Lần đầu: **Get started**.
2. **App information**: tên app (người dùng thấy khi đăng nhập; không được chứa chữ "Google"), **User support email**.
3. **Audience**: chọn **External** (mọi tài khoản Google). Internal chỉ dành cho tổ chức Google Workspace.
4. **Contact information**: email nhận thông báo của Google → đồng ý điều khoản → **Create**.
5. **Data Access**: không cần thêm gì. Đăng nhập chỉ dùng `openid`, `email`, `profile`, là các scope cơ bản.

Trạng thái **Testing** hay **In production** (trang **Audience**):
- Chỉ dùng `openid`, `email`, `profile` thì ở cả hai trạng thái, **mọi** tài khoản Google đăng nhập được, không cần thêm "test users", không có màn hình cảnh báo app chưa xác minh.
- Khi phát hành app, bấm **Publish app**. Muốn màn hình đăng nhập hiện **tên và logo** của app: trang **Branding** cần trang chủ, chính sách quyền riêng tư, điều khoản trên domain của bạn (thêm domain vào **Authorized domains**), rồi **Verify branding**. Không làm thì Google chỉ hiện tên domain.

### 7.3 Bước 3: client Web application

1. **Google Auth Platform** → **Clients** → **Create client** → Application type **Web application**, tên `shop-api server`.
2. **Authorized redirect URIs** → **Add URI** (chỉ cần cho đăng nhập qua trình duyệt):
   - Dev: `http://localhost:9999/callback`
   - Production: `https://api.example.com/auth/v1/callback`

   Phải đúng `{AUTH_EXTERNAL_URL}/callback`. Google chỉ nhận `https`, trừ `localhost`.
3. **Create** → hộp thoại hiện **Client ID** (`123-abc.apps.googleusercontent.com`) và **Client secret** (`GOCSPX-...`). Chép cả hai; secret xem lại được trong trang của client.

Thay đổi redirect URI có thể mất từ 5 phút tới vài giờ mới có hiệu lực.

### 7.4 Bước 4: client Android

1. Lấy **SHA-1** của khóa ký app:
   - Bản debug (máy dev): `keytool -list -v -keystore ~/.android/debug.keystore -alias androiddebugkey -storepass android | grep SHA1`
   - Bản phát hành qua Google Play: Play Console → app → **Test and release → App integrity → App signing**: dùng SHA-1 của **App signing key certificate** (khóa của Google, không phải khóa upload của bạn).
2. **Clients** → **Create client** → **Android** → **Package name** = `applicationId` của app (ví dụ `com.example.shopapi`), **SHA-1** vừa lấy → **Create**.
3. Mỗi SHA-1 một client: bản debug và bản phát hành là hai client Android khác nhau (cùng package name).

Client Android không có secret và không cần ghi Client ID vào đâu. Google kiểm tra package và chữ ký của app khi app xin ID token; thiếu client này thì Android báo lỗi (thường là `DEVELOPER_ERROR` hoặc "no credentials available").

### 7.5 Bước 5: client iOS

1. **Clients** → **Create client** → **iOS** → **Bundle ID** đúng với Xcode (ví dụ `com.example.shopapi`); Team ID (10 ký tự, trang Apple Developer) nên điền → **Create**.
2. Chép **Client ID** (`456-def.apps.googleusercontent.com`) và **iOS URL scheme** (dạng `com.googleusercontent.apps.456-def`) Google hiện ra.

### 7.6 Bước 6: cấu hình server

`.env` của dự án:

```
AUTH_GOOGLE_ENABLED=true
# Web và iOS. ID token từ Android có aud = client Web; từ iOS có aud = client iOS
AUTH_GOOGLE_CLIENT_IDS=123-abc.apps.googleusercontent.com,456-def.apps.googleusercontent.com
# Chỉ cần cho đăng nhập qua trình duyệt
AUTH_GOOGLE_SECRET=GOCSPX-...
AUTH_URI_ALLOW_LIST=myapp://auth-callback
```

`AUTH_GOOGLE_SECRET` là bí mật: chỉ nằm trong `.env` (không commit). Rồi:

```sh
docker compose up -d auth
curl -s http://127.0.0.1:9999/settings | jq .external.google      # true
```

### 7.7 Bước 7: thử ngay bằng trình duyệt (chưa cần app mobile)

1. Mở trên trình duyệt của máy dev: `http://localhost:9999/authorize?provider=google`
2. Chọn tài khoản Google. Google chuyển về GoTrue, GoTrue chuyển về `AUTH_SITE_URL` (`http://localhost:5173`). Khi dev không có gì chạy ở đó, trình duyệt báo lỗi kết nối; **thanh địa chỉ** vẫn có `#access_token=eyJ...&refresh_token=...`.
3. Chép giá trị `access_token` rồi gọi API:
   ```sh
   TOKEN=eyJ...
   curl -s http://127.0.0.1:3000/v1/auth/me -H "authorization: Bearer $TOKEN" | jq '{email, app_metadata}'
   # "provider": "google"
   ```

Lỗi `redirect_uri_mismatch` của Google: redirect URI ở mục 7.3 chưa khớp hoặc chưa có hiệu lực.

### 7.8 Bước 8: cấu hình app mobile

**Android** (Kotlin, Credential Manager):

```kotlin
val option = GetGoogleIdOption.Builder()
    .setServerClientId("123-abc.apps.googleusercontent.com")   // client WEB, không phải client Android
    .setNonce(hashedNonce)                                      // SHA-256 của chuỗi ngẫu nhiên
    .setFilterByAuthorizedAccounts(false)
    .build()
// → GoogleIdTokenCredential.idToken → POST /auth/v1/token?grant_type=id_token
//   {"provider": "google", "id_token": idToken, "nonce": rawNonce}
```

**iOS**: trong `Info.plist`, `GIDClientID` = client ID iOS; thêm `CFBundleURLTypes` với URL scheme ở mục 7.5.

**Flutter** (`google_sign_in`):

```dart
await GoogleSignIn.instance.initialize(
  clientId: Platform.isIOS ? '456-def.apps.googleusercontent.com' : null,  // client iOS
  serverClientId: '123-abc.apps.googleusercontent.com',                   // client Web
);
final account = await GoogleSignIn.instance.authenticate();
final idToken = account.authentication.idToken;   // gửi cho GoTrue như trên
```

iOS vẫn cần URL scheme trong `Info.plist`. Nếu SDK không cho truyền nonce, đặt `AUTH_GOOGLE_SKIP_NONCE_CHECK=true`.

Hoặc dùng `supabase_flutter` / `supabase-kt`: chúng có sẵn hàm đăng nhập bằng ID token của Google, trỏ URL gốc vào GoTrue.

### 7.9 Sự cố thường gặp

| Hiện tượng | Nguyên nhân |
|---|---|
| GoTrue trả `Unacceptable audience in id_token` | `aud` của token không có trong `AUTH_GOOGLE_CLIENT_IDS`: Android phải dùng client **Web** làm `serverClientId`, và client Web phải có trong danh sách; iOS cần client iOS trong danh sách |
| GoTrue trả `Bad ID token` | Token hết hạn hoặc không phải ID token của Google (ví dụ gửi nhầm access token) |
| Android: `DEVELOPER_ERROR`, "no credentials available" | Chưa có client Android với đúng package và SHA-1 (bản Play phát hành dùng SHA-1 của App signing key) |
| `redirect_uri_mismatch` | Mục 7.3: URI không đúng `{AUTH_EXTERNAL_URL}/callback`, hoặc chưa có hiệu lực |
| `Nonces mismatch` | App gửi bản băm cho GoTrue thay vì chuỗi gốc (hoặc ngược lại) |
| `Passed nonce and nonce in id_token should either both exist or not.` | App truyền nonce cho SDK nhưng không gửi cho GoTrue, hoặc ngược lại |
| Đăng nhập Google xong tài khoản không gộp với tài khoản email cùng địa chỉ | Tài khoản email chưa xác nhận email: GoTrue chỉ gộp vào email đã xác minh |

### 7.10 Tóm tắt: giá trị nào đặt ở đâu

| Giá trị | Lấy ở | Đặt ở |
|---|---|---|
| Client ID **Web** | Mục 7.3 | Server: `AUTH_GOOGLE_CLIENT_IDS`. App Android: `serverClientId`. Flutter: `serverClientId` |
| Client secret **Web** | Mục 7.3 | Server: `AUTH_GOOGLE_SECRET` trong `.env` (bí mật, không commit) |
| Client **Android** (package + SHA-1) | Mục 7.4 | Chỉ khai báo ở Google Cloud; không ghi vào code hay `.env` |
| Client ID **iOS** và URL scheme | Mục 7.5 | Server: `AUTH_GOOGLE_CLIENT_IDS`. App iOS: `GIDClientID` và `CFBundleURLTypes` trong `Info.plist` |
| Redirect URI | Mục 7.3 | Google Cloud (client Web): `{AUTH_EXTERNAL_URL}/callback` |
