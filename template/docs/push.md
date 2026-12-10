# Push notification (Firebase Cloud Messaging)

Dự án gửi thông báo tới điện thoại Android và iOS qua **Firebase Cloud Messaging (FCM)**. iOS cũng đi qua FCM: Firebase chuyển tiếp tới Apple bằng khóa APNs bạn tải lên. Push **tắt mặc định**; bật bằng một file service account của Firebase.

Thiết kế: `docs/design.md` mục 9b của framework. Dự án có sẵn gì: [built-in.md](built-in.md).

## 1. Tổng quan

```mermaid
sequenceDiagram
    participant App as App mobile
    participant SDK as Firebase SDK (trong app)
    participant API as App server :3000
    participant W as Worker
    participant F as FCM
    App->>SDK: xin quyền thông báo, lấy token
    SDK-->>App: token (chuỗi khoảng 160 ký tự)
    App->>API: PUT /v1/push/devices/{token} {platform, locale, app_version}
    Note over API: module: ctx.push.send(&mut tx, user_id, message)
    API->>W: job fw.push.send (sau khi commit)
    W->>F: gửi tới mọi thiết bị của user (service account)
    F-->>App: thông báo hiện trên điện thoại
```

Có **hai loại thông tin Firebase**, nằm ở **hai nơi khác nhau**:

| Thông tin | Đặt ở | Bí mật? |
|---|---|---|
| `google-services.json` (Android), `GoogleService-Info.plist` (iOS), `firebase_options.dart` (Flutter) | **App mobile** | Không: chỉ là định danh của project |
| Khóa APNs `AuthKey_XXXXXXXXXX.p8` | **Tải lên Firebase** (không đặt ở app hay server) | Có: cất trong trình quản lý mật khẩu |
| File service account `...-firebase-adminsdk-....json` | **Server (dự án này)**: `secrets/firebase-service-account.json` | **Có**: ai có file này gửi được thông báo tới mọi người dùng |

## 2. Tạo project Firebase

Cần: tài khoản Google; với iOS thêm tài khoản Apple Developer (trả phí). Giao diện Firebase đổi theo thời gian; tên menu dưới đây lấy theo tài liệu Firebase hiện tại.

### Bước 1: tạo project

1. Mở https://console.firebase.google.com, đăng nhập bằng tài khoản Google.
2. **Create a project** (Tạo dự án). Đặt tên, ví dụ `shop-api`. Firebase tự đặt **Project ID** (ví dụ `shop-api-1a2b3`); ghi lại, server sẽ log giá trị này.
3. Google Analytics: không cần cho push, có thể tắt. **Create project**, chờ khoảng 30 giây.

Nên dùng **hai project**: một cho dev/test (`shop-api-dev`), một cho production (`shop-api`). Token của project này không gửi được bằng service account của project kia (lỗi `SENDER_ID_MISMATCH`).

### Bước 2: thêm app Android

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

### Bước 3: thêm app iOS và khóa APNs

1. **Add app** → biểu tượng **iOS** (Apple). **Bundle ID** đúng với Xcode (ví dụ `com.example.shopapi`). **Register app** → tải **`GoogleService-Info.plist`** → kéo vào project Xcode của **app mobile** (Flutter: `flutterfire configure` đã làm).
2. Tạo khóa APNs ở https://developer.apple.com/account → **Certificates, Identifiers & Profiles** → **Keys** → **+** → đặt tên, tích **Apple Push Notifications service (APNs)** → **Continue** → **Register** → **Download**. File `AuthKey_XXXXXXXXXX.p8` **chỉ tải được một lần**. Ghi lại **Key ID** (10 ký tự, trong tên file) và **Team ID** (góc trên bên phải trang Apple Developer).
3. Trong Firebase: biểu tượng bánh răng → **Project settings** → tab **Cloud Messaging** → mục **Apple app configuration** → **APNs Authentication Key** → **Upload**: chọn file `.p8`, nhập Key ID và Team ID. Một khóa dùng được cho cả môi trường development và production của Apple.
4. Trong Xcode, target của app → **Signing & Capabilities** → **+ Capability**: thêm **Push Notifications** và **Background Modes** (tích **Remote notifications**).

Nên thử trên iPhone thật: Simulator chỉ nhận push trên máy Mac chip Apple với Xcode 14 trở lên.

### Bước 4: kiểm tra FCM API (V1) đã bật

**Project settings** → tab **Cloud Messaging**: mục **Firebase Cloud Messaging API (V1)** phải ghi **Enabled** (project mới bật sẵn). Nếu ghi Disabled: bấm menu ⋮ cạnh đó → **Manage API in Google Cloud Console** → **Enable**.

Không cần "Cloud Messaging API (Legacy)" hay "Server key": Google đã tắt API cũ, framework dùng API V1.

### Bước 5: tạo file service account cho server

1. **Project settings** → tab **Service accounts**.
2. Mục **Firebase Admin SDK** → **Generate new private key** → **Generate key**.
3. Trình duyệt tải về một file tên dạng `shop-api-1a2b3-firebase-adminsdk-abcde-0123456789.json`.

Nếu nút bị khóa với thông báo về "organization policy" (tài khoản Google Workspace của công ty): quản trị viên phải cho phép tạo khóa (`iam.disableServiceAccountKeyCreation`) cho project này.

### Bước 6: đặt file vào dự án và bật push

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

Ở production, file được đưa lên server bằng secret của Docker (tài liệu deploy), không qua git, không nằm trong image.

**Nếu file bị lộ** (commit nhầm, gửi nhầm): vào https://console.cloud.google.com → chọn project → **IAM & Admin** → **Service Accounts** → tài khoản `firebase-adminsdk-...` → tab **Keys** → xóa khóa đó, rồi tạo khóa mới ở bước 5. Xóa file khỏi lịch sử git không đủ: khóa phải bị thu hồi.

### Bước 7: thử gửi từ Firebase (kiểm tra phía app)

Trước khi thử qua server, kiểm tra app mobile nhận được thông báo: app in token ra log → Firebase **Messaging** (menu bên trái, nhóm Run/Engage) → **Create your first campaign** → **Firebase Notification messages** → nhập tiêu đề, nội dung → **Send test message** → dán token → **Test**. Nhận được nghĩa là phần app và khóa APNs đã đúng; lỗi còn lại (nếu có) nằm ở server.

## 3. App mobile làm gì

1. Xin quyền hiển thị thông báo: iOS luôn cần; Android 13 trở lên cần quyền `POST_NOTIFICATIONS`.
2. Sau khi đăng nhập, mỗi lần mở app, và khi SDK báo token mới: gọi

   ```
   PUT /v1/push/devices/{token}
   Authorization: Bearer <access_token>
   {"platform": "android" | "ios", "locale": "vi-VN", "app_version": "1.2.0"}
   ```

   → `204`. Gọi lại nhiều lần không sao (cập nhật thời điểm thấy gần nhất). Token đã thuộc user khác (máy dùng chung) thì chuyển sang user hiện tại.
3. Khi logout: server **tự** xóa thiết bị của phiên đó. App nên gọi thêm `DELETE /v1/push/devices/{token}` trước khi logout, và `deleteToken()` của SDK.
4. Nhận thông báo:
   - App ở nền hoặc đã đóng: hệ điều hành tự hiện `notification.title`, `notification.body`. Người dùng bấm vào thì app mở và nhận `data`.
   - App đang mở: Android **không** tự hiện; iOS tùy cài đặt hiện trong app. App tự quyết hiện banner trong app hay chỉ cập nhật dữ liệu.
5. `data` luôn có `id` (UUID, cũng là collapse key), `event` (ví dụ `notes.moderated`), `ts`, cộng dữ liệu của module (ví dụ `note_id`). Mọi giá trị là chuỗi. Dùng `event` và các khóa này để mở đúng màn hình.

Flutter (rút gọn):

```dart
final fcm = FirebaseMessaging.instance;
await fcm.requestPermission();
Future<void> register(String token) => api.put('/v1/push/devices/$token',
    {'platform': Platform.isIOS ? 'ios' : 'android', 'locale': 'vi-VN', 'app_version': appVersion});

final token = await fcm.getToken();                 // iOS: cần APNs token, có thể trả null lúc đầu
if (token != null) await register(token);
fcm.onTokenRefresh.listen(register);

FirebaseMessaging.onMessage.listen((m) { /* app đang mở: m.data['event'] */ });
FirebaseMessaging.onMessageOpenedApp.listen((m) { /* người dùng bấm thông báo */ });
```

Kotlin (Android):

```kotlin
class PushService : FirebaseMessagingService() {
    override fun onNewToken(token: String) = registerWithApi(token)       // gọi PUT /v1/push/devices/{token}
    override fun onMessageReceived(m: RemoteMessage) { /* app đang mở: m.data["event"] */ }
}
FirebaseMessaging.getInstance().token.addOnSuccessListener { registerWithApi(it) }
```

## 4. Gửi từ module

```rust
use fw::prelude::*;

let message = PushMessage::new("notes.moderated", "Ghi chú của bạn", "\"Đi chợ\" đã được quản trị viên sửa")?
    .data("note_id", note.id.to_string())?;
ctx.push.send(&mut tx, owner_id, message).await?;    // trong transaction: gửi sau khi commit
```

- `category` (`<module>.<việc>`) bắt buộc; nó thành `data.event`.
- `data` chỉ nhận chuỗi; toàn bộ message tối đa 4096 byte (giới hạn của FCM). Sai thì `PushMessage::new`/`.data` trả lỗi ngay.
- `send_many(&mut tx, &user_ids, message)`: nhiều người; `send_now(user_id, &message)`: gửi ngay, không qua outbox, không thử lại.
- Push tắt (không có file service account): mọi lệnh gửi không làm gì, code không cần kiểm tra.
- Ví dụ thật: `modules/notes/src/application.rs`, hàm `push_if_moderated` (người có quyền `notes:manage` sửa hoặc xóa note của người khác thì chủ note nhận push).
- Không đặt dữ liệu nhạy cảm trong thông báo: nội dung đi qua máy chủ của Google, Apple và hiện trên màn hình khóa.

## 5. Framework tự làm

| Việc | Cách |
|---|---|
| Thử lại | Lỗi tạm thời của FCM (503, 500, mạng): thử lại theo backoff, chỉ với thiết bị chưa nhận; `QUOTA_EXCEEDED`: chờ ít nhất 60 giây |
| Token chết | FCM báo `UNREGISTERED` (app bị gỡ, token đổi): xóa thiết bị |
| Hạn sống | Chưa gửi được sau `PUSH_TTL_SECS` (1 ngày): bỏ. FCM cũng giữ thông báo cho máy offline tối đa thời gian đó |
| Trùng | Mỗi message có collapse key: máy chỉ giữ một bản nếu có bản trùng |
| Logout, ban, xóa tài khoản | Xóa thiết bị của phiên / của user |
| Thiết bị cũ | Mỗi ngày 04:00 UTC (`fw.push.cleanup`) xóa thiết bị không đăng ký lại sau `PUSH_DEVICE_STALE_DAYS` (60 ngày) |
| Giới hạn | Tối đa `PUSH_MAX_DEVICES_PER_USER` (20) thiết bị mỗi user |

Xem job: `cargo run -- jobs list --name fw.push.send`.

## 6. Biến môi trường

| Biến | Mặc định |
|---|---|
| `PUSH_FCM_CREDENTIALS_FILE` | không đặt = push tắt |
| `PUSH_TTL_SECS` | `86400` (tối đa `2419200` = 4 tuần) |
| `PUSH_MAX_DEVICES_PER_USER` | `20` |
| `PUSH_DEVICE_STALE_DAYS` | `60` |
| `PUSH_TIMEOUT_SECS` | `10` |
| `PUSH_BREAKER_FAILURES`, `PUSH_BREAKER_COOLDOWN_SECS` | `5`, `10` |
| `PUSH_FCM_ENDPOINT`, `PUSH_FCM_TOKEN_URL` | địa chỉ của Google; chỉ đổi khi test với FCM giả |

## 7. Sự cố thường gặp

| Hiện tượng (log của app) | Nguyên nhân, cách xử lý |
|---|---|
| App dừng: `PUSH_FCM_CREDENTIALS_FILE: cannot read ...` | Sai đường dẫn; đường dẫn tương đối tính từ thư mục chạy app |
| App dừng: `... not a service account key file` | File tải nhầm (ví dụ `google-services.json` của app mobile). Cần file ở bước 5 |
| `push configuration error`, `PERMISSION_DENIED` | FCM API (V1) chưa bật (bước 4), hoặc khóa đã bị xóa |
| `device cannot receive pushes from this Firebase project`, `SENDER_ID_MISMATCH` | App mobile dùng project Firebase khác với file service account (ví dụ app bản dev, server bản production) |
| `THIRD_PARTY_AUTH_ERROR` | Thiết bị iOS: khóa APNs chưa tải lên Firebase hoặc sai Key ID / Team ID (bước 3) |
| Không lỗi nhưng iOS không nhận | Thiếu capability Push Notifications trong Xcode, hoặc người dùng không cho phép thông báo |
| `dead push tokens removed` | Bình thường: app bị gỡ hoặc token đổi |
