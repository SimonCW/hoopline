//! Admin editing for recurring games and their release time.

use askama::Template;
use axum::{
    Form,
    extract::{Path, State},
    http::{HeaderMap, Uri},
    response::{Html, IntoResponse, Redirect, Response},
};
use chrono::{NaiveTime, Timelike};
use serde::Deserialize;
use sqlx::{Row, SqlitePool};
use uuid::Uuid;

use crate::{
    db::GenerationWarning,
    error::{AppError, Problem},
    i18n::{Language, Locale},
    identity::{AdminIdentity, current_user_from_headers},
    identity_redirect,
    models::UserIdentity,
    scheduling, themes,
};

/// The game length for a new schedule when the form does not send one.
const DEFAULT_DURATION_MINUTES: i64 = 120;

struct Schedule {
    id: i64,
    weekday: i64,
    time_local: String,
    venue: String,
    map_url: String,
    max_players: i64,
    max_waitlist: i64,
    duration_minutes: i64,
    is_active: bool,
    revision: i64,
}

#[derive(Template)]
#[template(path = "admin_schedule.html")]
struct SchedulePage {
    lang: Language,
    title: &'static str,
    theme_awards: Vec<themes::Award>,
    user_id: Uuid,
    schedules: Vec<Schedule>,
    release: String,
    release_revision: i64,
    next_release: String,
    generation_feedback: String,
    members: Vec<UserIdentity>,
    member_feedback: MemberFeedback,
}

/// The confirmation that the schedule page shows after a member change.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MemberFeedback {
    None,
    Renamed,
    Deleted,
}

impl MemberFeedback {
    /// Reads `renamed=1` or `deleted=1` from the redirect query.
    fn from_query(query: Option<&str>) -> Self {
        let Some(query) = query else {
            return Self::None;
        };
        for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
            match (key.as_ref(), value.as_ref()) {
                ("renamed", "1") => return Self::Renamed,
                ("deleted", "1") => return Self::Deleted,
                _ => {}
            }
        }
        Self::None
    }
}

#[derive(Deserialize)]
pub(crate) struct ScheduleForm {
    weekday: i64,
    time_local: String,
    venue: String,
    map_url: Option<String>,
    max_players: i64,
    max_waitlist: i64,
    /// Game length in minutes. Missing in pages rendered before games had a length.
    duration_minutes: Option<i64>,
    is_active: Option<String>,
    revision: Option<i64>,
}

#[derive(Deserialize)]
pub(crate) struct RenameForm {
    user_id: Uuid,
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct DeleteForm {
    user_id: Uuid,
    confirm_name: String,
}

#[derive(Deserialize)]
pub(crate) struct ReleaseForm {
    sunday_release_time: String,
    revision: i64,
}

async fn admin_user(pool: &SqlitePool, headers: &HeaderMap) -> Result<UserIdentity, AppError> {
    current_user_from_headers(pool, headers)
        .await?
        .filter(|user| user.has_admin_session)
        .ok_or(AppError::Forbidden(Problem::AdminRequired))
}

pub(crate) async fn page(
    State(pool): State<SqlitePool>,
    lang: Language,
    uri: Uri,
    headers: HeaderMap,
) -> Result<Html<String>, AppError> {
    let user = admin_user(&pool, &headers).await?;
    render(&pool, lang, &user, uri.query()).await
}

/// Creates released games now and redirects to the schedule page with the report.
///
/// This is a normal form post. The form action sends the displayed member ID
/// as `?as=<id>`, which [`AdminIdentity`] checks together with the same-origin
/// rule (see [`crate::origin`]). The `303` redirect keeps a reload from posting
/// again; the report travels in the query string.
pub(crate) async fn generate(
    State(pool): State<SqlitePool>,
    _admin: AdminIdentity,
) -> Result<Response, AppError> {
    let report = crate::db::create_upcoming_slots_report(&pool, crate::clock::now()).await?;
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("created", &report.created.to_string());
    for warning in report.warnings.iter().take(MAX_REPORTED_SKIPS) {
        query.append_pair("skipped", &warning.to_query());
    }
    Ok(Redirect::to(&format!(
        "/admin/schedule?{}#generation-result",
        query.finish()
    ))
    .into_response())
}

/// The most skipped games that the report lists.
const MAX_REPORTED_SKIPS: usize = 20;

/// Builds the localized report from the query that [`generate`] sends.
///
/// The query is untrusted. Only a count, known reasons, dates and existing
/// schedule IDs are used; venue names come from `schedules`.
fn generation_feedback(locale: Locale, query: Option<&str>, schedules: &[Schedule]) -> String {
    let Some(query) = query else {
        return String::new();
    };
    let venue_of = |id| {
        schedules
            .iter()
            .find(|schedule| schedule.id == id)
            .map(|schedule| schedule.venue.clone())
    };
    let mut created = None;
    let mut warnings = Vec::new();
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        match key.as_ref() {
            "created" => created = value.parse::<u16>().ok(),
            "skipped" if warnings.len() < MAX_REPORTED_SKIPS => {
                warnings.extend(GenerationWarning::from_query(&value, venue_of));
            }
            _ => {}
        }
    }
    let Some(created) = created else {
        return String::new();
    };
    std::iter::once(locale.games_created(i64::from(created)))
        .chain(warnings.iter().map(|warning| warning.message(locale)))
        .collect::<Vec<_>>()
        .join(" ")
}

async fn render(
    pool: &SqlitePool,
    lang: Language,
    user: &UserIdentity,
    report_query: Option<&str>,
) -> Result<Html<String>, AppError> {
    let rows = sqlx::query("SELECT id, weekday, time_local, venue, map_url, max_players, max_waitlist, duration_minutes, is_active, revision FROM slot_schedules ORDER BY weekday, time_local, id")
        .fetch_all(pool).await?;
    let schedules = rows
        .into_iter()
        .map(|row| {
            Ok(Schedule {
                id: row.try_get("id")?,
                weekday: row.try_get("weekday")?,
                time_local: row.try_get("time_local")?,
                venue: row.try_get("venue")?,
                map_url: row.try_get("map_url")?,
                max_players: row.try_get("max_players")?,
                max_waitlist: row.try_get("max_waitlist")?,
                duration_minutes: row.try_get("duration_minutes")?,
                is_active: row.try_get::<i64, _>("is_active")? != 0,
                revision: row.try_get("revision")?,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
    let settings =
        sqlx::query("SELECT sunday_release_time, revision FROM schedule_settings WHERE id = 1")
            .fetch_one(pool)
            .await?;
    let release: String = settings.try_get("sunday_release_time")?;
    let time = NaiveTime::parse_from_str(&release, "%H:%M")
        .map_err(|_| AppError::BadRequest(Problem::InvalidReleaseTime))?;
    let (next, monday) = scheduling::next_release(crate::clock::now(), time)
        .map_err(|_| AppError::BadRequest(Problem::InvalidReleaseTime))?;
    let next_release = lang.locale.release_summary(next, monday);
    let generation_feedback = generation_feedback(lang.locale, report_query, &schedules);
    Ok(Html(
        SchedulePage {
            title: lang.text.recurring_schedule,
            lang,
            theme_awards: themes::awards(pool, user.id).await?,
            user_id: user.id,
            schedules,
            release,
            release_revision: settings.try_get("revision")?,
            next_release,
            generation_feedback,
            members: crate::db::list_users(pool).await?,
            member_feedback: MemberFeedback::from_query(report_query),
        }
        .render()?,
    ))
}

/// Checks the form and returns the start time as zero-padded `HH:MM`.
///
/// # Errors
///
/// Returns [`Problem::BadSchedule`] when a value is out of range or the time
/// is not a valid `H:MM` or `HH:MM` time.
fn validate(form: &ScheduleForm) -> Result<String, AppError> {
    let time = NaiveTime::parse_from_str(&form.time_local, "%H:%M");
    if !(1..=7).contains(&form.weekday)
        || !(1..=100).contains(&form.max_players)
        || !(0..=100).contains(&form.max_waitlist)
        || form
            .duration_minutes
            .is_some_and(|minutes| !crate::models::DURATION_MINUTES.contains(&minutes))
        || form.venue.trim().is_empty()
        || form.venue.trim().chars().count() > 120
    {
        return Err(AppError::BadRequest(Problem::BadSchedule));
    }
    time.map(|time| time.format("%H:%M").to_string())
        .map_err(|_| AppError::BadRequest(Problem::BadSchedule))
}

/// Replaces the unique (weekday, time, location) violation with a clear message.
fn duplicate_schedule(error: sqlx::Error) -> AppError {
    match &error {
        sqlx::Error::Database(database) if database.is_unique_violation() => {
            AppError::BadRequest(Problem::DuplicateSchedule)
        }
        _ => error.into(),
    }
}

pub(crate) async fn create(
    State(pool): State<SqlitePool>,
    _admin: AdminIdentity,
    headers: HeaderMap,
    Form(form): Form<ScheduleForm>,
) -> Result<Response, AppError> {
    let time_local = validate(&form)?;
    let map_url = crate::validate_map_url(form.map_url.as_deref())?.unwrap_or_default();
    sqlx::query("INSERT INTO slot_schedules (weekday, time_local, venue, map_url, max_players, max_waitlist, duration_minutes, is_active) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
        .bind(form.weekday).bind(time_local).bind(form.venue.trim()).bind(map_url).bind(form.max_players).bind(form.max_waitlist)
        .bind(form.duration_minutes.unwrap_or(DEFAULT_DURATION_MINUTES))
        .bind(i64::from(form.is_active.is_some())).execute(&pool).await.map_err(duplicate_schedule)?;
    Ok(identity_redirect(&headers, "/admin/schedule"))
}

pub(crate) async fn update(
    State(pool): State<SqlitePool>,
    Path(id): Path<i64>,
    _admin: AdminIdentity,
    headers: HeaderMap,
    Form(form): Form<ScheduleForm>,
) -> Result<Response, AppError> {
    let time_local = validate(&form)?;
    let map_url = crate::validate_map_url(form.map_url.as_deref())?;
    let revision = form.revision.ok_or(AppError::StaleSlot)?;
    let result = sqlx::query("UPDATE slot_schedules SET weekday=?, time_local=?, venue=?, map_url=COALESCE(?, map_url), max_players=?, max_waitlist=?, duration_minutes=COALESCE(?, duration_minutes), is_active=?, revision=revision+1 WHERE id=? AND revision=?")
        .bind(form.weekday).bind(time_local).bind(form.venue.trim()).bind(map_url).bind(form.max_players).bind(form.max_waitlist)
        .bind(form.duration_minutes)
        .bind(i64::from(form.is_active.is_some())).bind(id).bind(revision).execute(&pool).await.map_err(duplicate_schedule)?;
    if result.rows_affected() != 1 {
        return Err(AppError::StaleSlot);
    }
    Ok(identity_redirect(&headers, "/admin/schedule"))
}

pub(crate) async fn release_time(
    State(pool): State<SqlitePool>,
    _admin: AdminIdentity,
    headers: HeaderMap,
    Form(form): Form<ReleaseForm>,
) -> Result<Response, AppError> {
    let time = NaiveTime::parse_from_str(&form.sunday_release_time, "%H:%M")
        .map_err(|_| AppError::BadRequest(Problem::BadReleaseTime))?;
    if time.hour() < 4 {
        return Err(AppError::BadRequest(Problem::UnsafeReleaseTime));
    }
    let result = sqlx::query("UPDATE schedule_settings SET sunday_release_time=?, revision=revision+1 WHERE id=1 AND revision=?")
        .bind(time.format("%H:%M").to_string()).bind(form.revision).execute(&pool).await?;
    if result.rows_affected() != 1 {
        return Err(AppError::StaleSlot);
    }
    Ok(identity_redirect(&headers, "/admin/schedule"))
}

/// Changes the display name of a member and returns to the schedule page.
///
/// HTMX and plain form posts both work. A plain post sends `?as=<id>`, which
/// [`AdminIdentity`] checks together with the same-origin rule.
pub(crate) async fn rename_member(
    State(pool): State<SqlitePool>,
    admin: AdminIdentity,
    headers: HeaderMap,
    Form(form): Form<RenameForm>,
) -> Result<Response, AppError> {
    crate::db::rename_member(
        &pool,
        admin.admin_id(),
        form.user_id,
        &form.name,
        crate::clock::now(),
    )
    .await?;
    Ok(identity_redirect(
        &headers,
        "/admin/schedule?renamed=1#member-rename",
    ))
}

/// Deletes a member after the admin types the name, and returns to the schedule page.
///
/// HTMX and plain form posts both work. See [`crate::db::delete_member`].
pub(crate) async fn delete_member(
    State(pool): State<SqlitePool>,
    admin: AdminIdentity,
    headers: HeaderMap,
    Form(form): Form<DeleteForm>,
) -> Result<Response, AppError> {
    crate::db::delete_member(
        &pool,
        admin.admin_id(),
        form.user_id,
        &form.confirm_name,
        crate::clock::now(),
    )
    .await?;
    Ok(identity_redirect(
        &headers,
        "/admin/schedule?deleted=1#member-delete",
    ))
}
