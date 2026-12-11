# Rust Backend Framework

Bộ khung để viết REST API bằng Rust, trên [Axum](https://github.com/tokio-rs/axum), PostgreSQL, [GoTrue](https://github.com/supabase/auth), Redis và [Centrifugo](https://centrifugal.dev). Phần chung của mọi dự án (đăng nhập, phân quyền, lỗi, job nền, realtime, vận hành) nằm trong framework; dự án chỉ viết module nghiệp vụ.

```rust
#[tokio::main]
async fn main() -> std::process::ExitCode {
    App::builder()
        .name(env!("CARGO_PKG_NAME"))
        .version(env!("CARGO_PKG_VERSION"))
        .module(notes::NotesModule)
        .module(tasks::TasksModule)
        .run()
        .await
}
```

## Tính năng

| Mảng | Có sẵn |
|---|---|
| Xác thực | Token của GoTrue (HS256), xác nhận email bằng mã hoặc link (mẫu tiếng Việt), quên mật khẩu, Google và Apple (native và qua trình duyệt), logout từng phiên, ban/unban, xóa tài khoản (`DELETE /v1/auth/me`, module tự khai báo dữ liệu cần xóa), danh sách thu hồi trên Redis |
| Phân quyền | Role và permission lưu trong DB, role `admin` và `member`, route quản trị `/v1/admin/...`, lệnh `create-admin`, `grant-role` |
| REST | Lỗi JSON thống nhất `{error: {code, message, details, request_id}}`, validation, phân trang cursor và số trang, CORS, giới hạn body, timeout |
| Rate limit | Sliding Window và Token Bucket (GCRA) trên Redis, theo IP hoặc theo user (`RateLimit::per_user()`); Redis lỗi thì cho qua (circuit breaker) |
| Job nền | Hàng đợi trên PostgreSQL, đẩy job trong cùng transaction, thử lại có backoff, timeout, độ ưu tiên, cron, CLI `jobs` |
| Realtime | Centrifugo: publish qua outbox, channel riêng của từng user, policy cho subscribe, cấu hình Centrifugo sinh từ code; logout và ban ngắt WebSocket |
| Push notification | Firebase Cloud Messaging cho Android và iOS (tùy chọn): thiết bị gắn với phiên đăng nhập, gửi qua outbox, xóa token chết, thử lại đúng thiết bị lỗi, dọn thiết bị cũ |
| Database | Migration của framework và mọi module gộp thành một chuỗi, chạy lúc khởi động |
| Vận hành | `/health`, `/ready`, lệnh `healthcheck`, log JSON có request id, tắt êm (graceful shutdown), OpenAPI và Swagger UI |
| Production | Dự án mới có `Dockerfile` (distroless, khoảng 60 MB) và `deploy/`: Caddy gom app, GoTrue, Centrifugo về một domain sau Cloudflare Tunnel, IP thật của client, lỗi JSON khi dịch vụ chưa chạy, script sao lưu |
| Lưu file | Chỉ có trait `Storage` (giữ chỗ) |

## Bắt đầu

```sh
cargo install cargo-generate
cargo generate --git https://github.com/tungnguyencg62/rust-backend-framework --tag v0.2.0 template --name shop-api
cd shop-api
bash scripts/init-env.sh && docker compose up -d && cargo run
```

Hướng dẫn từng bước, kèm gọi API và realtime: [docs/quickstart.md](docs/quickstart.md).

## Cách tổ chức

```mermaid
flowchart BT
    kernel[fw-kernel<br/>config, lỗi, log, DB, Redis, server]
    auth[fw-auth] --> kernel
    http[fw-http] --> kernel
    jobs[fw-jobs] --> kernel
    storage[fw-storage] --> kernel
    rbac[fw-rbac] --> auth & http & kernel
    realtime[fw-realtime] --> auth & http & jobs & rbac & kernel
    push[fw-push] --> auth & http & jobs & kernel
    fw["fw: App, Module, Ctx, CLI"] --> kernel & auth & http & jobs & rbac & realtime & push & storage
    app["dự án của bạn: app/ + modules/*"] --> fw
```

- Dự án chỉ phụ thuộc crate `fw`, qua git kèm tag phiên bản. Nâng cấp framework là đổi tag.
- Mỗi module là một crate và cài trait `Module`: khai báo route, migration, permission, job, lịch cron, namespace realtime. Framework gọi các khai báo đó lúc khởi động và đưa cho module một `Ctx` gồm pool DB, Redis, auth, RBAC, job, realtime.
- Module mẫu `notes` của template chia tầng `domain`, `application`, `infrastructure`, `http`.

```
crates/          # các crate của framework (fw là cửa vào)
template/        # khung dự án mới cho cargo-generate: workspace, module notes, docker-compose, Dockerfile, deploy/
tests/e2e/       # test end-to-end với dịch vụ thật
scripts/         # dev-stack.sh, e2e.sh, check-template.sh, check-deploy.sh
docs/            # tài liệu
examples/        # dự án cũ order-api, chỉ để tham khảo
```

## Tài liệu

| Tài liệu | Dành cho |
|---|---|
| [quickstart.md](docs/quickstart.md) | Tạo và chạy dự án đầu tiên |
| [template/docs/built-in.md](template/docs/built-in.md) | Dự án mới có sẵn những gì: port, URL, phân quyền, middleware, job, realtime, database, CLI |
| [template/docs/auth.md](template/docs/auth.md) | Đăng ký, xác nhận email, quên mật khẩu, Google, Apple, xóa tài khoản (cho app mobile) |
| [template/docs/push.md](template/docs/push.md) | Push notification: tạo project Firebase từng bước, đặt file ở đâu, app mobile, gửi từ module |
| [template/docs/deploy.md](template/docs/deploy.md) | Đưa lên production: Cloudflare Tunnel, Caddy, `deploy/.env`, cập nhật, sao lưu, sự cố |
| [module.md](docs/module.md) | Viết module: file nào làm gì, luồng request và job, sửa và thêm module |
| [template.md](docs/template.md) | cargo-generate, tạo tag phiên bản, nâng cấp framework |
| [fw.md](docs/fw.md) | Bên trong crate `fw`: khởi động, gọi module, chạy example để kiểm tra |
| [design.md](docs/design.md) | Mọi quyết định thiết kế và biến môi trường |
| `Phase_N.md` | Nhật ký từng giai đoạn phát triển: commit, luồng, kết quả kiểm tra, hạn chế |

## Phát triển framework

Cần Rust 1.94 trở lên và Docker.

```sh
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features     # unit test; test e2e tự bỏ qua khi không có hạ tầng

bash scripts/e2e.sh                       # test end-to-end: dựng hạ tầng, chạy example, chạy test, dọn
bash scripts/check-template.sh            # template sinh ra dự án biên dịch và qua test được
bash scripts/check-deploy.sh              # dự án sinh ra chạy được bằng deploy/docker-compose.yml (build image, gọi qua Caddy)
bash scripts/dev-stack.sh up              # hạ tầng để chạy example bằng tay (docs/fw.md, mục 5)
```

`scripts/e2e.sh` và `dev-stack.sh` dùng các port 5432, 6379, 8000, 8025, 8081, 9999 và 3000. `check-deploy.sh` dùng 18080, 18025 và 9988, chạy được cùng lúc với chúng.

## Phiên bản

Phiên bản hiện tại: `v0.2.0` (Phase 8–10: xác thực cho production, push notification, deploy; ghi chú trong `docs/Phase_8.md` đến `Phase_10.md`). Framework còn ở `0.x`: bản tăng số giữa (`0.3.0`) có thể đổi API. Cách phát hành và nâng cấp: [docs/template.md](docs/template.md), mục 4 và 6.
