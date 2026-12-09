//! Google sign-in, as far as it can be tested without a Google account.
//! `scripts/e2e.sh` enables Google with a fake client id and secret.

use serde_json::json;

const CLIENT_ID: &str = "e2e-web.apps.googleusercontent.com";

#[tokio::test]
async fn settings_list_the_enabled_providers() {
    let Some(env) = fw_e2e::env() else { return };
    let res = reqwest::get(format!("{}/settings", env.gotrue))
        .await
        .unwrap();
    let body: serde_json::Value = res.json().await.unwrap();
    assert_eq!(body["external"]["email"], json!(true));
    assert_eq!(body["external"]["google"], json!(true));
    assert_eq!(body["external"]["apple"], json!(false));
    assert_eq!(body["mailer_autoconfirm"], json!(false));
}

#[tokio::test]
async fn oauth_redirect_goes_to_google_and_back_to_gotrue() {
    let Some(env) = fw_e2e::env() else { return };
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let res = client
        .get(format!(
            "{}/authorize?provider=google&redirect_to=myapp://auth-callback",
            env.gotrue
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 302);
    let location = res.headers()["location"].to_str().unwrap().to_string();
    assert!(
        location.starts_with("https://accounts.google.com/"),
        "{location}"
    );
    assert!(
        location.contains(&format!("client_id={CLIENT_ID}")),
        "{location}"
    );
    // Google sends the user back to GoTrue's callback, not to the app.
    assert!(
        location.contains("redirect_uri=http%3A%2F%2Flocalhost%3A9999%2Fcallback"),
        "{location}"
    );
}

#[tokio::test]
async fn forged_google_id_tokens_are_refused() {
    let Some(env) = fw_e2e::env() else { return };
    // Right issuer and audience, but not signed by Google.
    let forged = "eyJhbGciOiJSUzI1NiJ9.eyJpc3MiOiJodHRwczovL2FjY291bnRzLmdvb2dsZS5jb20iLCJhdWQiOiJlMmUtd2ViLmFwcHMuZ29vZ2xldXNlcmNvbnRlbnQuY29tIiwic3ViIjoiMSIsImVtYWlsIjoiYUBleGFtcGxlLmNvbSJ9.c2ln";
    let res = env
        .gotrue_post(
            "/token?grant_type=id_token",
            json!({ "provider": "google", "id_token": forged }),
        )
        .await;
    assert_eq!(res.status.as_u16(), 400, "{}", res.body);
    assert!(res.body["access_token"].is_null());
}
