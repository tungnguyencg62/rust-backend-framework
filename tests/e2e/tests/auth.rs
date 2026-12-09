//! Authentication: GoTrue tokens, logout, ban (fw-auth).

use reqwest::Method;
use serde_json::json;

#[tokio::test]
async fn token_is_required_and_checked() {
    let Some(env) = fw_e2e::env() else { return };

    let missing = env.call(Method::GET, "/v1/auth/me", None, None).await;
    assert_eq!(
        (missing.status.as_u16(), missing.code()),
        (401, "unauthorized")
    );

    let garbage = env
        .call(Method::GET, "/v1/auth/me", Some("not-a-jwt"), None)
        .await;
    assert_eq!(
        (garbage.status.as_u16(), garbage.code()),
        (401, "unauthorized")
    );

    let user = env.new_user("auth-me").await;
    let me = env.get("/v1/auth/me", &user).await.expect(200);
    assert_eq!(me.body["id"], json!(user.id));
    assert_eq!(me.body["email"], json!(user.email));
}

#[tokio::test]
async fn logout_ends_only_the_current_session() {
    let Some(env) = fw_e2e::env() else { return };
    let phone = env.new_user("auth-logout").await;
    let laptop = env.sign_in(&phone.email, fw_e2e::PASSWORD).await;

    env.post("/v1/auth/logout", &phone, json!({}))
        .await
        .expect(204);

    let revoked = env.get("/v1/auth/me", &phone).await;
    assert_eq!(
        (revoked.status.as_u16(), revoked.code()),
        (401, "session_revoked")
    );
    env.get("/v1/auth/me", &laptop).await.expect(200);
}

#[tokio::test]
async fn ban_blocks_every_session_and_unban_restores_them() {
    let Some(env) = fw_e2e::env() else { return };
    let admin = env.admin().await;
    let user = env.new_user("auth-ban").await;
    let second = env.sign_in(&user.email, fw_e2e::PASSWORD).await;

    let path = format!("/v1/admin/users/{}/ban", user.id);
    env.post(&path, &admin, json!({})).await.expect(204);

    for session in [&user, &second] {
        let res = env.get("/v1/auth/me", session).await;
        assert_eq!((res.status.as_u16(), res.code()), (401, "session_revoked"));
    }

    let path = format!("/v1/admin/users/{}/unban", user.id);
    env.post(&path, &admin, json!({})).await.expect(204);
    // Tokens issued before the ban work again once they are not expired.
    env.get("/v1/auth/me", &user).await.expect(200);
}

#[tokio::test]
async fn admins_cannot_ban_themselves() {
    let Some(env) = fw_e2e::env() else { return };
    let admin = env.admin().await;
    let res = env
        .post(
            &format!("/v1/admin/users/{}/ban", admin.id),
            &admin,
            json!({}),
        )
        .await;
    assert_eq!(
        (res.status.as_u16(), res.code()),
        (409, "rbac.cannot_ban_self")
    );
}
