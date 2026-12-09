//! Email confirmation and password recovery (GoTrue configured by the
//! template's compose file; emails read from Mailpit).

use fw_e2e::{CONFIRMATION_SUBJECT, Env, PASSWORD, RECOVERY_SUBJECT};
use reqwest::Method;
use serde_json::json;

#[tokio::test]
async fn sign_up_needs_the_code_from_the_email() {
    let Some(env) = fw_e2e::env() else { return };
    let email = Env::new_email("mail-confirm");
    let signup = env.sign_up(&email).await;
    assert!(signup.body["access_token"].is_null(), "{}", signup.body);
    assert!(signup.body["confirmed_at"].is_null());

    let early = env.try_sign_in(&email, PASSWORD).await;
    assert_eq!(early.status.as_u16(), 400);
    assert_eq!(early.body["error_code"], json!("email_not_confirmed"));

    let text = env.mail_text(&email, CONFIRMATION_SUBJECT).await;
    assert!(text.contains("Xác nhận email"), "{text}");
    let code = env.mail_code(&email, CONFIRMATION_SUBJECT).await;

    let wrong = if code == "000000" { "111111" } else { "000000" };
    let res = env
        .gotrue_post(
            "/verify",
            json!({ "type": "signup", "email": email, "token": wrong }),
        )
        .await;
    assert_eq!(res.status.as_u16(), 403);
    assert_eq!(res.body["error_code"], json!("otp_expired"));

    let res = env
        .gotrue_post(
            "/verify",
            json!({ "type": "signup", "email": email, "token": code }),
        )
        .await;
    assert!(res.status.is_success(), "{}", res.body);
    let token = res.body["access_token"].as_str().unwrap();
    // The session works with the API at once.
    let me = env
        .call(Method::GET, "/v1/auth/me", Some(token), None)
        .await
        .expect(200);
    assert_eq!(me.body["email"], json!(email));

    // A code works once.
    let again = env
        .gotrue_post(
            "/verify",
            json!({ "type": "signup", "email": email, "token": code }),
        )
        .await;
    assert_eq!(again.status.as_u16(), 403);
    env.sign_in(&email, PASSWORD).await;
}

#[tokio::test]
async fn the_link_in_the_email_confirms_too() {
    let Some(env) = fw_e2e::env() else { return };
    let email = Env::new_email("mail-link");
    env.sign_up(&email).await;
    let text = env.mail_text(&email, CONFIRMATION_SUBJECT).await;
    let link = text
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')')
        .find(|w| w.contains("/verify?token="))
        .unwrap_or_else(|| panic!("no link in the email: {text}"));

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let res = client.get(link).send().await.unwrap();
    assert_eq!(res.status().as_u16(), 303);
    let location = res.headers()["location"].to_str().unwrap();
    assert!(location.contains("access_token="), "{location}");
    env.sign_in(&email, PASSWORD).await;
}

#[tokio::test]
async fn password_recovery_with_a_code() {
    let Some(env) = fw_e2e::env() else { return };
    let user = env.new_user("mail-recover").await;

    let res = env
        .gotrue_post("/recover", json!({ "email": user.email }))
        .await;
    assert!(res.status.is_success(), "{}", res.body);
    let code = env.mail_code(&user.email, RECOVERY_SUBJECT).await;
    let session = env
        .gotrue_post(
            "/verify",
            json!({ "type": "recovery", "email": user.email, "token": code }),
        )
        .await;
    assert!(session.status.is_success(), "{}", session.body);
    let token = session.body["access_token"].as_str().unwrap();

    let new_password = "E2e-NewPassw0rd!";
    let updated = reqwest::Client::new()
        .put(format!("{}/user", env.gotrue))
        .bearer_auth(token)
        .json(&json!({ "password": new_password }))
        .send()
        .await
        .unwrap();
    assert!(updated.status().is_success());

    let old = env.try_sign_in(&user.email, PASSWORD).await;
    assert_eq!(old.body["error_code"], json!("invalid_credentials"));
    env.sign_in(&user.email, new_password).await;
}

#[tokio::test]
async fn short_passwords_are_refused() {
    let Some(env) = fw_e2e::env() else { return };
    let res = env
        .gotrue_post(
            "/signup",
            json!({ "email": Env::new_email("mail-short"), "password": "Abc123!" }),
        )
        .await;
    assert_eq!(res.status.as_u16(), 422);
    assert_eq!(res.body["error_code"], json!("weak_password"));
}
