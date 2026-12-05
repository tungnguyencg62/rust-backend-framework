//! Validation with the [`validator`] crate.
//!
//! ```ignore
//! use validator::Validate;
//!
//! #[derive(Deserialize, Validate)]
//! struct NewPost {
//!     #[validate(length(min = 1, max = 200))]
//!     title: String,
//!     #[validate(email)]
//!     contact: String,
//! }
//!
//! async fn create(ValidatedJson(body): ValidatedJson<NewPost>) -> AppResult<...> { ... }
//! ```
//!
//! A failed rule answers 422 `validation_failed` with one `details` entry per
//! problem. Nested fields use `.` and list items `[i]`, e.g. `items[2].quantity`.
//!
//! The derive macro refers to `::validator`, so a module using
//! `#[derive(Validate)]` must depend on `validator` itself (same version as
//! the framework).

use axum::extract::{FromRequest, FromRequestParts, Request};
use axum::http::request::Parts;
use fw_kernel::{AppError, FieldError};
use serde::de::DeserializeOwned;
use validator::{Validate, ValidationError, ValidationErrors, ValidationErrorsKind};

use crate::extract::{Json, Query};

/// JSON body that is deserialized, then validated.
#[derive(Debug, Clone, Copy, Default)]
pub struct ValidatedJson<T>(pub T);

impl<T, S> FromRequest<S> for ValidatedJson<T>
where
    T: DeserializeOwned + Validate,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let Json(value) = Json::<T>::from_request(req, state).await?;
        validate(&value)?;
        Ok(ValidatedJson(value))
    }
}

/// Query string that is deserialized, then validated.
#[derive(Debug, Clone, Copy, Default)]
pub struct ValidatedQuery<T>(pub T);

impl<T, S> FromRequestParts<S> for ValidatedQuery<T>
where
    T: DeserializeOwned + Validate,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let Query(value) = Query::<T>::from_request_parts(parts, state).await?;
        validate(&value)?;
        Ok(ValidatedQuery(value))
    }
}

/// Runs `value.validate()` and converts failures into a 422 [`AppError`].
pub fn validate(value: &impl Validate) -> Result<(), AppError> {
    value.validate().map_err(validation_error)
}

/// 422 `validation_failed` with one detail per failed rule, sorted by field.
pub fn validation_error(errors: ValidationErrors) -> AppError {
    let mut details = Vec::new();
    flatten("", &errors, &mut details);
    details.sort_by(|a, b| a.field.cmp(&b.field).then_with(|| a.code.cmp(&b.code)));
    AppError::validation(details)
}

fn flatten(prefix: &str, errors: &ValidationErrors, out: &mut Vec<FieldError>) {
    for (field, kind) in errors.errors() {
        let path = if prefix.is_empty() {
            field.to_string()
        } else {
            format!("{prefix}.{field}")
        };
        match kind {
            ValidationErrorsKind::Field(list) => {
                out.extend(list.iter().map(|e| FieldError {
                    field: path.clone(),
                    code: e.code.to_string(),
                    message: message(e),
                }));
            }
            ValidationErrorsKind::Struct(inner) => flatten(&path, inner, out),
            ValidationErrorsKind::List(items) => {
                for (index, inner) in items {
                    flatten(&format!("{path}[{index}]"), inner, out);
                }
            }
        }
    }
}

/// The rule's own message if set, otherwise an English default.
fn message(e: &ValidationError) -> String {
    if let Some(m) = &e.message {
        return m.to_string();
    }
    let p = |name: &str| {
        e.params.get(name).map(|v| match v {
            serde_json::Value::String(s) => s.clone(),
            other => other.to_string(),
        })
    };
    match e.code.as_ref() {
        "length" => bounds("length", p("min"), p("max"), p("equal")),
        "range" => bounds("value", p("min"), p("max"), None),
        "email" => "invalid email address".into(),
        "url" => "invalid URL".into(),
        "required" => "is required".into(),
        "must_match" => match p("other") {
            Some(other) => format!("must match {other}"),
            None => "must match".into(),
        },
        _ => "is invalid".into(),
    }
}

fn bounds(what: &str, min: Option<String>, max: Option<String>, equal: Option<String>) -> String {
    match (min, max, equal) {
        (_, _, Some(eq)) => format!("{what} must be exactly {eq}"),
        (Some(min), Some(max), _) => format!("{what} must be between {min} and {max}"),
        (Some(min), None, _) => format!("{what} must be at least {min}"),
        (None, Some(max), _) => format!("{what} must be at most {max}"),
        (None, None, _) => "is invalid".into(),
    }
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use axum::routing::post;
    use serde::Deserialize;
    use validator::Validate;

    use super::ValidatedJson;
    use crate::extract::tests::{code, send};

    #[derive(Deserialize, Validate)]
    struct Item {
        #[validate(range(min = 1, max = 10))]
        quantity: i32,
    }

    #[derive(Deserialize, Validate)]
    struct Order {
        #[validate(length(min = 1, max = 5))]
        name: String,
        #[validate(email(message = "custom message"))]
        email: String,
        #[validate(nested)]
        items: Vec<Item>,
    }

    fn app() -> Router {
        Router::new().route(
            "/",
            post(|ValidatedJson(o): ValidatedJson<Order>| async move { o.name }),
        )
    }

    fn req(body: &str) -> Request<Body> {
        Request::post("/")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    #[tokio::test]
    async fn valid_body_passes() {
        let res = send(
            app(),
            req(r#"{"name":"ab","email":"a@b.co","items":[{"quantity":2}]}"#),
        );
        assert_eq!(res.await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn invalid_body_lists_every_problem() {
        let (status, json) = send(
            app(),
            req(r#"{"name":"toolong","email":"x","items":[{"quantity":1},{"quantity":0}]}"#),
        )
        .await;
        assert_eq!(
            (status, code(&json)),
            (StatusCode::UNPROCESSABLE_ENTITY, "validation_failed")
        );

        let details: Vec<(String, String, String)> = json["error"]["details"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| {
                let s = |k: &str| d[k].as_str().unwrap().to_string();
                (s("field"), s("code"), s("message"))
            })
            .collect();
        assert_eq!(
            details,
            vec![
                ("email".into(), "email".into(), "custom message".into()),
                (
                    "items[1].quantity".into(),
                    "range".into(),
                    "value must be between 1 and 10".into()
                ),
                (
                    "name".into(),
                    "length".into(),
                    "length must be between 1 and 5".into()
                ),
            ]
        );
    }
}
