//! Admin pages to rename and delete members.
//!
//! The list links to one page per member. That page shows the member's name,
//! so an admin cannot change the wrong member by mistake. A delete needs a
//! second page that names the member and the bookings that it removes.

use askama::Template;
use axum::{
    Form,
    extract::{Path, State},
    http::{HeaderMap, Uri},
    response::{Html, IntoResponse, Redirect, Response},
};
use serde::Deserialize;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::{
    db::{self, find_user_by_id, list_users},
    error::{AppError, Problem},
    i18n::Language,
    identity::{AdminIdentity, current_user_from_headers},
    identity_redirect,
    models::UserIdentity,
    themes,
};

#[derive(Template)]
#[template(path = "admin_members.html")]
struct MembersPage {
    lang: Language,
    title: &'static str,
    theme_awards: Vec<themes::Award>,
    user_id: Uuid,
    members: Vec<UserIdentity>,
    deleted: bool,
}

#[derive(Template)]
#[template(path = "admin_member.html")]
struct MemberPage {
    lang: Language,
    title: &'static str,
    theme_awards: Vec<themes::Award>,
    user_id: Uuid,
    member: UserIdentity,
    upcoming: i64,
    renamed: bool,
}

#[derive(Template)]
#[template(path = "admin_member_delete.html")]
struct DeletePage {
    lang: Language,
    title: &'static str,
    theme_awards: Vec<themes::Award>,
    user_id: Uuid,
    member: UserIdentity,
    upcoming: i64,
}

#[derive(Deserialize)]
pub(crate) struct RenameForm {
    name: String,
}

async fn admin_user(pool: &SqlitePool, headers: &HeaderMap) -> Result<UserIdentity, AppError> {
    current_user_from_headers(pool, headers)
        .await?
        .filter(|user| user.has_admin_session)
        .ok_or(AppError::Forbidden(Problem::AdminRequired))
}

async fn existing_member(pool: &SqlitePool, member_id: Uuid) -> Result<UserIdentity, AppError> {
    find_user_by_id(pool, member_id)
        .await?
        .ok_or(AppError::BadRequest(Problem::MemberMissing))
}

/// Returns true when the query has `key=1`.
fn flag(uri: &Uri, key: &str) -> bool {
    uri.query().is_some_and(|query| {
        url::form_urlencoded::parse(query.as_bytes())
            .any(|(name, value)| name == key && value == "1")
    })
}

/// Lists all members. Each name links to the member page.
pub(crate) async fn list(
    State(pool): State<SqlitePool>,
    lang: Language,
    uri: Uri,
    headers: HeaderMap,
) -> Result<Html<String>, AppError> {
    let user = admin_user(&pool, &headers).await?;
    Ok(Html(
        MembersPage {
            title: lang.text.members_title,
            lang,
            theme_awards: themes::awards(&pool, user.id).await?,
            user_id: user.id,
            members: list_users(&pool).await?,
            deleted: flag(&uri, "deleted"),
        }
        .render()?,
    ))
}

/// Shows one member with the rename form and the link to delete.
pub(crate) async fn show(
    State(pool): State<SqlitePool>,
    lang: Language,
    Path(member_id): Path<Uuid>,
    uri: Uri,
    headers: HeaderMap,
) -> Result<Html<String>, AppError> {
    let user = admin_user(&pool, &headers).await?;
    let member = existing_member(&pool, member_id).await?;
    Ok(Html(
        MemberPage {
            title: lang.text.members_title,
            lang,
            theme_awards: themes::awards(&pool, user.id).await?,
            user_id: user.id,
            upcoming: db::upcoming_booking_count(&pool, member.id, crate::clock::now()).await?,
            member,
            renamed: flag(&uri, "renamed"),
        }
        .render()?,
    ))
}

/// Asks the admin to confirm the delete.
pub(crate) async fn confirm_delete(
    State(pool): State<SqlitePool>,
    lang: Language,
    Path(member_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let user = admin_user(&pool, &headers).await?;
    if member_id == user.id {
        return Err(AppError::BadRequest(Problem::CannotDeleteSelf));
    }
    let member = existing_member(&pool, member_id).await?;
    Ok(Html(
        DeletePage {
            title: lang.text.delete_member,
            lang,
            theme_awards: themes::awards(&pool, user.id).await?,
            user_id: user.id,
            upcoming: db::upcoming_booking_count(&pool, member.id, crate::clock::now()).await?,
            member,
        }
        .render()?,
    )
    .into_response())
}

/// Changes the name and returns to the member page.
///
/// HTMX and plain form posts both work. A plain post sends `?as=<id>`, which
/// [`AdminIdentity`] checks together with the same-origin rule.
pub(crate) async fn rename(
    State(pool): State<SqlitePool>,
    Path(member_id): Path<Uuid>,
    admin: AdminIdentity,
    headers: HeaderMap,
    Form(form): Form<RenameForm>,
) -> Result<Response, AppError> {
    db::rename_member(
        &pool,
        admin.admin_id(),
        member_id,
        &form.name,
        crate::clock::now(),
    )
    .await?;
    Ok(identity_redirect(
        &headers,
        &format!("/admin/members/{member_id}?renamed=1"),
    ))
}

/// Deletes the member and returns to the list. See [`db::delete_member`].
///
/// The confirmation page sends a plain form post with `?as=<id>`.
pub(crate) async fn delete(
    State(pool): State<SqlitePool>,
    Path(member_id): Path<Uuid>,
    admin: AdminIdentity,
) -> Result<Response, AppError> {
    db::delete_member(&pool, admin.admin_id(), member_id, crate::clock::now()).await?;
    Ok(Redirect::to("/admin/members?deleted=1").into_response())
}
