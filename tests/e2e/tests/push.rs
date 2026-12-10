//! Push notifications (fw-push) against the fake FCM started by
//! `scripts/e2e.sh`. The example's job `greetings.announce` sends a push to
//! the greeting's author.

use std::time::Duration;

use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

fn token(prefix: &str) -> String {
    format!("{prefix}{}", Uuid::now_v7().simple())
}

/// Creates a greeting; its announce job pushes to the author.
async fn trigger_push(env: &fw_e2e::Env, user: &fw_e2e::User) -> String {
    let res = env
        .post("/v1/greetings", user, json!({ "text": "push me" }))
        .await
        .expect(201);
    res.body["id"].as_str().unwrap().to_string()
}

async fn wait_push(env: &fw_e2e::Env, token: &str, greeting: &str, within: Duration) -> Value {
    fw_e2e::eventually_within(within, &format!("push to {token}"), || async {
        env.pushes_to(token)
            .await
            .into_iter()
            .find(|m| m["data"]["greeting_id"] == greeting)
    })
    .await
}

#[tokio::test]
async fn devices_are_registered_listed_and_removed() {
    let Some(env) = fw_e2e::env() else { return };
    let user = env.new_user("push-devices").await;
    let a = token("dev-a-");
    let b = token("dev-b-");
    env.register_device(&user, &a).await;
    env.register_device(&user, &b).await;
    env.register_device(&user, &a).await; // again: idempotent
    let mut tokens = env.device_tokens(&user).await;
    tokens.sort();
    let mut expected = vec![a.clone(), b.clone()];
    expected.sort();
    assert_eq!(tokens, expected);

    let path = format!("/v1/push/devices/{a}");
    env.call(Method::DELETE, &path, Some(&user.token), None)
        .await
        .expect(204);
    env.call(Method::DELETE, &path, Some(&user.token), None)
        .await
        .expect(204); // unknown: still 204
    assert_eq!(env.device_tokens(&user).await, vec![b]);

    // Bad input.
    let res = env
        .call(
            Method::PUT,
            &format!("/v1/push/devices/{}", token("x-")),
            Some(&user.token),
            Some(json!({ "platform": "windows" })),
        )
        .await;
    assert_eq!(res.status.as_u16(), 400, "{}", res.body);
    let res = env
        .call(
            Method::PUT,
            "/v1/push/devices/has%20space",
            Some(&user.token),
            Some(json!({ "platform": "ios" })),
        )
        .await;
    assert_eq!(
        (res.status.as_u16(), res.code()),
        (422, "validation_failed")
    );
    let res = env.call(Method::GET, "/v1/push/devices", None, None).await;
    assert_eq!(res.status.as_u16(), 401);
}

#[tokio::test]
async fn a_job_pushes_to_the_authors_devices() {
    let Some(env) = fw_e2e::env() else { return };
    let user = env.new_user("push-send").await;
    let device = token("ok-");
    env.register_device(&user, &device).await;

    let greeting = trigger_push(&env, &user).await;
    let message = wait_push(&env, &device, &greeting, fw_e2e::WAIT).await;
    assert_eq!(
        message["notification"]["title"],
        json!("Lời chào đã được đăng")
    );
    assert_eq!(message["data"]["event"], json!("greetings.announced"));
    let id = message["data"]["id"].as_str().unwrap();
    assert!(message["data"]["ts"].is_string());
    // The message id is the collapse key on both platforms.
    assert_eq!(message["android"]["collapse_key"], json!(id));
    assert_eq!(message["apns"]["headers"]["apns-collapse-id"], json!(id));
    assert!(message["android"]["ttl"].as_str().unwrap().ends_with('s'));
}

#[tokio::test]
async fn dead_tokens_are_removed() {
    let Some(env) = fw_e2e::env() else { return };
    let user = env.new_user("push-dead").await;
    let dead = token("unregistered-");
    let alive = token("ok-");
    env.register_device(&user, &dead).await;
    env.register_device(&user, &alive).await;

    let greeting = trigger_push(&env, &user).await;
    wait_push(&env, &alive, &greeting, fw_e2e::WAIT).await;
    fw_e2e::eventually("dead token removed", || async {
        (env.device_tokens(&user).await == vec![alive.clone()]).then_some(())
    })
    .await;
}

#[tokio::test]
async fn a_temporary_failure_is_retried_for_that_device_only() {
    let Some(env) = fw_e2e::env() else { return };
    let user = env.new_user("push-retry").await;
    let flaky = token("unavailable-once-");
    let fine = token("ok-");
    env.register_device(&user, &flaky).await;
    env.register_device(&user, &fine).await;

    let greeting = trigger_push(&env, &user).await;
    wait_push(&env, &fine, &greeting, fw_e2e::WAIT).await;
    // First retry after about 15 s (backoff, ±20% jitter).
    wait_push(&env, &flaky, &greeting, Duration::from_secs(40)).await;
    let to_fine = env.pushes_to(&fine).await;
    let count = to_fine
        .iter()
        .filter(|m| m["data"]["greeting_id"] == greeting.as_str())
        .count();
    assert_eq!(
        count, 1,
        "the device that got the message is not sent it again"
    );
}

#[tokio::test]
async fn logout_removes_the_sessions_devices() {
    let Some(env) = fw_e2e::env() else { return };
    let phone = env.new_user("push-logout").await;
    let laptop = env.sign_in(&phone.email, fw_e2e::PASSWORD).await;
    let phone_token = token("ok-phone-");
    let laptop_token = token("ok-laptop-");
    env.register_device(&phone, &phone_token).await;
    env.register_device(&laptop, &laptop_token).await;

    env.post("/v1/auth/logout", &phone, json!({}))
        .await
        .expect(204);
    assert_eq!(env.device_tokens(&laptop).await, vec![laptop_token.clone()]);

    let greeting = trigger_push(&env, &laptop).await;
    wait_push(&env, &laptop_token, &greeting, fw_e2e::WAIT).await;
    let to_phone = env.pushes_to(&phone_token).await;
    assert!(to_phone.is_empty(), "the logged-out phone got {to_phone:?}");
}

#[tokio::test]
async fn a_token_moves_to_the_user_who_registers_it_last() {
    let Some(env) = fw_e2e::env() else { return };
    let first = env.new_user("push-shared-a").await;
    let second = env.new_user("push-shared-b").await;
    let shared = token("ok-shared-");
    env.register_device(&first, &shared).await;
    env.register_device(&second, &shared).await;
    assert!(env.device_tokens(&first).await.is_empty());
    assert_eq!(env.device_tokens(&second).await, vec![shared]);
}
