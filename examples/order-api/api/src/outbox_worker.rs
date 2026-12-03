use std::{sync::Arc, time::Duration};

use sqlx::PgPool;

use crate::centrifugo::CentrifugoClient;

const POLL_INTERVAL: Duration = Duration::from_millis(500);
const BATCH_SIZE: i64 = 50;

#[derive(sqlx::FromRow)]
struct OutboxRow {
    id: i64,
    payload: serde_json::Value,
    customer_id: uuid::Uuid,
}

/// Chạy vô hạn, poll bảng outbox mỗi POLL_INTERVAL. Gọi bằng tokio::spawn,
/// không trả về — lỗi từng batch được log, không làm worker chết.
pub async fn run(db: PgPool, centrifugo: Arc<CentrifugoClient>) {
    loop {
        match process_batch(&db, &centrifugo).await {
            Ok(0) => tokio::time::sleep(POLL_INTERVAL).await,
            Ok(_) => {}
            Err(e) => {
                tracing::error!("outbox worker batch failed: {e}");
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        }
    }
}

async fn process_batch(db: &PgPool, centrifugo: &CentrifugoClient) -> Result<usize, sqlx::Error> {
    let mut tx = db.begin().await?;

    // JOIN sang orders để lấy customer_id — outbox không tự có channel/customer_id.
    // Hiện chỉ xử lý event của order (aggregate_type = 'order'); nếu sau này outbox
    // có thêm loại aggregate khác, chỗ này cần nhánh theo aggregate_type để tính
    // channel tương ứng, không thể gộp chung logic này.
    //
    // FOR UPDATE OF o: chỉ khóa row của outbox, KHÔNG khóa row orders đang JOIN tới
    // — nếu để FOR UPDATE trần, nó khóa cả hai bảng, dễ đụng độ/deadlock với
    // lock_order() (cũng SELECT ... FOR UPDATE trên orders) ở luồng đổi trạng thái.
    let rows: Vec<OutboxRow> = sqlx::query_as(
        r#"
        SELECT o.id, o.payload, ord.customer_id
        FROM outbox o
        JOIN orders ord ON ord.id = o.aggregate_id
        WHERE o.processed_at IS NULL AND o.aggregate_type = 'order'
        ORDER BY o.id
        LIMIT $1
        FOR UPDATE OF o SKIP LOCKED
        "#,
    )
    .bind(BATCH_SIZE)
    .fetch_all(&mut *tx)
    .await?;

    let count = rows.len();

    for row in rows {
        let channel = format!("orders:customer#{}", row.customer_id);

        match centrifugo.publish(&channel, row.payload.clone()).await {
            Ok(()) => {
                sqlx::query("UPDATE outbox SET processed_at = now() WHERE id = $1")
                    .bind(row.id)
                    .execute(&mut *tx)
                    .await?;
            }
            Err(e) => {
                tracing::warn!("failed to publish outbox event {}: {e}", row.id);
            }
        }
    }
    tx.commit().await?;
    Ok(count)
}
