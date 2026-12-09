# Đăng ký, đăng nhập, xóa tài khoản

Các luồng xác thực mà app mobile dùng: đăng ký có xác nhận email, đăng nhập, quên mật khẩu, Google, Apple, xóa tài khoản. Trừ xóa tài khoản, mọi luồng do **GoTrue** thực hiện; app gọi thẳng GoTrue (`:9999` khi dev, `https://api.example.com/auth/v1` ở production). Mọi chi tiết dưới đây đã kiểm tra với GoTrue v2.197 của compose.

Tổng quan dịch vụ và lỗi: [built-in.md](built-in.md). Quyết định thiết kế: `docs/design.md` mục 5 của framework.

| Biến (`.env`) | Mặc định | Ý nghĩa |
|---|---|---|
| `AUTH_EMAIL_AUTOCONFIRM` | `false` | `false`: phải nhập mã trong email mới đăng nhập được |
| `AUTH_PASSWORD_MIN_LENGTH` | `8` | |
| `AUTH_EXTERNAL_URL` | `http://localhost:9999` | Địa chỉ client gọi GoTrue; link trong email trỏ về đây |
| `AUTH_SITE_URL` | `http://localhost:5173` | Trang mở ra sau khi bấm link trong email |
| `AUTH_URI_ALLOW_LIST` | trống | Deep link được phép làm `redirect_to`, ví dụ `myapp://auth-callback` |
| `SMTP_*` | Mailpit | Máy chủ gửi email |
| `AUTH_GOOGLE_*`, `AUTH_APPLE_*`, `AUTH_IOS_BUNDLE_ID` | tắt | Mục 5, 6 |

Đổi biến xong: `docker compose up -d auth` (GoTrue đọc cấu hình lúc khởi động).

## 1. Đăng ký và xác nhận email

```mermaid
sequenceDiagram
    participant App as App mobile
    participant G as GoTrue
    participant M as Email (Mailpit khi dev)
    App->>G: POST /signup {email, password}
    G-->>App: 200, user (chưa có phiên)
    G->>M: "Mã xác nhận tài khoản": mã 6 số + link
    App->>App: màn hình nhập mã
    App->>G: POST /verify {type: "signup", email, token: "123456"}
    G-->>App: 200, access_token, refresh_token, user
```

| Bước | Request | Kết quả |
|---|---|---|
| Đăng ký | `POST /signup {"email", "password"}` | 200, `confirmation_sent_at` có giá trị, **không có** `access_token` |
| Đăng nhập trước khi xác nhận | `POST /token?grant_type=password` | 400 `email_not_confirmed`: chuyển sang màn hình nhập mã |
| Nhập mã | `POST /verify {"type": "signup", "email", "token"}` | 200, phiên đăng nhập (như khi đăng nhập) |
| Mã sai, đã dùng, hoặc hết hạn (1 giờ) | như trên | 403 `otp_expired` |
| Gửi lại email | `POST /resend {"type": "signup", "email"}` | 200; gửi lại quá nhanh: 429 `over_email_send_rate_limit` |

- Người dùng cũng có thể bấm link trong email (ví dụ khi mở email trên máy tính). Tài khoản được xác nhận, trình duyệt mở `AUTH_SITE_URL`; người dùng quay lại app và đăng nhập bằng mật khẩu.
- Khi dev, xem email ở http://127.0.0.1:8025 (Mailpit). Mailpit không gửi email ra ngoài.
- `AUTH_EMAIL_AUTOCONFIRM=true` bỏ qua bước xác nhận: `/signup` trả phiên ngay. Chỉ dùng để thử nhanh; **không dùng cùng Google** (mục 5).

## 2. Đăng nhập, refresh, đăng xuất

| Việc | Request |
|---|---|
| Đăng nhập | `POST /token?grant_type=password {"email", "password"}` → `access_token` (5 phút), `refresh_token` |
| Lấy token mới | `POST /token?grant_type=refresh_token {"refresh_token"}`. Mỗi lần refresh GoTrue trả cả refresh token mới: luôn lưu token mới nhất |
| Gọi API | `Authorization: Bearer <access_token>` tới app (`/v1/...`) |
| Đăng xuất | `POST /v1/auth/logout` **tới app** (không phải GoTrue): thu hồi phiên ngay, ngắt realtime |

Lưu `refresh_token` trong bộ nhớ an toàn của hệ điều hành (Keychain, Keystore).

## 3. Quên mật khẩu

```mermaid
sequenceDiagram
    participant App
    participant G as GoTrue
    App->>G: POST /recover {email}
    G-->>App: 200 (cả khi email không tồn tại)
    G->>App: email "Mã đặt lại mật khẩu"
    App->>G: POST /verify {type: "recovery", email, token}
    G-->>App: phiên đăng nhập
    App->>G: PUT /user {password} (Bearer access_token vừa nhận)
```

`/recover` trả 200 cả khi email không tồn tại, để không lộ ai đã đăng ký. Mật khẩu mới cũng phải đủ `AUTH_PASSWORD_MIN_LENGTH`.

## 4. Mẫu email

Mẫu nằm trong `docker/gotrue/templates/` (tiếng Việt, có cả mã lẫn link): `confirmation.html`, `recovery.html`, `email_change.html`, `magic_link.html`. Tiêu đề đặt trong `docker-compose.yml` (`GOTRUE_MAILER_SUBJECTS_*`).

- GoTrue đọc mẫu **qua URL**, nên service `mail-templates` của compose phục vụ thư mục đó trong mạng nội bộ.
- Biến trong mẫu: `{{ .Token }}` (mã), `{{ .ConfirmationURL }}` (link), `{{ .Email }}`, `{{ .NewEmail }}` (đổi email), `{{ .SiteURL }}`.
- Sửa xong: `docker compose restart auth`.

## 5. Đăng nhập bằng Google

### Hai cách

| | Native (app mobile) | Chuyển hướng OAuth (trình duyệt, web) |
|---|---|---|
| App làm gì | Dùng SDK của Google (Credential Manager trên Android, Google Sign-In trên iOS) lấy **ID token** | Mở `GET /authorize?provider=google&redirect_to=myapp://auth-callback` trong trình duyệt |
| Gửi cho GoTrue | `POST /token?grant_type=id_token {"provider": "google", "id_token", "nonce"}` | Google chuyển về `{AUTH_EXTERNAL_URL}/callback`, GoTrue chuyển tiếp về `redirect_to` kèm phiên |
| Cần trong `.env` | `AUTH_GOOGLE_ENABLED=true`, `AUTH_GOOGLE_CLIENT_IDS` | thêm `AUTH_GOOGLE_SECRET`, `AUTH_URI_ALLOW_LIST` |

Kết quả của cả hai là một phiên GoTrue bình thường: app dùng API, phân quyền, realtime như user đăng ký bằng email (`app_metadata.provider = "google"`).

- `AUTH_GOOGLE_CLIENT_IDS` là danh sách, cách nhau bằng dấu phẩy. GoTrue chấp nhận ID token có `aud` là một trong các giá trị đó. Android trả token có `aud` là client **Web** (giá trị `serverClientId` truyền cho SDK); iOS trả `aud` là client **iOS**. Nên ghi cả hai.
- Nonce: app tạo một chuỗi ngẫu nhiên, đưa **bản băm SHA-256** cho SDK của Google, và gửi **chuỗi gốc** cho GoTrue. SDK nào không hỗ trợ nonce: `AUTH_GOOGLE_SKIP_NONCE_CHECK=true` (kém an toàn hơn, chỉ khi cần).
- `redirect_to` không nằm trong `AUTH_URI_ALLOW_LIST` thì GoTrue chuyển về `AUTH_SITE_URL`.

### Tạo client ở Google Cloud Console

1. https://console.cloud.google.com → tạo project → **APIs & Services → OAuth consent screen**: tên app, email hỗ trợ, scope `email`, `profile`, `openid`. Khi chưa publish, chỉ "test users" đăng nhập được.
2. **Credentials → Create credentials → OAuth client ID**, tạo ba client:
   - **Web application**: Authorized redirect URI = `{AUTH_EXTERNAL_URL}/callback`, ví dụ `http://localhost:9999/callback` khi dev, `https://api.example.com/auth/v1/callback` ở production. Lấy Client ID và **Client secret**.
   - **Android**: tên package của app và SHA-1 của khóa ký (`keytool -list -v -keystore ...`; bản debug và bản phát hành khác nhau, mỗi bản một client).
   - **iOS**: bundle id.
3. `.env`:
   ```
   AUTH_GOOGLE_ENABLED=true
   AUTH_GOOGLE_CLIENT_IDS=<web-id>.apps.googleusercontent.com,<ios-id>.apps.googleusercontent.com
   AUTH_GOOGLE_SECRET=<web-secret>
   AUTH_URI_ALLOW_LIST=myapp://auth-callback
   ```
4. `docker compose up -d auth`, kiểm tra: `curl -s http://127.0.0.1:9999/settings | jq .external.google` → `true`.

### Bắt buộc bật xác nhận email

GoTrue tự gộp tài khoản Google vào tài khoản có **cùng email đã xác minh**. Khi `AUTH_EMAIL_AUTOCONFIRM=true`, mọi email đều được coi là đã xác minh: kẻ xấu đăng ký trước bằng email của nạn nhân kèm mật khẩu của hắn; khi nạn nhân đăng nhập Google, hai tài khoản bị gộp và kẻ xấu vẫn vào được bằng mật khẩu đó. Vì vậy bật Google thì giữ `AUTH_EMAIL_AUTOCONFIRM=false`.

## 6. Sign in with Apple

Giống Google: native (`grant_type=id_token`, `provider: "apple"`) hoặc chuyển hướng. Quy định 4.8 của App Store có thể yêu cầu Sign in with Apple khi app iOS dùng đăng nhập Google; kiểm tra quy định hiện hành trước khi nộp app.

1. Apple Developer → **Identifiers**: bật "Sign in with Apple" cho App ID (bundle id). Cho cách chuyển hướng: tạo thêm một **Services ID**, khai báo domain và return URL `{AUTH_EXTERNAL_URL}/callback`, tạo một **Key** cho Sign in with Apple (file `.p8`).
2. `.env`:
   ```
   AUTH_APPLE_ENABLED=true
   AUTH_IOS_BUNDLE_ID=com.example.myapp        # native: aud của ID token là bundle id
   AUTH_APPLE_CLIENT_IDS=com.example.myapp.web # Services ID (cách chuyển hướng)
   AUTH_APPLE_SECRET=<JWT ký bằng khóa .p8>      # chỉ cách chuyển hướng
   ```
3. `AUTH_APPLE_SECRET` là một JWT do bạn tạo từ khóa `.p8` (Team ID, Key ID, Services ID), **hết hạn sau tối đa 6 tháng** và phải tạo lại. Cách native không cần secret.

Apple chỉ gửi email (có thể là địa chỉ ẩn danh `@privaterelay.appleid.com`) ở lần đăng nhập đầu tiên.

## 7. Xóa tài khoản

App Store và Google Play yêu cầu app có tạo tài khoản phải cho người dùng tự xóa tài khoản trong app. GoTrue không có endpoint này nên **app** (framework) cung cấp:

```
DELETE /v1/auth/me          Authorization: Bearer <access_token>
```

| Kết quả | Ý nghĩa |
|---|---|
| 202 | Đã lên lịch xóa. Mọi token của user bị từ chối ngay (401 `session_revoked`); app xóa token đã lưu và về màn hình đăng nhập |
| 409 `rbac.last_admin` | Admin cuối cùng không tự xóa được; cấp role `admin` cho người khác trước |

Sau đó job `fw.users.delete` chạy nền, thường trong vài giây:
1. Xóa user trong GoTrue (đăng nhập lại sẽ bị `invalid_credentials`; email đăng ký lại được, thành user mới).
2. Xóa dữ liệu của user ở mọi module (mỗi module khai báo trong `user_data_erasers`, ví dụ `notes` xóa mọi note của user), xóa role của user.
3. Ngắt mọi kết nối realtime với mã 3503.

GoTrue tạm lỗi thì job thử lại theo backoff. Module thêm bảng chứa dữ liệu của user thì phải thêm câu xóa vào `user_data_erasers` của module đó (`modules/notes/src/lib.rs` là ví dụ).

## 8. Production

Phần deploy sẽ có hướng dẫn đầy đủ. Những điểm của xác thực:

- `AUTH_EMAIL_AUTOCONFIRM=false`, SMTP thật (`SMTP_HOST`, `SMTP_PORT=587`, `SMTP_USER`, `SMTP_PASS`, `SMTP_SENDER_EMAIL` thuộc domain đã cấu hình SPF/DKIM).
- **Bỏ hai giá trị nới của dev** trong `docker-compose.yml`: `GOTRUE_SMTP_MAX_FREQUENCY` (về 60 giây) và `GOTRUE_RATE_LIMIT_EMAIL_SENT` (về 30/giờ, hoặc theo hạn mức của nhà cung cấp SMTP).
- `AUTH_EXTERNAL_URL=https://api.example.com/auth/v1`; sửa redirect URI của client Google Web và return URL của Apple cho khớp.
- `AUTH_SITE_URL`: trang web của bạn (hoặc trang "Email đã xác nhận, hãy quay lại app").
- `AUTH_URI_ALLOW_LIST`: deep link thật của app.
