//! Error format, request ids, limits (fw-kernel, fw-http).

use reqwest::Method;
use reqwest::header::{CONTENT_TYPE, RETRY_AFTER};
use serde_json::json;

#[tokio::test]
async fn health_and_readiness() {
    let Some(env) = fw_e2e::env() else { return };
    env.call(Method::GET, "/health", None, None)
        .await
        .expect(200);
    let ready = env
        .call(Method::GET, "/ready", None, None)
        .await
        .expect(200);
    assert_eq!(ready.body["checks"]["database"], json!("ok"));
    assert_eq!(ready.body["checks"]["redis"], json!("ok"));
}

#[tokio::test]
async fn unknown_routes_and_methods_answer_json() {
    let Some(env) = fw_e2e::env() else { return };
    let res = env.call(Method::GET, "/v1/nope", None, None).await;
    assert_eq!((res.status.as_u16(), res.code()), (404, "not_found"));
    let res = env.call(Method::PUT, "/v1/greetings", None, None).await;
    assert_eq!(
        (res.status.as_u16(), res.code()),
        (405, "method_not_allowed")
    );
}

#[tokio::test]
async fn request_ids_are_echoed() {
    let Some(env) = fw_e2e::env() else { return };
    let res = env
        .raw(Method::GET, "/v1/nope")
        .header("x-request-id", "e2e-req-42")
        .send()
        .await
        .unwrap();
    assert_eq!(res.headers()["x-request-id"], "e2e-req-42");
    let body: serde_json::Value = res.json().await.unwrap();
    assert_eq!(body["error"]["request_id"], json!("e2e-req-42"));

    // Generated when absent.
    let res = env.call(Method::GET, "/v1/nope", None, None).await;
    assert!(res.headers.contains_key("x-request-id"));
}

#[tokio::test]
async fn bad_bodies() {
    let Some(env) = fw_e2e::env() else { return };
    let user = env.new_user("http-bodies").await;

    // Wrong type: 400, not 422.
    let res = env.post("/v1/greetings", &user, json!({ "text": 5 })).await;
    assert_eq!((res.status.as_u16(), res.code()), (400, "bad_request"));

    // Malformed JSON.
    let res = env
        .raw(Method::POST, "/v1/greetings")
        .bearer_auth(&user.token)
        .header(CONTENT_TYPE, "application/json")
        .body("{\"text\":")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 400);

    // Not JSON at all.
    let res = env
        .raw(Method::POST, "/v1/greetings")
        .bearer_auth(&user.token)
        .header(CONTENT_TYPE, "text/plain")
        .body("hello")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 415);

    // One byte over HTTP_BODY_LIMIT_BYTES (2 MiB). Exactly one: the server
    // has then read the whole body when it answers, so closing the connection
    // cannot reset it while the client is still uploading.
    let limit = 2 * 1024 * 1024;
    let filler = "x".repeat(limit + 1 - r#"{"text":""}"#.len());
    let body = format!(r#"{{"text":"{filler}"}}"#);
    assert_eq!(body.len(), limit + 1);
    let res = env
        .raw(Method::POST, "/v1/greetings")
        .bearer_auth(&user.token)
        .header(CONTENT_TYPE, "application/json")
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 413);
    let error: serde_json::Value = res.json().await.unwrap();
    assert_eq!(error["error"]["code"], json!("payload_too_large"));

    // Path parameter that is not a UUID.
    let res = env.get("/v1/greetings/not-a-uuid", &user).await;
    assert_eq!((res.status.as_u16(), res.code()), (400, "bad_request"));
}

#[tokio::test]
async fn validation_errors_list_the_fields() {
    let Some(env) = fw_e2e::env() else { return };
    let user = env.new_user("http-validation").await;
    let res = env
        .post("/v1/greetings", &user, json!({ "text": "   " }))
        .await;
    assert_eq!(
        (res.status.as_u16(), res.code()),
        (422, "validation_failed")
    );
    assert_eq!(res.body["error"]["details"][0]["field"], json!("text"));
    assert_eq!(res.body["error"]["details"][0]["code"], json!("blank"));
}

#[tokio::test]
async fn per_user_rate_limit() {
    let Some(env) = fw_e2e::env() else { return };
    let user = env.new_user("http-ratelimit").await;
    // The example allows bursts of 3 creations per user, then 10 a minute.
    for i in 0..3 {
        env.post(
            "/v1/greetings",
            &user,
            json!({ "text": format!("burst {i}") }),
        )
        .await
        .expect(201);
    }
    let res = env
        .post("/v1/greetings", &user, json!({ "text": "one too many" }))
        .await;
    assert_eq!((res.status.as_u16(), res.code()), (429, "rate_limited"));
    let retry_after: u64 = res.headers[RETRY_AFTER].to_str().unwrap().parse().unwrap();
    assert!((1..=60).contains(&retry_after), "Retry-After {retry_after}");

    // Another user has their own budget.
    let other = env.new_user("http-ratelimit2").await;
    env.post("/v1/greetings", &other, json!({ "text": "fine" }))
        .await
        .expect(201);
}

#[tokio::test]
async fn both_kinds_of_pagination() {
    let Some(env) = fw_e2e::env() else { return };
    let user = env.new_user("http-pages").await;
    for i in 0..3 {
        env.post(
            "/v1/greetings",
            &user,
            json!({ "text": format!("page {i}") }),
        )
        .await
        .expect(201);
    }

    let first = env.get("/v1/greetings?limit=2", &user).await.expect(200);
    assert_eq!(first.body["items"].as_array().unwrap().len(), 2);
    let cursor = first.body["next_cursor"]
        .as_str()
        .expect("next_cursor")
        .to_string();
    let second = env
        .get(&format!("/v1/greetings?limit=2&cursor={cursor}"), &user)
        .await
        .expect(200);
    assert!(!second.body["items"].as_array().unwrap().is_empty());
    assert_ne!(first.body["items"][0]["id"], second.body["items"][0]["id"]);

    let bad = env.get("/v1/greetings?cursor=garbage", &user).await;
    assert_eq!(bad.status.as_u16(), 400);

    let page = env
        .get("/v1/greetings/by-page?page=1&per_page=2", &user)
        .await
        .expect(200);
    assert_eq!(page.body["per_page"], json!(2));
    assert!(page.body["total"].as_i64().unwrap() >= 3);
}

#[tokio::test]
async fn route_limits_count_per_user_not_per_ip() {
    let Some(env) = fw_e2e::env() else { return };
    // Same IP (the test machine) for both users.
    let heavy = env.new_user("http-per-user-a").await;
    let other = env.new_user("http-per-user-b").await;
    let path = "/v1/greetings/by-page?per_page=1";

    // greetings.read allows 120 a minute per user (sliding window: a few
    // more may pass when the test crosses a minute boundary).
    let mut first_limited = None;
    for i in 1..=160 {
        let res = env.get(path, &heavy).await;
        if res.status.as_u16() == 429 {
            first_limited = Some(i);
            break;
        }
        assert_eq!(res.status.as_u16(), 200, "request {i}: {}", res.body);
    }
    let first_limited = first_limited.expect("the heavy user is limited");
    assert!(
        first_limited > 120,
        "limited after {first_limited} requests"
    );

    // Another user from the same IP is not affected.
    env.get(path, &other).await.expect(200);
}
