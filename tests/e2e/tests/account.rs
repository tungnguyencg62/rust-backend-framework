//! Account deletion: `DELETE /v1/auth/me` and the job `fw.users.delete`.

use reqwest::Method;
use serde_json::json;

#[tokio::test]
async fn deleting_an_account_removes_the_user_and_their_data() {
    let Some(env) = fw_e2e::env() else { return };
    let user = env.new_user("account-delete").await;
    let other_session = env.sign_in(&user.email, fw_e2e::PASSWORD).await;
    let greeting = env
        .post("/v1/greetings", &user, json!({ "text": "delete me" }))
        .await
        .expect(201);
    let greeting_path = format!("/v1/greetings/{}", greeting.body["id"].as_str().unwrap());
    let mut ws = env.realtime(&user, &[]).await;

    env.call(Method::DELETE, "/v1/auth/me", Some(&user.token), None)
        .await
        .expect(202);

    // Every session stops at once.
    for session in [&user, &other_session] {
        let res = env.get("/v1/auth/me", session).await;
        assert_eq!((res.status.as_u16(), res.code()), (401, "session_revoked"));
    }

    // The job deletes the GoTrue user, the module data, and closes the
    // realtime connection with the terminal code.
    assert_eq!(ws.expect_closed().await, 3503);
    fw_e2e::eventually("GoTrue user deleted", || async {
        let res = env.try_sign_in(&user.email, fw_e2e::PASSWORD).await;
        (res.body["error_code"] == json!("invalid_credentials")).then_some(())
    })
    .await;
    env.call(Method::GET, &greeting_path, None, None)
        .await
        .expect(404);

    // The email can be used again, by a new user.
    let again = env.sign_up(&user.email).await;
    assert_ne!(again.body["id"], json!(user.id));
}

#[tokio::test]
async fn the_last_admin_cannot_delete_their_account() {
    let Some(env) = fw_e2e::env() else { return };
    let admin = env.admin().await;
    let res = env
        .call(Method::DELETE, "/v1/auth/me", Some(&admin.token), None)
        .await;
    assert_eq!((res.status.as_u16(), res.code()), (409, "rbac.last_admin"));
    env.get("/v1/auth/me", &admin).await.expect(200);
}

#[tokio::test]
async fn deleting_requires_a_token() {
    let Some(env) = fw_e2e::env() else { return };
    let res = env.call(Method::DELETE, "/v1/auth/me", None, None).await;
    assert_eq!((res.status.as_u16(), res.code()), (401, "unauthorized"));
}
