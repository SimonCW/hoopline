//! Admin editing for recurring games and their release time.

use askama::Template;
use axum::{
    Extension, Form,
    extract::{Path, State},
    http::{HeaderMap, header},
    response::{Html, Response},
};
use chrono::{NaiveTime, Timelike};
use serde::Deserialize;
use sqlx::{Row, SqlitePool};

use crate::{
    error::{AppError, Problem},
    i18n::Language,
    identity::{AdminIdentity, current_user_from_headers},
    identity_redirect,
    models::UserIdentity,
    push, scheduling, themes,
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
    user_id: i64,
    schedules: Vec<Schedule>,
    release: String,
    release_revision: i64,
    next_release: String,
    generation_feedback: String,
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

/// The displayed member ID. A string, so a missing or invalid value is a 409, not a 422.
#[derive(Deserialize)]
pub(crate) struct GenerateForm {
    user_id: Option<String>,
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
    headers: HeaderMap,
) -> Result<Html<String>, AppError> {
    let user = admin_user(&pool, &headers).await?;
    render(&pool, lang, &user, String::new()).await
}

/// Accepts only a request that the browser marks as same-origin.
///
/// `SameSite=Lax` cookies do not stop other apps on the same site, and
/// `*.hostim.app` is not a public suffix. Browsers send `Sec-Fetch-Site`.
/// Without it, the `Origin` header must match the request host or the
/// configured `APP_ORIGIN`. A request with neither header is rejected.
fn check_same_origin(headers: &HeaderMap, config: &push::Config) -> Result<(), AppError> {
    let rejected = AppError::Forbidden(Problem::BadOrigin);
    if let Some(site) = headers.get("sec-fetch-site") {
        return if site == "same-origin" {
            Ok(())
        } else {
            Err(rejected)
        };
    }
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let (Some(origin), None) = (origins.next(), origins.next()) else {
        return Err(rejected);
    };
    let origin = origin
        .to_str()
        .map_err(|_| AppError::Forbidden(Problem::BadOrigin))?;
    if config.origin.as_deref() == Some(origin) {
        return Ok(());
    }
    let authority = url::Url::parse(origin).ok().and_then(|url| {
        let host = url.host_str()?.to_owned();
        Some(match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host,
        })
    });
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok());
    match (authority, host) {
        (Some(authority), Some(host)) if authority.eq_ignore_ascii_case(host) => Ok(()),
        _ => Err(rejected),
    }
}

/// Creates released games now and shows the schedule page with the report.
///
/// This is a normal form post, so it cannot send the `X-Hoopline-User`
/// header. The form sends the displayed member ID as `user_id` instead. A
/// missing or different ID returns the same conflict as a stale HTMX request.
/// That ID is a stale-page check, not a CSRF token; see `check_same_origin`.
pub(crate) async fn generate(
    State(pool): State<SqlitePool>,
    Extension(push_config): Extension<push::Config>,
    lang: Language,
    headers: HeaderMap,
    Form(form): Form<GenerateForm>,
) -> Result<Html<String>, AppError> {
    check_same_origin(&headers, &push_config)?;
    let user = admin_user(&pool, &headers).await?;
    let displayed = form.user_id.and_then(|value| value.parse::<i64>().ok());
    if displayed != Some(user.id) {
        return Err(AppError::IdentityChanged);
    }
    let report = crate::db::create_upcoming_slots_report(&pool, crate::clock::now()).await?;
    let feedback = std::iter::once(lang.locale.games_created(report.created))
        .chain(
            report
                .warnings
                .iter()
                .map(|warning| warning.message(lang.locale)),
        )
        .collect::<Vec<_>>()
        .join(" ");
    render(&pool, lang, &user, feedback).await
}

async fn render(
    pool: &SqlitePool,
    lang: Language,
    user: &UserIdentity,
    generation_feedback: String,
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
        }
        .render()?,
    ))
}

fn validate(form: &ScheduleForm) -> Result<(), AppError> {
    if !(1..=7).contains(&form.weekday)
        || !(1..=100).contains(&form.max_players)
        || !(0..=100).contains(&form.max_waitlist)
        || form
            .duration_minutes
            .is_some_and(|minutes| !crate::models::DURATION_MINUTES.contains(&minutes))
        || form.venue.trim().is_empty()
        || form.venue.trim().chars().count() > 120
        || NaiveTime::parse_from_str(&form.time_local, "%H:%M").is_err()
    {
        return Err(AppError::BadRequest(Problem::BadSchedule));
    }
    Ok(())
}

pub(crate) async fn create(
    State(pool): State<SqlitePool>,
    _admin: AdminIdentity,
    headers: HeaderMap,
    Form(form): Form<ScheduleForm>,
) -> Result<Response, AppError> {
    validate(&form)?;
    let map_url = crate::validate_map_url(form.map_url.as_deref())?.unwrap_or_default();
    sqlx::query("INSERT INTO slot_schedules (weekday, time_local, venue, map_url, max_players, max_waitlist, duration_minutes, is_active) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
        .bind(form.weekday).bind(&form.time_local).bind(form.venue.trim()).bind(map_url).bind(form.max_players).bind(form.max_waitlist)
        .bind(form.duration_minutes.unwrap_or(DEFAULT_DURATION_MINUTES))
        .bind(i64::from(form.is_active.is_some())).execute(&pool).await?;
    Ok(identity_redirect(&headers, "/admin/schedule"))
}

pub(crate) async fn update(
    State(pool): State<SqlitePool>,
    Path(id): Path<i64>,
    _admin: AdminIdentity,
    headers: HeaderMap,
    Form(form): Form<ScheduleForm>,
) -> Result<Response, AppError> {
    validate(&form)?;
    let map_url = crate::validate_map_url(form.map_url.as_deref())?;
    let revision = form.revision.ok_or(AppError::StaleSlot)?;
    let result = sqlx::query("UPDATE slot_schedules SET weekday=?, time_local=?, venue=?, map_url=COALESCE(?, map_url), max_players=?, max_waitlist=?, duration_minutes=COALESCE(?, duration_minutes), is_active=?, revision=revision+1 WHERE id=? AND revision=?")
        .bind(form.weekday).bind(&form.time_local).bind(form.venue.trim()).bind(map_url).bind(form.max_players).bind(form.max_waitlist)
        .bind(form.duration_minutes)
        .bind(i64::from(form.is_active.is_some())).bind(id).bind(revision).execute(&pool).await?;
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
