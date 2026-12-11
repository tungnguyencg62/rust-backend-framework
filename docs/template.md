# Template app: tạo dự án mới, phát hành phiên bản

Tài liệu này giải thích template hoạt động thế nào, cách thử nó, cách tạo tag phiên bản cho framework, và cách tạo dự án mới từ GitHub. Quyết định thiết kế nằm trong `docs/design.md`, mục 11 và 13.

## 1. Template là gì

Thư mục `template/` của repo này là **khung của một dự án mới**: workspace Cargo, `app/src/main.rs`, module mẫu `notes`, `docker-compose.yml`, `.env.example`, script tạo `.env`, `Dockerfile` và thư mục `deploy/` cho production. Những gì dự án sinh ra có sẵn (port, URL, phân quyền, job, realtime...) được liệt kê trong `template/docs/built-in.md`, file này cũng được chép vào mọi dự án. Nó không phải một phần của framework và không được build cùng framework.

[cargo-generate](https://github.com/cargo-generate/cargo-generate) là công cụ chép thư mục đó thành một dự án mới và thay các placeholder:

```mermaid
flowchart LR
    repo["repo framework<br/>(GitHub, tag v0.2.0)"] -->|"cargo generate ... template --name shop-api"| proj["shop-api/<br/>dự án mới, git riêng"]
    proj -->|"Cargo.toml: fw = { git, tag = v0.2.0 }"| repo
```

- Dự án mới là một repo git **riêng** của bạn. Nó không chứa code framework, chỉ trỏ tới framework qua dòng `fw = { git = "...", tag = "v0.2.0" }` trong `Cargo.toml`. Lần build đầu, Cargo tải framework đúng ở tag đó.
- Placeholder chỉ có ở 5 file (danh sách `include` trong `template/cargo-generate.toml`):

| File | Placeholder | Kết quả với `--name shop-api` |
|---|---|---|
| `app/Cargo.toml.liquid` → `app/Cargo.toml` | `name = "{{project-name}}"` | tên binary `shop-api`, cũng là tên app (issuer của token realtime) |
| `docker-compose.yml` | `name: {{project-name}}` | container và volume có tiền tố `shop-api-`, không lẫn với dự án khác |
| `deploy/docker-compose.yml` | `name: "{{project-name}}-prod"`, tên image | container `shop-api-prod-...`, image `shop-api:latest` |
| `docker/centrifugo/centrifugo.env` | issuer | `CENTRIFUGO_CLIENT_TOKEN_ISSUER=shop-api` |
| `README.md` | tiêu đề | `# shop-api` |

Mọi file khác được chép nguyên. `cargo-generate.toml` không được chép sang dự án mới.

`app/Cargo.toml` được lưu trong template với tên `Cargo.toml.liquid`; cargo-generate bỏ đuôi `.liquid` khi tạo dự án. Lý do: khi build, Cargo đọc mọi file `Cargo.toml` trong bản clone của repo framework, kể cả trong `template/`. Gặp `name = "{{project-name}}"`, Cargo in `error: invalid character` (build vẫn thành công nhưng dễ gây hiểu nhầm). File `.liquid` thì Cargo bỏ qua. Bản `v0.1.0` còn lỗi hiển thị này; từ `v0.2.0` thì không.

## 2. Cài cargo-generate (một lần)

```sh
cargo install cargo-generate
cargo generate --version          # cargo generate-generate 0.26.0 hoặc mới hơn
```

## 3. Thử ngay trên máy, chưa cần push

Dùng `--path` để lấy template từ thư mục local. Template trỏ tới một tag trên GitHub; để dùng code framework chưa phát hành trên máy, đổi dòng `fw` sang đường dẫn local:

```sh
cd /tmp
cargo generate --path /media/tungnguyen/DuLieu22/bt/rust/projects/download_git/rust-order-1-main/rust-backend-framework/template --name shop-api
cd shop-api
```

Mở `Cargo.toml`, sửa dòng `fw` thành (giữ nguyên `features`):

```toml
fw = { path = "/media/tungnguyen/DuLieu22/bt/rust/projects/download_git/rust-order-1-main/rust-backend-framework/crates/fw", features = ["openapi"] }
```

Rồi làm theo `README.md` của dự án vừa tạo:

```sh
bash scripts/init-env.sh
docker compose up -d
cargo run
```

Xong thì dọn: `docker compose down -v` (xóa container và dữ liệu), rồi xóa thư mục `/tmp/shop-api`.

> Script `scripts/check-template.sh` của repo framework làm đúng các bước trên một cách tự động (trừ phần Docker), để kiểm tra template sau mỗi lần sửa framework. `scripts/check-deploy.sh` làm thêm phần production: build image, chạy `deploy/docker-compose.yml`, gọi API qua Caddy.

## 4. Tạo tag phiên bản

Ví dụ dưới đây dùng `v0.2.0`, phiên bản hiện tại (`v0.1.0` là bản đầu tiên, đã phát hành). Tag là một cái tên gắn cố định vào một commit. Dự án dùng `tag = "v0.2.0"` thì luôn nhận đúng code của commit đó, kể cả khi `main` đã có thêm commit mới. Nhờ vậy, sửa framework không làm hỏng dự án đang dùng; dự án tự chọn lúc nâng cấp.

### Bước 1: kiểm tra mọi thứ đã commit và push

```sh
cd /media/tungnguyen/DuLieu22/bt/rust/projects/download_git/rust-order-1-main/rust-backend-framework
git status                    # phải là "nothing to commit, working tree clean"
git log --oneline -3          # commit mới nhất là commit muốn phát hành
git push origin main          # đẩy các commit lên GitHub trước
```

### Bước 2: tạo tag trên máy

```sh
git tag -a v0.2.0 -m "v0.2.0: email confirmation, Google and Apple sign-in, account deletion, push notifications (FCM), per-user rate limits, production deploy (Dockerfile, Caddy, Cloudflare Tunnel)"
```

- `-a`: tag có chú thích (annotated), lưu người tạo, ngày và lời nhắn. Nên dùng loại này cho phiên bản phát hành.
- Tag gắn vào commit hiện tại (`HEAD`).

Kiểm tra:

```sh
git tag                       # liệt kê tag: v0.1.0, v0.2.0
git show v0.2.0 --stat | head # tag gắn vào commit nào
```

### Bước 3: đẩy tag lên GitHub

`git push` bình thường **không** đẩy tag, phải đẩy riêng:

```sh
git push origin v0.2.0
```

Kiểm tra:

```sh
git ls-remote --tags origin   # có dòng .../refs/tags/v0.2.0
```

Hoặc mở `https://github.com/tungnguyencg62/rust-backend-framework/tags`. Muốn có trang phát hành kèm ghi chú: trên GitHub chọn **Releases → Draft a new release**, chọn tag `v0.2.0`, viết ghi chú, **Publish release** (không bắt buộc).

### Lưu ý

- **Repo phải public** để Cargo và cargo-generate tải được mà không cần đăng nhập. Nếu repo private, máy dùng framework cần quyền đọc repo (SSH key hoặc token) và thêm vào `~/.cargo/config.toml`:
  ```toml
  [net]
  git-fetch-with-cli = true
  ```
- **Không sửa tag đã phát hành.** Nếu phát hiện lỗi sau khi đã đẩy tag, sửa trên `main` và phát hành `v0.2.1`. Chỉ xóa tag khi chắc chắn chưa ai dùng:
  ```sh
  git tag -d v0.2.0                   # xóa trên máy
  git push origin --delete v0.2.0     # xóa trên GitHub
  ```

## 5. Tạo dự án mới từ GitHub

Sau khi có tag:

```sh
cd ~/projects
cargo generate --git https://github.com/tungnguyencg62/rust-backend-framework --tag v0.2.0 template --name shop-api
cd shop-api
bash scripts/init-env.sh
docker compose up -d
cargo run
```

- `--git ... template`: lấy thư mục con `template` của repo.
- `--tag v0.2.0`: lấy template của đúng phiên bản đó, khớp với dòng `fw = { ..., tag = "v0.2.0" }` bên trong.
- Không cần sửa dòng `fw` như ở mục 3.
- cargo-generate tạo sẵn một repo git trống trong `shop-api/`. Commit đầu tiên: `git add -A && git commit -m "Initial commit from template v0.2.0"`. `.env` đã nằm trong `.gitignore`.

## 6. Phát hành phiên bản tiếp theo

Quy ước số phiên bản (khi còn `0.x`):

| Thay đổi | Phiên bản | Ví dụ |
|---|---|---|
| Sửa lỗi, không đổi cách dùng | tăng số cuối | `v0.2.0` → `v0.2.1` |
| Đổi API, dự án cũ phải sửa code, hoặc thêm nhiều tính năng | tăng số giữa | `v0.2.1` → `v0.3.0` |

Trình tự, ví dụ cho `v0.3.0`:

1. Sửa `template/Cargo.toml`: `tag = "v0.3.0"`, và `version` trong `[workspace.package]` cùng các dòng `version = ` của crate nội bộ trong `Cargo.toml` gốc thành `0.3.0`.
2. Chạy `bash scripts/check-template.sh` (phải in `template OK`) và `bash scripts/check-deploy.sh` (phải in `deploy OK`).
3. Commit, `git push origin main`.
4. `git tag -a v0.3.0 -m "v0.3.0: ..."` rồi `git push origin v0.3.0`.

Dự án đã có nâng cấp bằng cách đổi `tag` trong `Cargo.toml` của nó, rồi `cargo build` và sửa theo ghi chú phát hành.

### Nâng cấp dự án tạo từ `v0.1.0` lên `v0.2.0`

1. Đổi `tag = "v0.1.0"` thành `tag = "v0.2.0"` trong `Cargo.toml` gốc, chạy `cargo build`. Code cũ biên dịch không cần sửa: template của `v0.1.0` đã được build với framework `v0.2.0`, qua clippy và test.
2. Lần chạy đầu, framework tạo thêm bảng của push notification (migration `fw_push`). Push tắt cho tới khi đặt `PUSH_FCM_CREDENTIALS_FILE`.
3. Framework có thêm `DELETE /v1/auth/me` (xóa tài khoản). Module có bảng chứa dữ liệu của user cần khai báo `user_data_erasers` (như `notes` trong template mới); nếu không, dữ liệu đó còn lại sau khi xóa tài khoản.
4. Tùy chọn: thêm `.per_user()` vào `RateLimit` của các route cần đăng nhập ([module.md](module.md), mục 4).
5. Các phần mới của template không tự có trong dự án cũ, vì dự án là bản chép tại lúc tạo. Muốn dùng, tạo một dự án tạm bằng `--tag v0.2.0` rồi chép sang:

| Muốn có | Chép từ dự án tạm |
|---|---|
| Xác nhận email, mẫu email tiếng Việt, Mailpit, Google, Apple | `docker-compose.yml` (service `auth`, `mailpit`, `mail-templates`), `docker/gotrue/templates/`, các biến `AUTH_*`, `SMTP_*` trong `.env.example`, `docs/auth.md` |
| Push notification | `secrets/`, dòng `secrets/` trong `.gitignore`, `PUSH_FCM_CREDENTIALS_FILE` trong `.env.example`, `docs/push.md` |
| Production | `Dockerfile`, `.dockerignore`, `deploy/`, `scripts/init-env.sh`, `docs/deploy.md`; đổi `{{project-name}}` trong `deploy/docker-compose.yml` thành tên dự án |


## 7. Sửa template

- Sửa trực tiếp trong `template/`. Thư mục này không phải member của workspace framework (`exclude` trong `Cargo.toml` gốc), nên `cargo build` ở repo framework không build nó.
- Thêm placeholder vào một file thì phải thêm file đó vào `include` của `template/cargo-generate.toml`. Nếu là `Cargo.toml`, đặt tên `Cargo.toml.liquid` (xem mục 1) và ghi tên **sau khi bỏ đuôi** vào `include`.
- Đổi namespace realtime của module `notes`: cập nhật `template/docker/centrifugo/centrifugo.env` (giữ `{{project-name}}` ở dòng issuer). `check-template.sh` báo nếu file này lệch với code.
- Sau mỗi lần sửa: `bash scripts/check-template.sh`.
