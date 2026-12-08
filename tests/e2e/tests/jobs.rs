//! Background jobs (fw-jobs): a job enqueued in the request's transaction
//! runs shortly after.

use serde_json::json;

#[tokio::test]
async fn job_enqueued_with_the_greeting_runs() {
    let Some(env) = fw_e2e::env() else { return };
    let user = env.new_user("jobs").await;
    let created = env
        .post("/v1/greetings", &user, json!({ "text": "announce me" }))
        .await
        .expect(201);
    assert_eq!(created.body["announced_at"], json!(null));
    let path = format!("/v1/greetings/{}", created.body["id"].as_str().unwrap());

    // Job greetings.announce fills announced_at.
    fw_e2e::eventually("greetings.announce", || async {
        let res = env.get(&path, &user).await.expect(200);
        (!res.body["announced_at"].is_null()).then_some(())
    })
    .await;
}
