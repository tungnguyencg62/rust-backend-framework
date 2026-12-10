//! Helpers for the end-to-end tests in `tests/`.
//!
//! The tests talk to a running application (the `minimal` example) and to
//! GoTrue and Centrifugo, at the addresses given by `E2E_*` variables.
//! `scripts/e2e.sh` starts everything and sets them. Without `E2E_API_URL`
//! every test is skipped, unless `E2E_REQUIRED=1`.
//!
//! Each test creates its own users, so tests run in parallel.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use uuid::Uuid;

/// How long to wait for something asynchronous (a job, a publication).
pub const WAIT: Duration = Duration::from_secs(10);

/// Addresses of the services under test.
#[derive(Clone)]
pub struct Env {
    pub api: String,
    pub gotrue: String,
    pub ws: String,
    /// Mailpit, the SMTP server of the dev stack that keeps every email.
    pub mailpit: String,
    /// The fake FCM server (`src/bin/fake-fcm.rs`).
    pub fake_fcm: String,
    pub admin_email: String,
    pub admin_password: String,
    http: reqwest::Client,
}

/// `None` when `E2E_API_URL` is not set: the caller skips the test.
///
/// ```text
/// let Some(env) = fw_e2e::env() else { return };
/// ```
pub fn env() -> Option<Env> {
    let Ok(api) = std::env::var("E2E_API_URL") else {
        assert!(
            std::env::var("E2E_REQUIRED").as_deref() != Ok("1"),
            "E2E_REQUIRED=1 but E2E_API_URL is not set"
        );
        eprintln!("E2E_API_URL not set: skipped (run scripts/e2e.sh)");
        return None;
    };
    let var = |name: &str, default: &str| std::env::var(name).unwrap_or_else(|_| default.into());
    Some(Env {
        api: api.trim_end_matches('/').to_string(),
        gotrue: var("E2E_GOTRUE_URL", "http://127.0.0.1:9999"),
        ws: var("E2E_WS_URL", "ws://127.0.0.1:8000/connection/websocket"),
        mailpit: var("E2E_MAILPIT_URL", "http://127.0.0.1:8025"),
        fake_fcm: var("E2E_FAKE_FCM_URL", "http://127.0.0.1:9988"),
        admin_email: var("E2E_ADMIN_EMAIL", "admin@example.com"),
        admin_password: var("E2E_ADMIN_PASSWORD", ""),
        http: reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .expect("HTTP client"),
    })
}

/// Status and JSON body (`Null` when the body is empty or not JSON).
#[derive(Debug)]
pub struct Response {
    pub status: StatusCode,
    pub headers: reqwest::header::HeaderMap,
    pub body: Value,
}

impl Response {
    /// `error.code` of a framework error body.
    pub fn code(&self) -> &str {
        self.body["error"]["code"].as_str().unwrap_or("")
    }

    /// Panics with the body when the status is not `expected`.
    #[track_caller]
    pub fn expect(self, expected: u16) -> Self {
        assert_eq!(
            self.status.as_u16(),
            expected,
            "unexpected status, body: {}",
            self.body
        );
        self
    }
}

/// A signed-in GoTrue user.
#[derive(Clone, Debug)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    pub token: String,
}

impl Env {
    /// A request to the API. `token`: bearer token. `body`: JSON.
    pub async fn call(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> Response {
        let mut req = self.http.request(method, format!("{}{path}", self.api));
        if let Some(token) = token {
            req = req.bearer_auth(token);
        }
        if let Some(body) = body {
            req = req.json(&body);
        }
        send(req).await
    }

    pub async fn get(&self, path: &str, user: &User) -> Response {
        self.call(Method::GET, path, Some(&user.token), None).await
    }

    pub async fn post(&self, path: &str, user: &User, body: Value) -> Response {
        self.call(Method::POST, path, Some(&user.token), Some(body))
            .await
    }

    /// A raw request, for malformed bodies and headers.
    pub fn raw(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        self.http.request(method, format!("{}{path}", self.api))
    }

    /// A random email address for a new user.
    pub fn new_email(label: &str) -> String {
        format!("{label}-{}@e2e.example.com", Uuid::now_v7().simple())
    }

    /// Signs up with GoTrue (no session yet: the email must be confirmed).
    pub async fn sign_up(&self, email: &str) -> Response {
        let res = self
            .gotrue_post("/signup", json!({ "email": email, "password": PASSWORD }))
            .await;
        assert!(
            res.status.is_success(),
            "GoTrue signup failed: {} {}",
            res.status,
            res.body
        );
        res
    }

    /// Signs up a new user with a random email, confirms it with the code
    /// from the confirmation email and returns the resulting session.
    pub async fn new_user(&self, label: &str) -> User {
        let email = Self::new_email(label);
        self.sign_up(&email).await;
        let code = self.mail_code(&email, CONFIRMATION_SUBJECT).await;
        let res = self
            .gotrue_post(
                "/verify",
                json!({ "type": "signup", "email": email, "token": code }),
            )
            .await;
        assert!(res.status.is_success(), "verify failed: {}", res.body);
        user_from_session(&email, &res.body)
    }

    /// POST to GoTrue with a JSON body.
    pub async fn gotrue_post(&self, path: &str, body: Value) -> Response {
        send(self.http.post(format!("{}{path}", self.gotrue)).json(&body)).await
    }

    /// Text of the newest email to `to` with this subject, waiting for it.
    pub async fn mail_text(&self, to: &str, subject: &str) -> String {
        // Mailpit search syntax: to:<address>. '@' and ':' percent-encoded.
        let query = format!("to:{to}").replace(':', "%3A").replace('@', "%40");
        let url = format!("{}/api/v1/search?query={query}", self.mailpit);
        let id = eventually(&format!("email '{subject}' to {to}"), || async {
            let res = send(self.http.get(&url)).await;
            res.body["messages"].as_array().and_then(|messages| {
                messages
                    .iter()
                    .find(|m| m["Subject"] == subject)
                    .and_then(|m| m["ID"].as_str().map(String::from))
            })
        })
        .await;
        let message = send(
            self.http
                .get(format!("{}/api/v1/message/{id}", self.mailpit)),
        )
        .await;
        message.body["Text"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    /// Every message the fake FCM accepted for `token`, oldest first.
    pub async fn pushes_to(&self, token: &str) -> Vec<Value> {
        let res = send(self.http.get(format!("{}/received", self.fake_fcm))).await;
        res.body
            .as_array()
            .map(|all| {
                all.iter()
                    .filter(|r| r["token"] == token)
                    .map(|r| r["message"].clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Registers a push device for the user's session.
    pub async fn register_device(&self, user: &User, token: &str) {
        self.call(
            Method::PUT,
            &format!("/v1/push/devices/{token}"),
            Some(&user.token),
            Some(json!({ "platform": "android", "locale": "vi-VN", "app_version": "1.0.0" })),
        )
        .await
        .expect(204);
    }

    /// Tokens of the user's registered devices.
    pub async fn device_tokens(&self, user: &User) -> Vec<String> {
        let res = self.get("/v1/push/devices", user).await.expect(200);
        res.body["items"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|d| d["token"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The 6-digit code of the newest email to `to` with this subject.
    pub async fn mail_code(&self, to: &str, subject: &str) -> String {
        let text = self.mail_text(to, subject).await;
        text.lines()
            .map(str::trim)
            .find(|l| l.len() == 6 && l.bytes().all(|b| b.is_ascii_digit()))
            .unwrap_or_else(|| panic!("no 6-digit code in the email: {text}"))
            .to_string()
    }

    /// The admin created by `scripts/e2e.sh` (`create-admin`).
    pub async fn admin(&self) -> User {
        assert!(
            !self.admin_password.is_empty(),
            "E2E_ADMIN_PASSWORD is not set"
        );
        self.sign_in(&self.admin_email, &self.admin_password).await
    }

    /// A new access token (new session) for an existing user.
    pub async fn sign_in(&self, email: &str, password: &str) -> User {
        let res = self.try_sign_in(email, password).await;
        assert!(
            res.status.is_success(),
            "GoTrue sign-in failed: {} {}",
            res.status,
            res.body
        );
        user_from_session(email, &res.body)
    }

    /// Password sign-in, whatever GoTrue answers.
    pub async fn try_sign_in(&self, email: &str, password: &str) -> Response {
        self.gotrue_post(
            "/token?grant_type=password",
            json!({ "email": email, "password": password }),
        )
        .await
    }

    /// Opens a Centrifugo connection for `user` with a connection token from
    /// the API, then subscribes to `channels` with subscription tokens.
    pub async fn realtime(&self, user: &User, channels: &[&str]) -> Realtime {
        let token = self
            .post("/v1/realtime/token", user, json!({}))
            .await
            .expect(200)
            .body["token"]
            .as_str()
            .expect("connection token")
            .to_string();
        let (ws, _) = tokio_tungstenite::connect_async(self.ws.as_str())
            .await
            .expect("WebSocket connection to Centrifugo");
        let mut rt = Realtime { ws, next_id: 0 };
        let reply = rt.command(json!({ "connect": { "token": token } })).await;
        assert!(reply.get("error").is_none(), "connect refused: {reply}");
        for channel in channels {
            let token = self
                .post(
                    "/v1/realtime/subscribe-token",
                    user,
                    json!({ "channel": channel }),
                )
                .await
                .expect(200)
                .body["token"]
                .as_str()
                .expect("subscription token")
                .to_string();
            let reply = rt
                .command(json!({ "subscribe": { "channel": channel, "token": token } }))
                .await;
            assert!(reply.get("error").is_none(), "subscribe refused: {reply}");
        }
        rt
    }
}

/// Password of every user created by the tests.
pub const PASSWORD: &str = "E2e-Passw0rd!";

/// Subjects of the template's emails (`docker-compose.yml`).
pub const CONFIRMATION_SUBJECT: &str = "Mã xác nhận tài khoản";
pub const RECOVERY_SUBJECT: &str = "Mã đặt lại mật khẩu";

/// User of a GoTrue session answer (`/token`, `/verify`).
fn user_from_session(email: &str, body: &Value) -> User {
    User {
        id: body["user"]["id"]
            .as_str()
            .and_then(|id| id.parse().ok())
            .unwrap_or_else(|| panic!("no user id in the GoTrue answer: {body}")),
        email: email.to_string(),
        token: body["access_token"]
            .as_str()
            .unwrap_or_else(|| panic!("no access_token in the GoTrue answer: {body}"))
            .to_string(),
    }
}

async fn send(req: reqwest::RequestBuilder) -> Response {
    let res = req.send().await.expect("HTTP request");
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.bytes().await.expect("response body");
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Response {
        status,
        headers,
        body,
    }
}

/// A Centrifugo client (JSON protocol), enough for the tests.
pub struct Realtime {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u32,
}

/// What the connection received.
#[derive(Debug)]
pub enum Received {
    /// A publication: channel and the framework envelope `{id, event, ts, data}`.
    Publication { channel: String, data: Value },
    /// The server closed the connection with this code.
    Closed(u16),
}

impl Realtime {
    /// Sends a command and returns its reply (the frame with the same id).
    async fn command(&mut self, mut command: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        command["id"] = json!(id);
        self.ws
            .send(Message::text(command.to_string()))
            .await
            .expect("send to Centrifugo");
        loop {
            let frames = self.frames().await;
            if let Some(reply) = frames.into_iter().find(|f| f["id"] == json!(id)) {
                return reply;
            }
        }
    }

    /// The next frames of one WebSocket message (Centrifugo may batch them,
    /// one JSON object per line). Answers pings.
    async fn frames(&mut self) -> Vec<Value> {
        let msg = tokio::time::timeout(WAIT, self.ws.next())
            .await
            .expect("no message from Centrifugo in time")
            .expect("connection closed")
            .expect("WebSocket error");
        let Message::Text(text) = msg else {
            return Vec::new();
        };
        let mut frames = Vec::new();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let frame: Value = serde_json::from_str(line).expect("JSON frame");
            if frame.as_object().is_some_and(|o| o.is_empty()) {
                // Ping: answer with an empty frame.
                let _ = self.ws.send(Message::text("{}")).await;
                continue;
            }
            frames.push(frame);
        }
        frames
    }

    /// Next publication or close, waiting at most [`WAIT`].
    pub async fn next(&mut self) -> Received {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let msg = tokio::time::timeout_at(deadline, self.ws.next())
                .await
                .expect("nothing received from Centrifugo in time");
            match msg {
                None => return Received::Closed(1006),
                Some(Err(e)) => panic!("WebSocket error: {e}"),
                Some(Ok(Message::Close(frame))) => {
                    return Received::Closed(frame.map_or(1005, |f| u16::from(f.code)));
                }
                Some(Ok(Message::Text(text))) => {
                    for line in text.lines().filter(|l| !l.trim().is_empty()) {
                        let frame: Value = serde_json::from_str(line).expect("JSON frame");
                        if frame.as_object().is_some_and(|o| o.is_empty()) {
                            let _ = self.ws.send(Message::text("{}")).await;
                            continue;
                        }
                        if let Some(publication) = frame["push"]["pub"].as_object() {
                            return Received::Publication {
                                channel: frame["push"]["channel"].as_str().unwrap_or("").into(),
                                data: publication.get("data").cloned().unwrap_or(Value::Null),
                            };
                        }
                        // Other pushes (join, leave...) are ignored.
                    }
                }
                Some(Ok(_)) => {}
            }
        }
    }

    /// Waits for a publication of `event` on `channel`, skipping others.
    pub async fn expect_event(&mut self, channel: &str, event: &str) -> Value {
        loop {
            match self.next().await {
                Received::Publication { channel: c, data }
                    if c == channel && data["event"] == event =>
                {
                    return data;
                }
                Received::Publication { .. } => continue,
                Received::Closed(code) => panic!("closed with {code} while waiting for {event}"),
            }
        }
    }

    /// Waits until the server closes the connection; returns the close code.
    pub async fn expect_closed(&mut self) -> u16 {
        loop {
            if let Received::Closed(code) = self.next().await {
                return code;
            }
        }
    }
}

/// Polls `check` every 200 ms until it returns `Some`, at most [`WAIT`].
pub async fn eventually<T, F, Fut>(what: &str, check: F) -> T
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Option<T>>,
{
    eventually_within(WAIT, what, check).await
}

/// [`eventually`] with another limit, for retries with backoff.
pub async fn eventually_within<T, F, Fut>(limit: Duration, what: &str, mut check: F) -> T
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Option<T>>,
{
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        if let Some(value) = check().await {
            return value;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}
