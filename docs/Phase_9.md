# Phase 9: Push notification (`fw-push`, Firebase Cloud Messaging)

Tài liệu tóm tắt Phase 9: kết quả là gì, code nằm ở đâu, một push đi từ module tới điện thoại thế nào, đã kiểm tra gì, và **hướng dẫn từng bước tạo project Firebase, đặt file ở đâu** (mục 7). Quyết định thiết kế: `docs/design.md` mục 9b. Hướng dẫn cho dự án sinh ra: `template/docs/push.md`.

## 1. Kết quả của Phase 9

- Crate mới `fw-push`, **tùy chọn** như realtime: không đặt `PUSH_FCM_CREDENTIALS_FILE` thì tắt, không có route `/v1/push/*`, `ctx.push` không làm gì.
- Gửi qua **FCM HTTP v1** cho cả Android và iOS (iOS đi qua FCM bằng khóa APNs tải lên Firebase). Xác thực bằng service account: ký JWT RS256 bằng crate `jsonwebtoken` đã có, đổi lấy access token OAuth2, cache 1 giờ. Không thêm thư viện.
- Thiết bị (`fw.push_devices`) gắn với **phiên đăng nhập**: logout xóa thiết bị của phiên, ban và xóa tài khoản xóa mọi thiết bị của user. Token đăng ký lại bởi user khác thì chuyển sang user đó. Tối đa 20 thiết bị mỗi user.
- Gửi qua **outbox** (`ctx.push.send(&mut tx, ...)`, job `fw.push.send`): xử lý từng mã lỗi của FCM, xóa token chết, thử lại **chỉ những thiết bị lỗi tạm thời**, bỏ push quá hạn (`PUSH_TTL_SECS`), collapse key chống hiện trùng.
- Cron `fw.push.cleanup` hằng ngày xóa thiết bị không đăng ký lại sau 60 ngày.
- Template: `notes` gửi push cho chủ note khi quản trị viên sửa hoặc xóa note; thư mục `secrets/` (bị git bỏ qua) cho file service account; `docs/push.md`.
- Test e2e chạy với một **FCM giả** (`tests/e2e/src/bin/fake-fcm.rs`), không cần tài khoản Firebase.

## 2. Cấu trúc code

```
crates/push/                          ← crate mới
├── migrations/20261210000001_fw_push.*   # fw.push_devices (+3 index)
├── tests/data/test-key.pem           # khóa RSA chỉ dùng cho unit test (README giải thích)
└── src/
    ├── lib.rs
    ├── config.rs     # PushConfig (tùy chọn), ServiceAccount (đọc và kiểm tra file)  (+ test)
    ├── oauth.rs      # TokenSource: assertion RS256 → access token, cache  (+ test, wiremock)
    ├── message.rs    # PushMessage: category, title, body, data; luật của FCM, 4096 byte  (+ test)
    ├── fcm.rs        # PushProvider (trait), FcmClient, phân loại lỗi, breaker  (+ test, wiremock)
    ├── store.rs      # mọi câu SQL trên fw.push_devices
    ├── push.rs       # Push: send, send_many, send_now
    ├── jobs.rs       # fw.push.send (thử lại từng phần, TTL), fw.push.cleanup
    ├── hooks.rs      # RemoveDevicesOnAuthEvents (logout, ban), EraseDevices (xóa tài khoản)
    ├── routes.rs     # PUT/DELETE /v1/push/devices/{token}, GET /v1/push/devices (+ OpenAPI)
    └── error.rs      # PushError → AppError
crates/fw/src/        # Ctx.push, migration, route, job, cron, hook, eraser, OpenAPI, prelude PushMessage
crates/fw/examples/minimal  # job announce gửi push cho tác giả
tests/e2e/
├── src/bin/fake-fcm.rs   ← FCM giả: /token, /v1/projects/{p}/messages:send, /received
└── tests/push.rs         ← 6 test
template/
├── modules/notes/src/application.rs   # push_if_moderated
├── secrets/README.md                  # thư mục cho file bí mật, bị git bỏ qua
├── .env.example, .gitignore
└── docs/push.md
```

```mermaid
flowchart LR
    config[config.rs] --> oauth[oauth.rs]
    oauth --> fcm[fcm.rs]
    message[message.rs] --> fcm
    fcm --> push[push.rs]
    store[store.rs] --> push
    push --> jobs[jobs.rs]
    store --> jobs
    store --> hooks[hooks.rs]
    push --> routes[routes.rs]
    store --> routes
```

`fw-push` phụ thuộc `fw-kernel`, `fw-auth` (cho `AuthHooks`, `UserDataEraser`, `AuthUser`), `fw-http`, `fw-jobs`. Không phụ thuộc realtime.

## 3. Thứ tự commit

| Commit | Nội dung |
|---|---|
| 9.1 | Ghi quyết định vào `design.md` (mục 9b) |
| 9.2 | Manifest, migration, `PushConfig`, `TokenSource` (OAuth2) |
| 9.3 | `PushMessage`, client FCM v1 (`PushProvider`, phân loại lỗi, breaker) |
| 9.4 | Store thiết bị, `Push`, job gửi và dọn dẹp, hook, eraser, route |
| 9.5 | Nối vào crate `fw` |
| 9.6 | Example gửi push khi lời chào được đăng |
| 9.7 | FCM giả, test e2e, `e2e.sh` tạo service account dùng một lần |
| 9.8 | Template: push trong `notes`, biến `.env`, thư mục `secrets/` |
| 9.9 | `template/docs/push.md`; cập nhật `built-in.md`, README, quickstart, `module.md`, `fw.md` |
| 9.10 | Tài liệu này |

## 4. Các luồng

### Một push từ module tới điện thoại

```mermaid
sequenceDiagram
    participant H as Handler (notes.update)
    participant D as Postgres
    participant W as Worker
    participant T as oauth2.googleapis.com
    participant F as FCM
    H->>D: BEGIN; UPDATE notes; INSERT job fw.push.send {id, user_id, message}; COMMIT
    W->>D: đọc token của user (fw.push_devices)
    W->>T: assertion RS256 (chỉ khi access token sắp hết hạn)
    T-->>W: access token (1 giờ, được cache)
    loop từng thiết bị
        W->>F: POST /v1/projects/{id}/messages:send {token, notification, data, ttl, collapse key}
        F-->>W: 200 / 404 UNREGISTERED / 503 ...
    end
    W->>D: xóa token chết
    alt có thiết bị lỗi tạm thời
        W->>D: job tiếp theo chỉ với các token đó, sau backoff (≥ Retry-After)
    end
```

### Xử lý lỗi của FCM

| FCM trả | Loại | Job làm gì |
|---|---|---|
| 200 | | Đã gửi |
| 404 `UNREGISTERED`; 400 `INVALID_ARGUMENT` ở `message.token` | `InvalidToken` | Xóa token |
| 400 `INVALID_ARGUMENT` khác | `BadMessage` | `dead` ngay (lỗi của code) |
| 503, 500, lỗi mạng | `Retry` (outage) | Thử lại; tính cho breaker |
| 429 `QUOTA_EXCEEDED` | `Retry` | Thử lại sau ít nhất 60 giây; không tính cho breaker |
| 401 (access token hết hạn) | `Retry` | Bỏ token trong cache, thử lại |
| `SENDER_ID_MISMATCH`, `THIRD_PARTY_AUTH_ERROR` | `DeviceRejected` | Log `error`, bỏ qua thiết bị lần này, giữ token |
| 403 `PERMISSION_DENIED`, file service account bị từ chối | `Configuration` | Log `error`, thử lại (có thể đang sửa cấu hình) |

### Thử lại từng phần

Một job gửi tới mọi thiết bị của một user. Nếu vài thiết bị lỗi tạm thời, job **kết thúc** và đẩy một job tiếp theo chỉ chứa token của các thiết bị đó, cùng `id` (collapse key) và thời điểm tạo ban đầu (để tính hạn sống). Thiết bị đã nhận không bị gửi lại. Nếu không thiết bị nào nhận được và không có gì thay đổi, job thử lại bình thường theo backoff của framework.

### Thiết bị theo phiên đăng nhập

```mermaid
flowchart LR
    R["PUT /v1/push/devices/{token}<br/>(user, session_id)"] --> T[(fw.push_devices)]
    L["POST /v1/auth/logout"] -->|"AuthHooks::on_logout: xóa theo session_id"| T
    B["ban"] -->|"on_ban: xóa theo user_id"| T
    X["DELETE /v1/auth/me"] -->|"EraseDevices trong job fw.users.delete"| T
    C["cron fw.push.cleanup"] -->|"last_seen_at quá 60 ngày"| T
    F["FCM: UNREGISTERED"] -->|"xóa token"| T
```

Hook logout và ban được đăng ký cả khi push đang tắt, vì bảng có thể còn thiết bị từ lúc bật.

## 5. Đã kiểm tra

**Unit test** (11 test + 1 doctest trong `fw-push`): đọc file service account, từ chối file sai loại và khóa không phải RSA; assertion RS256 đúng `iss`, `scope`, `aud`, access token được cache (một request), tài khoản bị từ chối là lỗi cấu hình; luật của `PushMessage` (category, tiêu đề trống, khóa bị cấm, giới hạn 4096 byte); phân loại 11 dạng lỗi của FCM; body gửi đi có notification, data, `ttl`, `collapse_key`, `apns-collapse-id`, `apns-expiration`; breaker mở sau hai lần 503 và trả lỗi mà không gọi FCM; `Retry-After`; quota chờ ít nhất 60 giây. Unit test dùng `wiremock`.

**Test e2e** (`bash scripts/e2e.sh`): 36 test, 6 mới trong `push.rs`, chạy với FCM giả:

| Test | Kiểm tra |
|---|---|
| `devices_are_registered_listed_and_removed` | Đăng ký hai thiết bị, đăng ký lại (idempotent), xóa, xóa token không có (204); `platform` sai → 400; token có khoảng trắng → 422; không có token → 401 |
| `a_job_pushes_to_the_authors_devices` | Tạo lời chào → job announce → FCM giả nhận đúng tiêu đề tiếng Việt, `data.event`, `data.id`, `ts`, collapse key cho Android và iOS, `ttl` |
| `dead_tokens_are_removed` | Token `unregistered-...` bị xóa; thiết bị còn lại vẫn nhận |
| `a_temporary_failure_is_retried_for_that_device_only` | Thiết bị lỗi 503 lần đầu nhận được sau khoảng 15 giây; thiết bị đã nhận không bị gửi lần hai |
| `logout_removes_the_sessions_devices` | Logout ở điện thoại xóa thiết bị của điện thoại; laptop vẫn nhận, điện thoại không nhận gì |
| `a_token_moves_to_the_user_who_registers_it_last` | Máy dùng chung: token chuyển sang user đăng ký sau |

Kiểm tra rằng test bắt được lỗi thật: tạm làm hook logout xóa sai phiên và làm job tiếp theo gửi lại tới mọi thiết bị → `logout_removes_the_sessions_devices` và `a_temporary_failure_is_retried_for_that_device_only` đều thất bại (`left: 2, right: 1`); trả lại code thì qua.

**Bằng tay trên dự án sinh từ template** (FCM giả):

| Tình huống | Kết quả |
|---|---|
| Không có `PUSH_FCM_CREDENTIALS_FILE` | Log `push notifications disabled`; `/v1/push/devices` 404; OpenAPI không có route push |
| `secrets/firebase-service-account.json` | `git check-ignore` xác nhận bị bỏ qua; `secrets/README.md` vẫn được commit |
| Bật push | Log `push notifications enabled project_id=...` |
| Alice sửa note của mình | Không có push |
| Admin (`notes:manage`) sửa note của Alice | Một push tới thiết bị iOS của Alice: "Ghi chú của bạn" / "\"Đi siêu thị\" đã được quản trị viên sửa", `data.event = notes.moderated`, `note_id`; job `fw.push.send` `done` |
| Alice xóa tài khoản (2 thiết bị) | `fw.push_devices` không còn dòng nào |
| Log của app | Không có `ERROR` hay `WARN` |

**Chưa kiểm tra**: gửi tới điện thoại thật qua Firebase thật (cần project Firebase của bạn, mục 7).

## 6. Hạn chế còn lại

- Chưa gửi thật qua Firebase. Khi bạn có project và app thử, chạy theo mục 7 rồi kiểm tra theo `template/docs/push.md` mục 7.
- Firebase đang chuyển dần từ "registration token" sang "Firebase Installation ID" (FID); hai loại được hỗ trợ song song. Framework gửi bằng trường `token`, dùng được với token mà SDK hiện trả về (`getToken()`); gửi theo FID là việc sau này.
- Chưa có đa ngôn ngữ (cột `locale` có sẵn), user tắt từng loại thông báo (đã có `category`), gửi theo topic, badge iOS, hẹn giờ.
- Gửi tuần tự từng thiết bị trong một job (tối đa 20 thiết bị mỗi user); gửi cho rất nhiều user cùng lúc thì `send_many` tạo một job mỗi user.
- `tests/data/test-key.pem` là một khóa RSA tự tạo cho unit test; công cụ quét bí mật có thể cảnh báo về nó. Nó không phải khóa của Google.
- `v0.2.0` chưa phát hành (theo quyết định của bạn, sau Phase 10); template trên `main` cần framework mới hơn `v0.1.0`.

## 7. Hướng dẫn: tạo project Firebase và đặt file

Bản này giống hệt `template/docs/push.md` mục 2 (dự án sinh ra có file đó ở `docs/push.md`). Cần: tài khoản Google; với iOS thêm tài khoản Apple Developer (trả phí). Giao diện Firebase đổi theo thời gian; tên menu dưới đây lấy theo tài liệu Firebase hiện tại.

### 7.1 Bước 1: tạo project

1. Mở https://console.firebase.google.com, đăng nhập bằng tài khoản Google.
2. **Create a project** (Tạo dự án). Đặt tên, ví dụ `shop-api`. Firebase tự đặt **Project ID** (ví dụ `shop-api-1a2b3`); ghi lại, server sẽ log giá trị này.
3. Google Analytics: không cần cho push, có thể tắt. **Create project**, chờ khoảng 30 giây.

Nên dùng **hai project**: một cho dev/test (`shop-api-dev`), một cho production (`shop-api`). Token của project này không gửi được bằng service account của project kia (lỗi `SENDER_ID_MISMATCH`).

### 7.2 Bước 2: thêm app Android

1. Ở trang tổng quan của project: **Add app** → biểu tượng **Android**.
2. **Android package name**: đúng `applicationId` trong `android/app/build.gradle` của app mobile (ví dụ `com.example.shopapi`). Không đổi được sau này.
3. App nickname: tùy ý. SHA-1: không cần cho push (cần nếu dùng đăng nhập Google, xem `auth.md`).
4. **Register app** → tải **`google-services.json`** → đặt vào **app mobile**, thư mục `android/app/`. Làm theo các bước Firebase hiện ra để thêm plugin Gradle.

Flutter: thay vì tải tay, chạy trong thư mục app Flutter:

```sh
npm install -g firebase-tools          # Firebase CLI
firebase login
dart pub global activate flutterfire_cli
flutterfire configure                  # chọn project, chọn Android và iOS
flutter pub add firebase_core firebase_messaging
```

`flutterfire configure` tạo app Android, iOS trong project Firebase và sinh `lib/firebase_options.dart`.

### 7.3 Bước 3: thêm app iOS và khóa APNs

1. **Add app** → biểu tượng **iOS** (Apple). **Bundle ID** đúng với Xcode (ví dụ `com.example.shopapi`). **Register app** → tải **`GoogleService-Info.plist`** → kéo vào project Xcode của **app mobile** (Flutter: `flutterfire configure` đã làm).
2. Tạo khóa APNs ở https://developer.apple.com/account → **Certificates, Identifiers & Profiles** → **Keys** → **+** → đặt tên, tích **Apple Push Notifications service (APNs)** → **Continue** → **Register** → **Download**. File `AuthKey_XXXXXXXXXX.p8` **chỉ tải được một lần**. Ghi lại **Key ID** (10 ký tự, trong tên file) và **Team ID** (góc trên bên phải trang Apple Developer).
3. Trong Firebase: biểu tượng bánh răng → **Project settings** → tab **Cloud Messaging** → mục **Apple app configuration** → **APNs Authentication Key** → **Upload**: chọn file `.p8`, nhập Key ID và Team ID. Một khóa dùng được cho cả môi trường development và production của Apple.
4. Trong Xcode, target của app → **Signing & Capabilities** → **+ Capability**: thêm **Push Notifications** và **Background Modes** (tích **Remote notifications**).

Nên thử trên iPhone thật: Simulator chỉ nhận push trên máy Mac chip Apple với Xcode 14 trở lên.

### 7.4 Bước 4: kiểm tra FCM API (V1) đã bật

**Project settings** → tab **Cloud Messaging**: mục **Firebase Cloud Messaging API (V1)** phải ghi **Enabled** (project mới bật sẵn). Nếu ghi Disabled: bấm menu ⋮ cạnh đó → **Manage API in Google Cloud Console** → **Enable**.

Không cần "Cloud Messaging API (Legacy)" hay "Server key": Google đã tắt API cũ, framework dùng API V1.

### 7.5 Bước 5: tạo file service account cho server

1. **Project settings** → tab **Service accounts**.
2. Mục **Firebase Admin SDK** → **Generate new private key** → **Generate key**.
3. Trình duyệt tải về một file tên dạng `shop-api-1a2b3-firebase-adminsdk-abcde-0123456789.json`.

Nếu nút bị khóa với thông báo về "organization policy" (tài khoản Google Workspace của công ty): quản trị viên phải cho phép tạo khóa (`iam.disableServiceAccountKeyCreation`) cho project này.

### 7.6 Bước 6: đặt file vào dự án và bật push

Trong thư mục dự án (server), **không** trong app mobile:

```sh
cd shop-api
mv ~/Downloads/shop-api-1a2b3-firebase-adminsdk-*.json secrets/firebase-service-account.json
chmod 600 secrets/firebase-service-account.json
git check-ignore -v secrets/firebase-service-account.json   # phải in ra dòng .gitignore: file bị bỏ qua
```

```
shop-api/
├── .env                                    ← sửa dòng PUSH_FCM_CREDENTIALS_FILE
├── secrets/
│   ├── README.md                           (được commit)
│   └── firebase-service-account.json       ← file vừa tải (KHÔNG commit)
└── ...
```

Mở `.env`, bỏ dấu `#` ở dòng:

```
PUSH_FCM_CREDENTIALS_FILE=secrets/firebase-service-account.json
```

Đường dẫn tương đối tính từ thư mục chạy `cargo run` (thư mục dự án); có thể dùng đường dẫn tuyệt đối. Khởi động lại app, log phải có:

```
push notifications enabled project_id=shop-api-1a2b3 fcm_endpoint=https://fcm.googleapis.com
```

File sai hoặc không đọc được: app dừng lúc khởi động và báo lý do (`PUSH_FCM_CREDENTIALS_FILE: ...`). Swagger (`/docs`) có thêm nhóm route `push`.

Ở production, file được đưa lên server bằng secret của Docker (Phase 10), không qua git, không nằm trong image.

**Nếu file bị lộ** (commit nhầm, gửi nhầm): vào https://console.cloud.google.com → chọn project → **IAM & Admin** → **Service Accounts** → tài khoản `firebase-adminsdk-...` → tab **Keys** → xóa khóa đó, rồi tạo khóa mới ở mục 7.5. Xóa file khỏi lịch sử git không đủ: khóa phải bị thu hồi.

### 7.7 Bước 7: thử gửi từ Firebase (kiểm tra phía app)

Trước khi thử qua server, kiểm tra app mobile nhận được thông báo: app in token ra log → Firebase **Messaging** (menu bên trái, nhóm Run/Engage) → **Create your first campaign** → **Firebase Notification messages** → nhập tiêu đề, nội dung → **Send test message** → dán token → **Test**. Nhận được nghĩa là phần app và khóa APNs đã đúng; lỗi còn lại (nếu có) nằm ở server.

### 7.8 Tóm tắt: file nào đặt ở đâu

| File | Lấy ở | Đặt ở | Commit? |
|---|---|---|---|
| `google-services.json` | Firebase, app Android (mục 7.2) | App mobile: `android/app/` | Thường có (không bí mật) |
| `GoogleService-Info.plist` | Firebase, app iOS (mục 7.3) | App mobile: project Xcode | Thường có |
| `lib/firebase_options.dart` | `flutterfire configure` | App Flutter: `lib/` | Thường có |
| `AuthKey_XXXXXXXXXX.p8` | Apple Developer (mục 7.3) | **Tải lên Firebase**; bản gốc cất trong trình quản lý mật khẩu | **Không** |
| `...-firebase-adminsdk-....json` | Firebase, Service accounts (mục 7.5) | **Server**: `<dự án>/secrets/firebase-service-account.json`, rồi bật `PUSH_FCM_CREDENTIALS_FILE` trong `.env` (mục 7.6) | **Không** (`.gitignore` chặn) |
