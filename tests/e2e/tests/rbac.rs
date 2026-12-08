//! Authorization: roles, permissions, ownership (fw-rbac and the example's
//! `greetings` module).

use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

async fn create_greeting(env: &fw_e2e::Env, user: &fw_e2e::User, text: &str) -> Uuid {
    let res = env
        .post("/v1/greetings", user, json!({ "text": text }))
        .await
        .expect(201);
    res.body["id"].as_str().unwrap().parse().unwrap()
}

#[tokio::test]
async fn members_get_member_permissions_only() {
    let Some(env) = fw_e2e::env() else { return };
    let user = env.new_user("rbac-member").await;

    let access = env.get("/v1/auth/me/access", &user).await.expect(200);
    assert_eq!(access.body["roles"], json!(["member"]));
    assert_eq!(access.body["superuser"], json!(false));
    let perms: Vec<&str> = access.body["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(perms.contains(&"greetings:create"), "{perms:?}");
    assert!(!perms.contains(&"greetings:delete_any"), "{perms:?}");

    let admin_route = env.get("/v1/admin/roles", &user).await;
    assert_eq!(
        (admin_route.status.as_u16(), admin_route.code()),
        (403, "forbidden")
    );
}

#[tokio::test]
async fn owners_delete_their_greetings_and_others_get_404() {
    let Some(env) = fw_e2e::env() else { return };
    let author = env.new_user("rbac-author").await;
    let other = env.new_user("rbac-other").await;
    let id = create_greeting(&env, &author, "mine").await;
    let path = format!("/v1/greetings/{id}");

    let res = env
        .call(Method::DELETE, &path, Some(&other.token), None)
        .await;
    assert_eq!((res.status.as_u16(), res.code()), (404, "not_found"));

    env.call(Method::DELETE, &path, Some(&author.token), None)
        .await
        .expect(204);
    env.call(Method::GET, &path, None, None).await.expect(404);
}

#[tokio::test]
async fn a_granted_role_takes_effect_at_once() {
    let Some(env) = fw_e2e::env() else { return };
    let admin = env.admin().await;
    let author = env.new_user("rbac-author2").await;
    let moderator = env.new_user("rbac-moderator").await;
    let id = create_greeting(&env, &author, "to be moderated").await;
    let path = format!("/v1/greetings/{id}");

    // Not allowed yet.
    env.call(Method::DELETE, &path, Some(&moderator.token), None)
        .await
        .expect(404);

    let role = format!("e2e_mod_{}", &Uuid::now_v7().simple().to_string()[24..]);
    env.post("/v1/admin/roles", &admin, json!({ "name": role }))
        .await
        .expect(201);
    env.call(
        Method::PUT,
        &format!("/v1/admin/roles/{role}/permissions"),
        Some(&admin.token),
        Some(json!({ "permissions": ["greetings:delete_any"] })),
    )
    .await
    .expect(200);
    env.call(
        Method::PUT,
        &format!("/v1/admin/users/{}/roles/{role}", moderator.id),
        Some(&admin.token),
        None,
    )
    .await
    .expect(204);

    // Same token: the permission cache is invalidated on change.
    let access = env.get("/v1/auth/me/access", &moderator).await.expect(200);
    assert!(
        access.body["roles"]
            .as_array()
            .unwrap()
            .contains(&json!(role)),
        "{}",
        access.body
    );
    env.call(Method::DELETE, &path, Some(&moderator.token), None)
        .await
        .expect(204);

    env.call(
        Method::DELETE,
        &format!("/v1/admin/roles/{role}"),
        Some(&admin.token),
        None,
    )
    .await
    .expect(204);
}
