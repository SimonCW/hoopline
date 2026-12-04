//! Validated identities for page-bound booking actions.
//! Member selection is not authentication. Admin access requires a session.

use axum::{
    extract::FromRequestParts,
    http::{HeaderMap, header, request::Parts},
};
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::{db::find_user_by_id, error::AppError, models::UserIdentity, origin, push};

/// How the page told the server which member it shows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DisplayedBy {
    /// HTMX sent the `X-Hoopline-User` header.
    Header,
    /// A plain form post sent the `as` query parameter, for example `?as=<player-uuid>`.
    Query,
}

/// Identifies the displayed member after checking the request cookie.
#[derive(Clone, Debug)]
pub(crate) struct BookingIdentity {
    user: UserIdentity,
    displayed_by: DisplayedBy,
}

impl BookingIdentity {
    pub(crate) fn id(&self) -> Uuid {
        self.user.id
    }

    pub(crate) fn has_admin_session(&self) -> bool {
        self.user.has_admin_session
    }

    /// Returns true for a plain form post, which expects a redirect instead of a fragment.
    pub(crate) fn is_plain_form(&self) -> bool {
        self.displayed_by == DisplayedBy::Query
    }

    /// Checks that the displayed member matches the cookie.
    ///
    /// HTMX sends the displayed ID in the `X-Hoopline-User` header. A plain
    /// form post cannot send headers, so it sends `?as=<id>` and must also be
    /// same-origin (see [`crate::origin`]).
    ///
    /// # Errors
    ///
    /// Returns `403` for a cross-site plain post, and `409` when the displayed
    /// ID is missing or differs from the cookie.
    fn checked(user: UserIdentity, parts: &Parts) -> Result<Self, AppError> {
        let (displayed_id, displayed_by) = if let Some(value) = parts.headers.get("x-hoopline-user")
        {
            (value.to_str().ok().map(str::to_owned), DisplayedBy::Header)
        } else {
            let app_origin = parts
                .extensions
                .get::<push::Config>()
                .and_then(|config| config.origin.as_deref());
            origin::check_same_origin(&parts.headers, &parts.uri, app_origin)?;
            (query_value(parts.uri.query(), "as"), DisplayedBy::Query)
        };
        if displayed_id.and_then(|value| value.parse::<Uuid>().ok()) != Some(user.id) {
            return Err(AppError::IdentityChanged);
        }
        Ok(Self { user, displayed_by })
    }
}

fn query_value(query: Option<&str>, name: &str) -> Option<String> {
    url::form_urlencoded::parse(query?.as_bytes())
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}

impl FromRequestParts<SqlitePool> for BookingIdentity {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        pool: &SqlitePool,
    ) -> Result<Self, Self::Rejection> {
        let user = current_user_from_headers(pool, &parts.headers)
            .await?
            .ok_or(AppError::IdentityChanged)?;
        Self::checked(user, parts)
    }
}

/// Adds an admin session check to a validated booking identity.
#[derive(Clone, Debug)]
pub(crate) struct AdminIdentity(BookingIdentity);

impl AdminIdentity {
    pub(crate) fn id(&self) -> Uuid {
        self.0.id()
    }

    pub(crate) fn admin_id(&self) -> crate::db::AdminId {
        crate::db::AdminId(self.id())
    }

    /// Returns true for a plain form post, which expects a redirect instead of a fragment.
    pub(crate) fn is_plain_form(&self) -> bool {
        self.0.is_plain_form()
    }
}

impl FromRequestParts<SqlitePool> for AdminIdentity {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        pool: &SqlitePool,
    ) -> Result<Self, Self::Rejection> {
        let user = current_user_from_headers(pool, &parts.headers)
            .await?
            .filter(|user| user.has_admin_session)
            .ok_or(AppError::Forbidden(crate::error::Problem::AdminRequired))?;
        Ok(Self(BookingIdentity::checked(user, parts)?))
    }
}

pub(crate) async fn current_user_from_headers(
    pool: &SqlitePool,
    headers: &HeaderMap,
) -> Result<Option<UserIdentity>, AppError> {
    if let Some(user_id) = user_id_from_cookie(headers) {
        let mut user = find_user_by_id(pool, user_id).await?;
        if let Some(ref mut user) = user {
            user.has_admin_session = if let Some(token) = cookie_value(headers, "admin_session") {
                sqlx::query_scalar::<_, i64>("SELECT EXISTS(SELECT 1 FROM admin_sessions WHERE token = ? AND user_id = ? AND expires_at > ?)")
                    .bind(token)
                    .bind(user.id)
                    .bind(crate::clock::now().timestamp())
                    .fetch_one(pool)
                    .await? != 0
            } else {
                false
            };
        }
        return Ok(user);
    }
    Ok(None)
}

pub(crate) fn user_id_from_cookie(headers: &HeaderMap) -> Option<Uuid> {
    cookie_value(headers, "user_id")?.parse().ok()
}

pub(crate) fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|part| {
            let (key, value) = part.trim().split_once('=')?;
            (key == name).then_some(value)
        })
}
