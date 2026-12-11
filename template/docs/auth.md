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

- `AUTH_GOOGLE_CLIENT_IDS` là danh sách, cách nhau bằng dấu phẩy. GoTrue chấp nhận ID token có `aud` là một trong các giá trị đó. Android trả token có `aud` là client **Web** (giá trị `serverClientId` truyền cho SDK); iOS trả `aud` là client **iOS**. Nên ghi cả hai. Tạo các client: mục "Đăng ký với Google" bên dưới.
- Nonce: app tạo một chuỗi ngẫu nhiên, đưa **bản băm SHA-256** cho SDK của Google, và gửi **chuỗi gốc** cho GoTrue. SDK nào không hỗ trợ nonce: `AUTH_GOOGLE_SKIP_NONCE_CHECK=true` (kém an toàn hơn, chỉ khi cần).
- `redirect_to` không nằm trong `AUTH_URI_ALLOW_LIST` thì GoTrue chuyển về `AUTH_SITE_URL`.

### Đăng ký với Google (Google Cloud Console)

Google chỉ cấp ID token cho app đã đăng ký: phải có một **project trên Google Cloud** và các **OAuth client** trong đó. Không tốn phí. Giao diện Google đổi theo thời gian; tên menu dưới đây theo tài liệu Google hiện tại (khu vực **Google Auth Platform**: Branding, Audience, Clients).

**Kết quả cần có:**

| Thứ | Dùng ở đâu |
|---|---|
| Client ID loại **Web application** (+ client secret) | Server: `AUTH_GOOGLE_CLIENT_IDS`, `AUTH_GOOGLE_SECRET`. App Android: `serverClientId` |
| Client ID loại **Android** (package + SHA-1) | Không ghi vào đâu cả: Google dùng nó để nhận ra app Android là thật |
| Client ID loại **iOS** (bundle ID) | Server: `AUTH_GOOGLE_CLIENT_IDS`. App iOS: `GIDClientID`, URL scheme |

#### Bước 1: chọn project

- **Đã làm push notification** (`docs/push.md`): project Firebase **chính là** một project Google Cloud. Mở https://console.cloud.google.com, chọn project đó ở ô chọn project trên cùng. Dùng chung một project cho push và đăng nhập là bình thường.
- Chưa có: https://console.cloud.google.com → ô chọn project → **New project** → đặt tên (ví dụ `shop-api`) → **Create**.

Nên tách project dev và production, như push.

#### Bước 2: màn hình đồng ý (Branding, Audience)

1. Menu ☰ → **APIs & Services** → **OAuth consent screen** (Google chuyển sang **Google Auth Platform**). Lần đầu: **Get started**.
2. **App information**: tên app (người dùng thấy khi đăng nhập; không được chứa chữ "Google"), **User support email**.
3. **Audience**: chọn **External** (mọi tài khoản Google). Internal chỉ dành cho tổ chức Google Workspace.
4. **Contact information**: email nhận thông báo của Google → đồng ý điều khoản → **Create**.
5. **Data Access**: không cần thêm gì. Đăng nhập chỉ dùng `openid`, `email`, `profile`, là các scope cơ bản.

Trạng thái **Testing** hay **In production** (trang **Audience**):
- Chỉ dùng `openid`, `email`, `profile` thì ở cả hai trạng thái, **mọi** tài khoản Google đăng nhập được, không cần thêm "test users", không có màn hình cảnh báo app chưa xác minh.
- Khi phát hành app, bấm **Publish app**. Muốn màn hình đăng nhập hiện **tên và logo** của app: trang **Branding** cần trang chủ, chính sách quyền riêng tư, điều khoản trên domain của bạn (thêm domain vào **Authorized domains**), rồi **Verify branding**. Không làm thì Google chỉ hiện tên domain.

#### Bước 3: client Web application

1. **Google Auth Platform** → **Clients** → **Create client** → Application type **Web application**, tên `shop-api server`.
2. **Authorized redirect URIs** → **Add URI** (chỉ cần cho đăng nhập qua trình duyệt):
   - Dev: `http://localhost:9999/callback`
   - Production: `https://api.example.com/auth/v1/callback`

   Phải đúng `{AUTH_EXTERNAL_URL}/callback`. Google chỉ nhận `https`, trừ `localhost`.
3. **Create** → hộp thoại hiện **Client ID** (`123-abc.apps.googleusercontent.com`) và **Client secret** (`GOCSPX-...`). Chép cả hai; secret xem lại được trong trang của client.

Thay đổi redirect URI có thể mất từ 5 phút tới vài giờ mới có hiệu lực.

#### Bước 4: client Android

1. Lấy **SHA-1** của khóa ký app:
   - Bản debug (máy dev): `keytool -list -v -keystore ~/.android/debug.keystore -alias androiddebugkey -storepass android | grep SHA1`
   - Bản phát hành qua Google Play: Play Console → app → **Test and release → App integrity → App signing**: dùng SHA-1 của **App signing key certificate** (khóa của Google, không phải khóa upload của bạn).
2. **Clients** → **Create client** → **Android** → **Package name** = `applicationId` của app (ví dụ `com.example.shopapi`), **SHA-1** vừa lấy → **Create**.
3. Mỗi SHA-1 một client: bản debug và bản phát hành là hai client Android khác nhau (cùng package name).

Client Android không có secret và không cần ghi Client ID vào đâu. Google kiểm tra package và chữ ký của app khi app xin ID token; thiếu client này thì Android báo lỗi (thường là `DEVELOPER_ERROR` hoặc "no credentials available").

#### Bước 5: client iOS

1. **Clients** → **Create client** → **iOS** → **Bundle ID** đúng với Xcode (ví dụ `com.example.shopapi`); Team ID (10 ký tự, trang Apple Developer) nên điền → **Create**.
2. Chép **Client ID** (`456-def.apps.googleusercontent.com`) và **iOS URL scheme** (dạng `com.googleusercontent.apps.456-def`) Google hiện ra.

#### Bước 6: cấu hình server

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

#### Bước 7: thử ngay bằng trình duyệt (chưa cần app mobile)

1. Mở trên trình duyệt của máy dev: `http://localhost:9999/authorize?provider=google`
2. Chọn tài khoản Google. Google chuyển về GoTrue, GoTrue chuyển về `AUTH_SITE_URL` (`http://localhost:5173`). Khi dev không có gì chạy ở đó, trình duyệt báo lỗi kết nối; **thanh địa chỉ** vẫn có `#access_token=eyJ...&refresh_token=...`.
3. Chép giá trị `access_token` rồi gọi API:
   ```sh
   TOKEN=eyJ...
   curl -s http://127.0.0.1:3000/v1/auth/me -H "authorization: Bearer $TOKEN" | jq '{email, app_metadata}'
   # "provider": "google"
   ```

Lỗi `redirect_uri_mismatch` của Google: redirect URI ở bước 3 chưa khớp hoặc chưa có hiệu lực.

#### Bước 8: cấu hình app mobile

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

**iOS**: trong `Info.plist`, `GIDClientID` = client ID iOS; thêm `CFBundleURLTypes` với URL scheme ở bước 5.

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

#### Sự cố thường gặp

| Hiện tượng | Nguyên nhân |
|---|---|
| GoTrue trả `Unacceptable audience in id_token` | `aud` của token không có trong `AUTH_GOOGLE_CLIENT_IDS`: Android phải dùng client **Web** làm `serverClientId`, và client Web phải có trong danh sách; iOS cần client iOS trong danh sách |
| GoTrue trả `Bad ID token` | Token hết hạn hoặc không phải ID token của Google (ví dụ gửi nhầm access token) |
| Android: `DEVELOPER_ERROR`, "no credentials available" | Chưa có client Android với đúng package và SHA-1 (bản Play phát hành dùng SHA-1 của App signing key) |
| `redirect_uri_mismatch` | Bước 3: URI không đúng `{AUTH_EXTERNAL_URL}/callback`, hoặc chưa có hiệu lực |
| `Nonces mismatch` | App gửi bản băm cho GoTrue thay vì chuỗi gốc (hoặc ngược lại) |
| `Passed nonce and nonce in id_token should either both exist or not.` | App truyền nonce cho SDK nhưng không gửi cho GoTrue, hoặc ngược lại |
| Đăng nhập Google xong tài khoản không gộp với tài khoản email cùng địa chỉ | Tài khoản email chưa xác nhận email: GoTrue chỉ gộp vào email đã xác minh |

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
- Địa chỉ public của GoTrue, link trong email và redirect URI được `deploy/docker-compose.yml` đặt từ `API_DOMAIN` (`docs/deploy.md`). Redirect URI của client Google Web và return URL của Apple: `https://api.example.com/auth/v1/callback`.
- `AUTH_SITE_URL`: trang web của bạn (hoặc trang "Email đã xác nhận, hãy quay lại app").
- `AUTH_URI_ALLOW_LIST`: deep link thật của app.
