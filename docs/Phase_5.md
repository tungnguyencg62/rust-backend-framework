# Phase 5: Background Jobs (`fw-jobs`)

Tài liệu tóm tắt Phase 5: kết quả là gì, code nằm ở đâu, và một job đi qua những bước nào từ lúc được tạo tới lúc xong. Các quyết định đã bàn trước khi code nằm trong `docs/design.md`, mục 8.

## 1. Kết quả của Phase 5

- Hàng đợi job trên PostgreSQL (`fw.jobs`), job được tạo trong cùng transaction với dữ liệu nghiệp vụ.
- Trait `Job` với state riêng của module, `JobError` ba loại (thử lại, thử lại sau đúng thời gian, vĩnh viễn).
- Worker: chạy song song có giới hạn, timeout từng loại job, bắt panic, backoff lũy thừa có jitter, độ ưu tiên.
- An toàn khi deploy và sự cố: worker chỉ nhận job nó biết, trả job về hàng đợi khi tắt, nhận lại job của worker chết.
- `unique_key` gom các job trùng đang chờ hoặc đang chạy.
- Job định kỳ: cron 5 trường UTC và `every`, đúng một job mỗi mốc khi chạy nhiều instance, mặc định bỏ qua mốc khi lần trước chưa xong, tùy chọn `allow_overlap` và `catch_up`.
- Job dọn dẹp có sẵn `fw.jobs.cleanup`.
- Chế độ chạy `serve`, `serve --no-jobs`, `worker`; lệnh `app jobs list|show|retry|cancel|purge-dead`.

## 2. Cấu trúc code

```
crates/jobs/                             ← crate mới
├── migrations/20261206000001_fw_jobs.*  # fw.jobs (+4 index), fw.cron_state
└── src/
    ├── lib.rs
    ├── config.rs      # JobsConfig
    ├── job.rs         # Job, JobError, JobContext, default_backoff  (+ test)
    ├── enqueue.rs     # enqueue, enqueue_with, Enqueue, Enqueued, Jobs
    ├── handler.rs     # JobHandler, Registry, validate_name  (+ test)
    ├── store.rs       # toàn bộ SQL: claim, done, failed, reap, release, cleanup, admin  (+ test)
    ├── worker.rs      # Worker  (+ test)
    ├── schedule.rs    # Schedule, Schedules, Scheduler  (+ test)
    └── builtin.rs     # fw.jobs.cleanup
crates/fw/src/
├── app.rs             # start() dùng chung, start_background(), serve(with_jobs), worker()
├── cli.rs             # serve --no-jobs, worker, jobs ...
├── jobs_cli.rs        # in bảng, gọi store
├── module.rs          # Module::jobs(ctx), Module::schedules(), Ctx.jobs
└── lib.rs             # fw::jobs, prelude: Job, JobContext, JobError, JobHandler, Schedule, Enqueue
```

```mermaid
flowchart LR
    job[job.rs] --> handler[handler.rs]
    job --> enqueue[enqueue.rs]
    handler --> worker[worker.rs]
    store[store.rs] --> worker
    enqueue --> schedule[schedule.rs]
    handler --> schedule
    handler --> builtin[builtin.rs]
    store --> builtin
```

`fw-jobs` chỉ phụ thuộc `fw-kernel`. Mọi câu SQL nằm trong `store.rs` (trừ hai câu của bộ lập lịch), nên đọc một file là thấy toàn bộ cách dùng bảng.

## 3. Thứ tự commit

| Commit | Nội dung |
|---|---|
| 5.1 | Ghi các quyết định đã bàn vào `design.md` |
| 5.2 | Manifest, `JobsConfig`, migration |
| 5.3 | `Job`, `JobError`, `JobContext`, backoff mặc định |
| 5.4 | API đẩy job, `unique_key` |
| 5.5 | `JobHandler` (state có kiểu), `Registry` |
| 5.6 | SQL của worker và CLI |
| 5.7 | `Worker` |
| 5.8 | Lịch cron và `Scheduler` |
| 5.9 | Job dọn dẹp có sẵn |
| 5.10 | Nối vào crate `fw`: `Module::jobs/schedules`, `Ctx.jobs`, pool riêng, `serve --no-jobs`, `worker` |
| 5.11 | Lệnh `app jobs ...` |
| 5.12 | Ví dụ dùng job trong transaction và lịch cron (kèm sửa `&mut tx` trong doc) |
| 5.13 | Cập nhật `design.md` |
| 5.14 | Tài liệu này |

## 4. Vòng đời một job

```mermaid
sequenceDiagram
    participant H as Handler HTTP
    participant D as PostgreSQL
    participant W as Worker
    participant J as Job::run
    H->>D: BEGIN; INSERT dữ liệu; INSERT fw.jobs (pending); COMMIT
    loop mỗi JOBS_POLL_INTERVAL_MS, hoặc ngay khi có chỗ trống
        W->>D: UPDATE ... FROM (SELECT ... FOR UPDATE SKIP LOCKED LIMIT chỗ_trống)<br/>status=running, attempts+1, locked_until=now()+TIMEOUT+30s, locked_by=worker
    end
    W->>J: tokio::spawn, timeout(TIMEOUT)
    alt Ok
        W->>D: done (nếu locked_by và attempts còn khớp)
    else Retry / panic / timeout
        W->>D: pending, run_at = now() + backoff × (0.8..1.2), last_error
    else RetryAfter(d)
        W->>D: pending, run_at = now() + d
    else Permanent / hết lượt
        W->>D: dead, finished_at, last_error
    end
```

Điểm chính:
- Nhận job và ghi kết quả là hai câu SQL ngắn, commit ngay. Job chạy khi không giữ transaction hay lock nào.
- Ghi kết quả có điều kiện `locked_by` và `attempts` khớp với lần nhận. Worker bị treo quá thời hạn mà sau đó chạy xong thì không ghi đè kết quả của lần chạy sau.
- Thời hạn giữ dài hơn `TIMEOUT` 30 giây. Job quá `TIMEOUT` đã bị hủy trước khi worker khác có thể nhận, nên không có hai worker chạy cùng một job.

### Các vòng lặp của worker

```text
mỗi 15 giây: job running quá hạn giữ → pending (hoặc dead nếu hết lượt)
nhận đúng số chỗ trống
  nhận đủ một lô và còn chỗ  → nhận tiếp ngay
  hết chỗ                   → chờ tới khi một job xong
  còn chỗ, hàng đợi trống    → chờ JOBS_POLL_INTERVAL_MS
lỗi DB khi nhận              → chờ 0,5s, 1s, 2s... tối đa 10s
```

### Khi tắt

```mermaid
sequenceDiagram
    participant OS
    participant W as Worker
    participant D as PostgreSQL
    OS->>W: SIGTERM
    W->>W: ngừng nhận job mới
    W->>W: chờ job đang chạy, tối đa SHUTDOWN_TIMEOUT_SECS
    W->>W: hủy job chưa xong
    W->>D: UPDATE pending, attempts − 1 WHERE locked_by = worker
```

Job bị trả lại chạy ngay ở instance tiếp theo, không phải chờ hết thời hạn giữ, và không bị tính một lượt thử.

## 5. Viết job

Ví dụ đầy đủ: `crates/fw/examples/minimal/main.rs`.

```rust
#[derive(Serialize, Deserialize)]
struct AnnounceGreeting { greeting_id: Uuid }

impl Job for AnnounceGreeting {
    const NAME: &'static str = "greetings.announce";
    type State = JobState;            // state riêng của module

    async fn run(self, state: &JobState, _ctx: &JobContext) -> Result<(), JobError> {
        // Idempotent: chạy hai lần không đổi gì
        sqlx::query("UPDATE example_greetings SET announced_at = now()
                     WHERE id = $1 AND announced_at IS NULL")
            .bind(self.greeting_id).execute(&state.db).await?;   // lỗi DB → thử lại
        Ok(())
    }
}

impl Module for GreetingsModule {
    fn jobs(&self, ctx: &Ctx) -> Vec<JobHandler> {
        let state = JobState { db: ctx.db.clone() };   // ctx.db là pool của worker
        vec![JobHandler::new::<AnnounceGreeting>(state.clone()),
             JobHandler::new::<CountGreetings>(state)]
    }
    fn schedules(&self) -> Vec<Schedule> {
        vec![Schedule::cron("greetings.count", "* * * * *", CountGreetings)]
    }
}

// Trong handler tạo greeting
let mut tx = s.db.begin().await?;
let row = /* INSERT ... */;
fw::jobs::enqueue(&mut tx, &AnnounceGreeting { greeting_id: row.id }).await?;
tx.commit().await?;
```

Tùy chọn của một loại job, đều có mặc định:

```rust
const MAX_ATTEMPTS: u32 = 10;
const TIMEOUT: Duration = Duration::from_secs(300);
const PRIORITY: i16 = 0;                 // nhỏ hơn chạy trước
fn backoff(attempt: u32) -> Duration      // mặc định 15s × 2^(n−1), tối đa 1h
```

Tùy chọn của một lần đẩy job:

```rust
fw::jobs::enqueue_with(&mut tx, &job, Enqueue::new()
    .delay(Duration::from_secs(3600))     // hoặc .run_at(t)
    .priority(-10)
    .max_attempts(3)
    .unique_key(format!("reindex:{post_id}")))
```

## 6. Job định kỳ

```mermaid
sequenceDiagram
    participant A as Instance A
    participant B as Instance B
    participant D as PostgreSQL
    Note over A,B: cả hai đọc now() của Postgres và tính cùng mốc T
    A->>D: BEGIN; upsert fw.cron_state SET last_tick=T WHERE last_tick < T → 1 dòng
    A->>D: INSERT job (unique_key = schedule:<tên>); COMMIT
    B->>D: upsert ... WHERE last_tick < T → 0 dòng (đã có T)
    Note over B: không làm gì
```

| Tình huống | Mặc định | Tùy chọn |
|---|---|---|
| Lần trước còn `pending` hoặc `running` khi tới mốc mới | Bỏ qua mốc, log `previous run still active, tick skipped` | `.allow_overlap()` |
| Mọi instance tắt qua một hoặc nhiều mốc | Bỏ qua | `.catch_up()`: chạy bù **một** lần cho mốc gần nhất khi khởi động |
| Lịch mới thêm vào | Bắt đầu từ mốc kế tiếp | Kể cả với `.catch_up()`, lần deploy đầu không chạy bù |

- Cron 5 trường, chỉ UTC; mẫu có trường giây bị từ chối lúc khởi động. `every` tối thiểu 1 giây, mốc là bội số của chu kỳ tính từ epoch.
- Lịch dùng job chưa đăng ký, biểu thức sai, trùng tên: app dừng lúc khởi động.

## 7. Chạy và vận hành

```
app serve             # API + worker + bộ lập lịch
app serve --no-jobs   # chỉ API
app worker            # chỉ worker + bộ lập lịch

app jobs list --status dead
      ID  STATUS     NAME                                TRIES  RUN AT (UTC)          LAST ERROR
       8  dead       tmp.flaky                            1/10  2026-12-05 13:04:04   invalid payload: missing field `fail_until`
       6  dead       tmp.slow                              1/1  2026-12-05 13:04:04   timed out after 2s
       5  dead       tmp.panic                             2/2  2026-12-05 13:04:06   job panicked: boom in job
app jobs show 6              # JSON đầy đủ, có payload
app jobs retry 4             # dead/cancelled → pending, attempts = 0
app jobs cancel 9            # chỉ job pending
app jobs purge-dead --older-than-days 30
```

Khi chạy cả API lẫn worker trong một process, worker và state của job dùng pool riêng (`JOBS_DB_MAX_CONNECTIONS`, mặc định 6), nên job không chiếm kết nối của request HTTP.

## 8. Đã kiểm tra

**Unit test** (12 test trong `fw-jobs`): backoff, `?` cho ra `Retry`, giải mã payload và chạy với state, payload sai là `Permanent`, kiểm tra tên job và registry, trạng thái, cắt `last_error` đúng ranh giới ký tự UTF-8, mốc cron UTC và `every`, chỉ chấp nhận cron 5 trường, kiểm tra lịch, backoff khi lỗi DB.

**Chạy thật** với Postgres 18, GoTrue v2.197 và Redis 8.6 trong container tạm (đã xóa sau khi xong). Các job thử (`tmp.*`) được thêm tạm vào ví dụ và gỡ trước khi commit.

| Tình huống | Kết quả |
|---|---|
| Tạo greeting | Job `greetings.announce` được tạo cùng transaction, chạy xong trong khoảng 1 giây, `announced_at` có giá trị |
| Tạo greeting không hợp lệ (422) | Không có greeting, không có job |
| Cron `* * * * *` | Một job đầu mỗi phút; `fw.cron_state` ghi mốc |
| Job lỗi 2 lần rồi thành công (`fail_until: 3`) | `done` ở lần 3 |
| Job lỗi hết 3 lượt | `dead`, `flaky on attempt 3` |
| Job panic | `dead` sau 2 lượt, `job panicked: boom in job` |
| Job chạy 10 giây với `TIMEOUT` 2 giây | `dead`, `timed out after 2s` |
| `JobError::permanent` | `dead` ngay ở lượt 1 |
| Payload sai kiểu | `dead` ngay, `invalid payload: missing field ...` |
| Tên job không ai đăng ký | Nằm `pending`, `attempts = 0` (không bị chuyển `dead`) |
| Log | Lỗi còn lượt mức `warn` (5), chuyển `dead` mức `error` (5) |
| Jitter của backoff 1 giây, 12 job | Từ 0,89 đến 1,29 giây |
| 3 lần enqueue cùng `unique_key` khi job còn chạy | Cùng id, `duplicate: true` cho lần 2 và 3; sau khi job xong thì tạo được job mới |
| 8 job, `JOBS_CONCURRENCY=4` | Tối đa 4 job chạy cùng lúc |
| Hai job ưu tiên −10 và 10 | −10 chạy trước |
| CLI `list --status dead`, `show`, `retry` job dead | Bảng như mục 7; retry đưa job về `pending`, chạy lại |
| CLI `cancel` job dead / `retry` job done / id không tồn tại | `job 8 is dead; expected pending` / `job 2 is done; expected dead or cancelled` / `job 999 not found` |
| SIGTERM khi job 3 giây đang chạy, grace 3 giây | Job chạy xong, `done` |
| SIGTERM với grace 1 giây | `grace period over`, job về `pending` với `attempts = 0`; khởi động lại thì chạy ngay và `done` |
| `kill -9` khi job đang chạy, hạn giữ hết | Worker mới log `job lease expired`, job về `pending` và chạy lại |
| `serve --no-jobs` | `/health` 200, không có worker, job nằm `pending` sau 3 giây |
| `worker` | Không mở cổng HTTP, chạy job mà `serve --no-jobs` để lại |
| Hai instance `worker`, lịch `every 2s` với job 5 giây | Chỉ 1 job được tạo, 9 mốc bị bỏ qua, không lúc nào có hai lần chạy chồng nhau |
| Hai instance, lịch `every 10s` | 2 mốc → 2 job (không trùng giữa hai instance) |
| Tắt cả hai 25 giây (lỡ 2 mốc), bật lại một instance có `.catch_up()` | Chạy bù đúng 1 lần, log `catching up a missed tick` |

## 9. Hạn chế còn lại

- Một hàng đợi duy nhất (`default`); cột `queue` có sẵn cho sau này.
- Polling thay vì `LISTEN/NOTIFY`: job mới chờ tối đa `JOBS_POLL_INTERVAL_MS` (500 ms) mới được nhận.
- Job đang chạy không hủy được, chỉ có timeout.
- Job chỉ chạy **ít nhất một lần**; đúng một lần thật sự (đánh dấu `done` trong cùng transaction với việc của job) chưa có.
- Cron chỉ UTC.
- Bộ lập lịch đọc `now()` của Postgres mỗi lần thức dậy, nên khi DB không truy cập được thì không tạo job định kỳ.
- Không có metric hay REST API cho job; xem qua log, CLI và Adminer.
- Chưa có integration test tự động; bảng ở mục 8 làm thủ công.
- Khi kiểm tra, healthcheck Postgres của compose cũ lại báo healthy quá sớm (đã ghi để sửa ở Phase 7).
