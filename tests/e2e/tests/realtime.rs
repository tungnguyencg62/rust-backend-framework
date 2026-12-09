//! Realtime (fw-realtime with Centrifugo): tokens, channel policies,
//! publications through the outbox, disconnection on logout and ban.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use fw_e2e::Received;
use serde_json::{Value, json};

const FEED: &str = "greetings:feed";

fn claims(token: &str) -> Value {
    let payload = token.split('.').nth(1).expect("JWT payload");
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap()
}

#[tokio::test]
async fn connection_token_claims() {
    let Some(env) = fw_e2e::env() else { return };
    let user = env.new_user("rt-token").await;
    let res = env
        .post("/v1/realtime/token", &user, json!({}))
        .await
        .expect(200);
    let c = claims(res.body["token"].as_str().unwrap());
    assert_eq!(c["sub"], json!(user.id));
    assert_eq!(c["aud"], json!("centrifugo"));
    assert_eq!(c["iss"], json!("minimal"));
    assert_eq!(c["channels"], json!([format!("user:#{}", user.id)]));
    let ttl = c["exp"].as_i64().unwrap() - c["iat"].as_i64().unwrap();
    assert_eq!(ttl, 300);
}

#[tokio::test]
async fn subscription_tokens_follow_the_policies() {
    let Some(env) = fw_e2e::env() else { return };
    let user = env.new_user("rt-policy").await;
    let other = env.new_user("rt-policy2").await;
    let status = |channel: String| {
        let env = env.clone();
        let user = user.clone();
        async move {
            let res = env
                .post(
                    "/v1/realtime/subscribe-token",
                    &user,
                    json!({ "channel": channel }),
                )
                .await;
            (res.status.as_u16(), res.code().to_string())
        }
    };
    assert_eq!(status(FEED.into()).await.0, 200);
    assert_eq!(status(format!("user:#{}", user.id)).await.0, 200);
    assert_eq!(
        status("greetings:other".into()).await,
        (403, "forbidden".into())
    );
    assert_eq!(
        status(format!("user:#{}", other.id)).await,
        (403, "forbidden".into())
    );
    assert_eq!(status("nope:feed".into()).await, (403, "forbidden".into()));
    assert_eq!(
        status("no namespace".into()).await,
        (400, "bad_request".into())
    );
}

#[tokio::test]
async fn publications_reach_subscribers() {
    let Some(env) = fw_e2e::env() else { return };
    let author = env.new_user("rt-author").await;
    let reader = env.new_user("rt-reader").await;
    let mut author_ws = env.realtime(&author, &[FEED]).await;
    let mut reader_ws = env.realtime(&reader, &[FEED]).await;

    let created = env
        .post(
            "/v1/greetings",
            &author,
            json!({ "text": "hello realtime" }),
        )
        .await
        .expect(201);
    let id = created.body["id"].clone();

    // Every subscriber of the feed gets greetings.created, in the envelope.
    for ws in [&mut author_ws, &mut reader_ws] {
        let envelope = loop {
            let data = ws.expect_event(FEED, "greetings.created").await;
            if data["data"]["id"] == id {
                break data;
            }
        };
        assert!(
            envelope["id"].is_string() && envelope["ts"].is_string(),
            "{envelope}"
        );
        assert_eq!(envelope["data"]["text"], json!("hello realtime"));
    }

    // Only the author gets the personal notification from the job.
    let personal = format!("user:#{}", author.id);
    let data = author_ws
        .expect_event(&personal, "greetings.announced")
        .await;
    assert_eq!(data["data"]["greeting_id"], id);
}

#[tokio::test]
async fn logout_disconnects_with_reconnect_code() {
    let Some(env) = fw_e2e::env() else { return };
    let phone = env.new_user("rt-logout").await;
    let laptop = env.sign_in(&phone.email, fw_e2e::PASSWORD).await;
    let mut phone_ws = env.realtime(&phone, &[]).await;
    let mut laptop_ws = env.realtime(&laptop, &[]).await;

    env.post("/v1/auth/logout", &phone, json!({}))
        .await
        .expect(204);

    // Every connection of the user closes with 3011: clients reconnect.
    assert_eq!(phone_ws.expect_closed().await, 3011);
    assert_eq!(laptop_ws.expect_closed().await, 3011);
    // The logged-out session cannot get a new token; the other one can.
    let res = env.post("/v1/realtime/token", &phone, json!({})).await;
    assert_eq!((res.status.as_u16(), res.code()), (401, "session_revoked"));
    let _reconnected = env.realtime(&laptop, &[]).await;
}

#[tokio::test]
async fn ban_disconnects_with_terminal_code() {
    let Some(env) = fw_e2e::env() else { return };
    let admin = env.admin().await;
    let user = env.new_user("rt-ban").await;
    let mut ws = env.realtime(&user, &[FEED]).await;

    env.post(
        &format!("/v1/admin/users/{}/ban", user.id),
        &admin,
        json!({}),
    )
    .await
    .expect(204);

    // 3503: clients must not reconnect.
    match ws.next().await {
        Received::Closed(code) => assert_eq!(code, 3503),
        Received::Publication { .. } => assert_eq!(ws.expect_closed().await, 3503),
    }
    let res = env.post("/v1/realtime/token", &user, json!({})).await;
    assert_eq!(res.status.as_u16(), 401);
}
