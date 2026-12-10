# secrets/

Thư mục cho các file bí mật khi chạy trên máy dev. Mọi file ở đây, trừ file
README này, đều bị `.gitignore` bỏ qua và **không bao giờ được commit**.

| File | Dùng cho | Hướng dẫn |
|---|---|---|
| `firebase-service-account.json` | Push notification (FCM) | `docs/push.md`, mục 2 |

Trên server production, các file này được đưa vào bằng secret của Docker
(xem tài liệu deploy), không chép bằng git.
