use std::marker::PhantomData;

use axum::{extract::FromRequestParts, http::request::Parts};

use crate::{auth::AuthUser, error::AppError, state::AppState};

pub trait Role: Send + Sync {
    const NAME: &'static str;
}

pub struct Merchant;

impl Role for Merchant {
    const NAME: &'static str = "merchant";
}

pub struct Admin;
impl Role for Admin {
    const NAME: &'static str = "admin";
}

pub struct RequireRole<R: Role> {
    pub user: AuthUser,
    _role: PhantomData<R>,
}

impl<R: Role> FromRequestParts<AppState> for RequireRole<R> {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let user = AuthUser::from_request_parts(parts, state).await?;

        if user.claims.custom_role() != Some(R::NAME) {
            return Err(AppError::Forbidden(format!(
                "yêu cầu vai trò '{}'",
                R::NAME
            )));
        }
        Ok(RequireRole {
            user,
            _role: PhantomData,
        })
    }
}
