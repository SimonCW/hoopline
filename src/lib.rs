mod activity;
mod admin_schedule;
mod assets;
mod backup;
mod brand;
mod clock;
pub mod db;
pub mod error;
mod i18n;
mod identity;
pub mod models;
mod origin;
mod push;
mod rate_limit;
pub mod scheduling;
mod themes;

use crate::{
    activity::BookingsChoice,
    db::{
        CancelOutcome, MoveDirection, PromoteOutcome, SignupOutcome, admin_add_member,
        admin_move_waiter, cancel_booking_checked, cancel_booking_for_slot, create_upcoming_slots,
        find_slot, list_slots, list_users, promote_waitlist_checked,
    },
    i18n::Language,
    identity::{AdminIdentity, BookingIdentity, cookie_value, current_user_from_headers},
    models::{Slot, SlotWeek, UserIdentity, group_slots},
};
use askama::Template;
use axum::{
    Extension, Form, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, Uri, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
pub use brand::Brand;
use chrono::{NaiveDateTime, TimeZone, Utc};
use chrono_tz::Europe::Berlin;
use error::{AppError, Problem};
use serde::Deserialize;
use sqlx::SqlitePool;
use std::{path::Path as FsPath, sync::OnceLock, time::Duration};
use subtle::ConstantTimeEq;
use tower_http::trace::TraceLayer;
use uuid::Uuid;

#[derive(Template)]
#[template(path = "slots.html")]
struct SlotsTemplate {
    lang: Language,
    theme_awards: Vec<themes::Award>,
    user_selector_html: String,
    identity_refresh_html: String,
    current_user_id: Option<Uuid>,
    current_user_is_admin: bool,
    admin_mode: bool,
    push_state: &'static str,
    users: Vec<UserIdentity>,
    weeks: Vec<SlotWeek>,
}

#[derive(Template)]
#[template(path = "welcome.html")]
struct WelcomeTemplate {
    lang: Language,
    user_selector_html: String,
}

#[derive(Template)]
#[template(path = "slots_content.html")]
struct SlotsContentTemplate {
    lang: Language,
    identity_refresh_html: String,
    current_user_id: Option<Uuid>,
    current_user_is_admin: bool,
    admin_mode: bool,
    push_state: &'static str,
    users: Vec<UserIdentity>,
    weeks: Vec<SlotWeek>,
}

#[derive(Template)]
#[template(path = "slot_card.html")]
struct SlotCardTemplate {
    lang: Language,
    slot: Slot,
    current_user_id: Option<Uuid>,
    current_user_is_admin: bool,
    admin_mode: bool,
    users: Vec<UserIdentity>,
    feedback: String,
}

#[derive(Deserialize)]
struct AdminAddForm {
    user_id: Uuid,
    revision: i64,
}

#[derive(Deserialize)]
struct AdminMoveForm {
    revision: i64,
    direction: MoveDirection,
}

#[derive(Deserialize)]
struct RevisionForm {
    revision: i64,
}

#[derive(Template)]
#[template(path = "admin_slot_edit.html")]
struct GameEditTemplate {
    lang: Language,
    title: &'static str,
    theme_awards: Vec<themes::Award>,
    slot: Slot,
    user_id: Uuid,
}

#[derive(Deserialize)]
struct GameEditForm {
    date: String,
    time: String,
    venue: String,
    map_url: Option<String>,
    /// Missing in pages rendered before games had a length; keeps the current length.
    duration_minutes: Option<i64>,
    revision: i64,
    bookings: Option<String>,
}

fn validate_map_url(value: Option<&str>) -> Result<Option<String>, AppError> {
    let Some(value) = value else { return Ok(None) };
    let value = value.trim();
    if !value.is_empty()
        && (value.len() > 2048
            || !url::Url::parse(value).is_ok_and(|url| {
                matches!(url.scheme(), "http" | "https") && url.host_str().is_some()
            }))
    {
        return Err(AppError::BadRequest(Problem::BadMapLink));
    }
    Ok(Some(value.into()))
}

#[derive(Template)]
#[template(path = "user_selector.html")]
struct UserSelectorTemplate {
    lang: Language,
    out_of_band: bool,
    users: Vec<UserIdentity>,
    selected_user_id: Option<Uuid>,
    current_user_label: String,
}

#[derive(Deserialize)]
struct UserSelectionForm {
    /// Sent by the name search after the member selects a suggestion.
    selected_user_id: Option<Uuid>,
    /// The typed name. Only the form without JavaScript sends it.
    member_name: Option<String>,
    new_user_name: Option<String>,
}

#[derive(Template)]
#[template(path = "cancel_confirm.html")]
struct CancelConfirmTemplate {
    lang: Language,
    title: &'static str,
    theme_awards: Vec<themes::Award>,
    slot: Slot,
    user_id: Uuid,
}

#[derive(Template)]
#[template(path = "admin_login.html")]
struct AdminLoginTemplate {
    lang: Language,
    title: &'static str,
    theme_awards: Vec<themes::Award>,
    error: String,
    user_id: Uuid,
    user_name: String,
}

#[derive(Deserialize)]
struct AdminLoginForm {
    password: String,
    user_id: Uuid,
}

/// Builds the application router with a migrated `SQLite` connection pool.
///
/// # Errors
///
/// Returns an error when configuration, pool initialization, or migrations fail.
pub async fn app() -> Result<Router, AppError> {
    let brand = Brand::from_env()?;
    let secure = parse_cookie_secure(std::env::var("COOKIE_SECURE").ok().as_deref())?;
    // The first value stays. Only tests build more than one app in a process.
    let _ = SECURE_COOKIES.set(secure);
    let database_url = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        if FsPath::new("/data").is_dir() {
            "sqlite:///data/hoopline.db".to_string()
        } else {
            "sqlite://tmp/hoopline.db".to_string()
        }
    });
    if database_url == "sqlite://tmp/hoopline.db" {
        std::fs::create_dir_all("tmp")?;
    }
    let pool = db::init_pool(&database_url).await?;
    let push_config = push::initialize(&pool, brand)?;
    create_upcoming_slots(&pool, clock::now()).await?;
    if std::env::var("PREVIEW_SAMPLE").as_deref() == Ok("1") {
        db::seed_preview_roster(&pool).await?;
    }
    let renewal_pool = pool.clone();
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(60));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            if renewal_pool.is_closed() {
                break;
            }
            if let Err(error) = create_upcoming_slots(&renewal_pool, clock::now()).await {
                eprintln!("slot renewal failed; will retry in one minute: {error}");
            }
            if let Err(error) = themes::process_started_games(&renewal_pool, clock::now()).await {
                eprintln!("theme progress failed; will retry in one minute: {error}");
            }
        }
    });
    backup::spawn(pool.clone(), &database_url);

    Ok(app_with_push_config(pool, push_config, brand))
}

pub fn app_with_pool(pool: SqlitePool) -> Router {
    app_with_pool_and_brand(pool, Brand::default())
}

/// Builds a router with the given brand and with push disabled.
pub fn app_with_pool_and_brand(pool: SqlitePool, brand: Brand) -> Router {
    app_with_push_config(pool, push::Config::default(), brand)
}

fn app_with_push_config(pool: SqlitePool, push_config: push::Config, brand: Brand) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/slots", get(index))
        .route(
            "/language",
            post(i18n::change_language).layer(DefaultBodyLimit::max(8192)),
        )
        .route("/slots/fragment", get(slots_fragment))
        .route("/admin/login", get(admin_login_page).post(admin_login))
        .route("/admin/logout", post(admin_logout))
        .route(
            "/slots/{slot_id}/signup",
            post(signup_slot).layer(DefaultBodyLimit::max(8192)),
        )
        .route(
            "/slots/{slot_id}/cancel",
            get(cancel_page).post(cancel_slot),
        )
        .route("/admin/slots/{slot_id}/add", post(admin_add_slot_user))
        .route(
            "/admin/slots/{slot_id}/edit",
            get(admin_edit_game_page).post(admin_edit_game),
        )
        .route(
            "/admin/schedule",
            get(admin_schedule::page).post(admin_schedule::create),
        )
        .route("/admin/schedule/{id}", post(admin_schedule::update))
        .route("/admin/release-time", post(admin_schedule::release_time))
        .route(
            "/admin/slots/{slot_id}/move/{user_id}",
            post(admin_move_slot_user),
        )
        .route(
            "/admin/slots/{slot_id}/remove/{user_id}",
            post(admin_remove_slot_user),
        )
        .route(
            "/admin/slots/{slot_id}/promote/{user_id}",
            post(admin_promote_waitlist_user),
        )
        .route("/admin/slots/generate", post(admin_schedule::generate))
        .route("/users", get(users_fragment))
        .route("/users/select", post(select_user))
        .route("/users/logout", post(logout))
        .route("/healthz", get(healthz))
        .route("/robots.txt", get(robots))
        .route("/push/status", get(push::status))
        .route(
            "/push/subscribe",
            post(push::subscribe).layer(DefaultBodyLimit::max(4096)),
        )
        .route("/push/disable", post(push::disable))
        .route("/push/test", post(push::send_test))
        .route("/manifest.webmanifest", get(manifest))
        .route("/sw.js", get(service_worker))
        .merge(assets::routes(brand))
        .with_state(pool)
        .layer(Extension(push_config))
        .layer(axum::middleware::from_fn_with_state(
            rate_limit::RateLimits::default(),
            rate_limit::limit_writes,
        ))
        .layer(axum::middleware::from_fn(error::localize_response))
        .layer(Extension(brand))
        .layer(axum::middleware::from_fn(assets::set_headers))
        .layer(axum::middleware::from_fn(error::log_errors))
        .layer(TraceLayer::new_for_http())
}

async fn admin_edit_game_page(
    State(pool): State<SqlitePool>,
    lang: Language,
    Path(slot_id): Path<i64>,
    headers: HeaderMap,
) -> Result<Html<String>, AppError> {
    let user = current_user_from_headers(&pool, &headers)
        .await?
        .filter(|user| user.has_admin_session)
        .ok_or(AppError::Forbidden(Problem::AdminRequired))?;
    let slot = find_slot(&pool, slot_id)
        .await?
        .ok_or(AppError::BadRequest(Problem::GameMissing))?;
    Ok(Html(
        GameEditTemplate {
            title: lang.text.edit_game,
            lang,
            theme_awards: themes::awards(&pool, user.id).await?,
            slot,
            user_id: user.id,
        }
        .render()?,
    ))
}

async fn admin_edit_game(
    State(pool): State<SqlitePool>,
    Path(slot_id): Path<i64>,
    admin: AdminIdentity,
    headers: HeaderMap,
    Form(form): Form<GameEditForm>,
) -> Result<Response, AppError> {
    let local =
        NaiveDateTime::parse_from_str(&format!("{} {}", form.date, form.time), "%Y-%m-%d %H:%M")
            .map_err(|_| AppError::BadRequest(Problem::BadGameTime))?;
    let datetime = Berlin
        .from_local_datetime(&local)
        .single()
        .ok_or(AppError::BadRequest(Problem::AmbiguousGameTime))?
        .with_timezone(&Utc);
    let venue = form.venue.trim();
    if venue.is_empty() || venue.chars().count() > 120 {
        return Err(AppError::BadRequest(Problem::BadVenue));
    }
    if form
        .duration_minutes
        .is_some_and(|minutes| !models::DURATION_MINUTES.contains(&minutes))
    {
        return Err(AppError::BadRequest(Problem::BadDuration));
    }
    let bookings = match form.bookings.as_deref() {
        None => None,
        Some("keep") => Some(BookingsChoice::Keep),
        Some("clear") => Some(BookingsChoice::Clear),
        Some(_) => {
            return Err(AppError::BadRequest(Problem::ChooseBookingAction));
        }
    };
    db::edit_game(
        &pool,
        admin.admin_id(),
        &db::GameEdit {
            slot_id,
            revision: form.revision,
            datetime,
            venue: venue.into(),
            map_url: validate_map_url(form.map_url.as_deref())?,
            duration_minutes: form.duration_minutes,
            bookings,
        },
    )
    .await?;
    Ok(identity_redirect(&headers, "/slots"))
}

async fn index(
    State(pool): State<SqlitePool>,
    lang: Language,
    Extension(push_config): Extension<push::Config>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let Some(current_user) = current_user_from_headers(&pool, &headers).await? else {
        let welcome = WelcomeTemplate {
            user_selector_html: render_user_selector(&pool, None, false, lang.clone()).await?,
            lang,
        };
        return Ok(Html(welcome.render()?).into_response());
    };
    let current_user_id = Some(current_user.id);
    let current_user_is_admin = current_user.has_admin_session;
    if let Err(error) = themes::process_started_games(&pool, clock::now()).await {
        eprintln!("theme progress failed; showing saved awards: {error}");
    }
    let template = SlotsTemplate {
        user_selector_html: render_user_selector(&pool, Some(&current_user), false, lang.clone())
            .await?,
        lang,
        theme_awards: themes::awards(&pool, current_user.id).await?,
        identity_refresh_html: String::new(),
        current_user_id,
        current_user_is_admin,
        admin_mode: current_user_is_admin,
        push_state: push::device_state(&pool, &push_config, &headers, current_user_id)
            .await
            .unwrap_or("unavailable"),
        users: if current_user_is_admin {
            list_users(&pool).await?
        } else {
            Vec::new()
        },
        weeks: group_slots(list_slots(&pool).await?),
    };
    let mut response = Html(template.render()?).into_response();
    if let Some(cookie) = push::device_cookie(&headers, &push_config) {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
    Ok(response)
}

async fn slots_fragment(
    State(pool): State<SqlitePool>,
    lang: Language,
    Extension(push_config): Extension<push::Config>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let current_user = current_user_from_headers(&pool, &headers).await?;
    if current_user.is_none() {
        return Ok(identity_redirect(&headers, "/"));
    }
    let current_user_id = current_user.as_ref().map(|user| user.id);
    if let Some(displayed_user) = headers.get("x-hoopline-user")
        && displayed_user.to_str().ok().and_then(|id| id.parse().ok()) != current_user_id
    {
        return Ok(identity_redirect(&headers, "/slots"));
    }
    let current_user_is_admin = current_user
        .as_ref()
        .is_some_and(|user| user.has_admin_session);
    let template = SlotsContentTemplate {
        identity_refresh_html: render_user_selector(
            &pool,
            current_user.as_ref(),
            true,
            lang.clone(),
        )
        .await?,
        lang,
        current_user_id,
        current_user_is_admin,
        admin_mode: current_user_is_admin,
        push_state: push::device_state(&pool, &push_config, &headers, current_user_id)
            .await
            .unwrap_or("unavailable"),
        users: if current_user_is_admin {
            list_users(&pool).await?
        } else {
            Vec::new()
        },
        weeks: group_slots(list_slots(&pool).await?),
    };
    Ok(Html(template.render()?).into_response())
}

async fn signup_slot(
    State(pool): State<SqlitePool>,
    Extension(push_config): Extension<push::Config>,
    Path(slot_id): Path<i64>,
    current_user: BookingIdentity,
    (lang, headers): (Language, HeaderMap),
    body: Bytes,
) -> Result<Response, AppError> {
    let mut subscription = None;
    let mut setup_failed = false;
    for (key, value) in url::form_urlencoded::parse(&body) {
        match key.as_ref() {
            "push_subscription" => {
                if subscription.is_some() {
                    setup_failed = true;
                } else {
                    subscription = Some(value.into_owned());
                }
            }
            "push_failed" if value == "1" => setup_failed = true,
            _ => {}
        }
    }
    let binding = subscription.as_deref().and_then(|subscription| {
        if setup_failed || push::check_origin(&headers, &push_config).is_err() {
            return None;
        }
        push::Binding::parse(
            cookie_value(&headers, "push_device")?,
            subscription,
            lang.locale,
        )
    });
    if subscription.is_some() && binding.is_none() {
        setup_failed = true;
    }
    let (outcome, registration) =
        db::signup_with_push(&pool, slot_id, current_user.id(), binding.as_ref()).await?;
    match outcome {
        SignupOutcome::AddedPlayer | SignupOutcome::AddedWaitlist => {}
        SignupOutcome::AlreadySignedUp => {
            return Err(AppError::BadRequest(Problem::AlreadySignedUp));
        }
        SignupOutcome::Full => {
            return Err(AppError::BadRequest(Problem::ListsFull));
        }
        SignupOutcome::SlotNotFound => {
            return Err(AppError::BadRequest(Problem::SlotMissing));
        }
        SignupOutcome::Started => {
            return Err(AppError::BadRequest(Problem::SlotStarted));
        }
    }

    if current_user.is_plain_form() {
        return Ok(card_redirect(slot_id));
    }
    let slot = find_slot(&pool, slot_id)
        .await?
        .ok_or(AppError::BadRequest(Problem::SlotMissing))?;
    let alerts_feedback = if outcome == SignupOutcome::AddedWaitlist
        && (setup_failed || registration == Some(push::BindOutcome::Unavailable))
    {
        lang.text.alert_failed_booking
    } else if registration == Some(push::BindOutcome::Registered) {
        lang.text.alert_on
    } else {
        ""
    };
    let template = SlotCardTemplate {
        feedback: lang.locale.booking_saved(
            &lang.locale.booking_status(&slot, Some(&current_user.id())),
            alerts_feedback,
        ),
        lang,
        slot,
        current_user_id: Some(current_user.id()),
        current_user_is_admin: current_user.has_admin_session(),
        admin_mode: current_user.has_admin_session(),
        users: if current_user.has_admin_session() {
            list_users(&pool).await?
        } else {
            Vec::new()
        },
    };
    Ok(Html(template.render()?).into_response())
}

async fn cancel_slot(
    State(pool): State<SqlitePool>,
    lang: Language,
    Path(slot_id): Path<i64>,
    current_user: BookingIdentity,
) -> Result<Response, AppError> {
    match cancel_booking_for_slot(&pool, slot_id, current_user.id()).await? {
        CancelOutcome::Cancelled => {}
        CancelOutcome::NotSignedUp => {
            return Err(AppError::BadRequest(Problem::NotSignedUp));
        }
        CancelOutcome::SlotNotFound => {
            return Err(AppError::BadRequest(Problem::SlotMissing));
        }
        CancelOutcome::Stale => return Err(AppError::StaleSlot),
        CancelOutcome::Started => {
            return Err(AppError::BadRequest(Problem::CancellationClosed));
        }
    }

    if current_user.is_plain_form() {
        return Ok(card_redirect(slot_id));
    }
    let slot = find_slot(&pool, slot_id)
        .await?
        .ok_or(AppError::BadRequest(Problem::SlotMissing))?;
    let template = SlotCardTemplate {
        feedback: lang.text.booking_cancelled.into(),
        lang,
        slot,
        current_user_id: Some(current_user.id()),
        current_user_is_admin: current_user.has_admin_session(),
        admin_mode: current_user.has_admin_session(),
        users: if current_user.has_admin_session() {
            list_users(&pool).await?
        } else {
            Vec::new()
        },
    };
    Ok(Html(template.render()?).into_response())
}

async fn admin_remove_slot_user(
    State(pool): State<SqlitePool>,
    lang: Language,
    Path((slot_id, user_id)): Path<(i64, Uuid)>,
    current_user: AdminIdentity,
    Form(form): Form<RevisionForm>,
) -> Result<Response, AppError> {
    match cancel_booking_checked(
        &pool,
        current_user.admin_id(),
        slot_id,
        user_id,
        Some(form.revision),
    )
    .await?
    {
        CancelOutcome::Cancelled => {}
        CancelOutcome::NotSignedUp => {
            return Err(AppError::BadRequest(Problem::MemberNotSignedUp));
        }
        CancelOutcome::SlotNotFound => {
            return Err(AppError::BadRequest(Problem::SlotMissing));
        }
        CancelOutcome::Stale => return Err(AppError::StaleSlot),
        CancelOutcome::Started => {
            return Err(AppError::BadRequest(Problem::CancellationClosed));
        }
    }

    if current_user.is_plain_form() {
        return Ok(card_redirect(slot_id));
    }
    let slot = find_slot(&pool, slot_id)
        .await?
        .ok_or(AppError::BadRequest(Problem::SlotMissing))?;
    let template = SlotCardTemplate {
        feedback: lang.text.player_removed.into(),
        lang,
        slot,
        current_user_id: Some(current_user.id()),
        current_user_is_admin: true,
        admin_mode: true,
        users: list_users(&pool).await?,
    };
    Ok(Html(template.render()?).into_response())
}

async fn admin_promote_waitlist_user(
    State(pool): State<SqlitePool>,
    lang: Language,
    Path((slot_id, user_id)): Path<(i64, Uuid)>,
    current_user: AdminIdentity,
    Form(form): Form<RevisionForm>,
) -> Result<Response, AppError> {
    match promote_waitlist_checked(
        &pool,
        current_user.admin_id(),
        slot_id,
        user_id,
        Some(form.revision),
    )
    .await?
    {
        PromoteOutcome::Promoted => {}
        PromoteOutcome::NotWaitlisted => {
            return Err(AppError::BadRequest(Problem::TargetNotWaiting));
        }
        PromoteOutcome::PlayerListFull => {
            return Err(AppError::BadRequest(Problem::PlayersFull));
        }
        PromoteOutcome::SlotNotFound => {
            return Err(AppError::BadRequest(Problem::SlotMissing));
        }
        PromoteOutcome::Stale => return Err(AppError::StaleSlot),
    }

    if current_user.is_plain_form() {
        return Ok(card_redirect(slot_id));
    }
    let slot = find_slot(&pool, slot_id)
        .await?
        .ok_or(AppError::BadRequest(Problem::SlotMissing))?;
    let template = SlotCardTemplate {
        feedback: lang.text.waitlist_promoted.into(),
        lang,
        slot,
        current_user_id: Some(current_user.id()),
        current_user_is_admin: true,
        admin_mode: true,
        users: list_users(&pool).await?,
    };
    Ok(Html(template.render()?).into_response())
}

async fn admin_add_slot_user(
    State(pool): State<SqlitePool>,
    lang: Language,
    Path(slot_id): Path<i64>,
    current_user: AdminIdentity,
    Form(form): Form<AdminAddForm>,
) -> Result<Response, AppError> {
    let list = admin_add_member(
        &pool,
        current_user.admin_id(),
        slot_id,
        form.user_id,
        form.revision,
    )
    .await?;
    if current_user.is_plain_form() {
        return Ok(card_redirect(slot_id));
    }
    let feedback = match list {
        activity::BookingList::Players => lang.text.member_added_to_players,
        activity::BookingList::Waitlist => lang.text.member_added_to_waitlist,
    };
    render_admin_card(&pool, slot_id, current_user.id(), lang, feedback).await
}

async fn admin_move_slot_user(
    State(pool): State<SqlitePool>,
    lang: Language,
    Path((slot_id, user_id)): Path<(i64, Uuid)>,
    current_user: AdminIdentity,
    Form(form): Form<AdminMoveForm>,
) -> Result<Response, AppError> {
    admin_move_waiter(
        &pool,
        current_user.admin_id(),
        slot_id,
        user_id,
        form.revision,
        form.direction,
    )
    .await?;
    if current_user.is_plain_form() {
        return Ok(card_redirect(slot_id));
    }
    let feedback = lang.text.waitlist_updated;
    render_admin_card(&pool, slot_id, current_user.id(), lang, feedback).await
}

async fn render_admin_card(
    pool: &SqlitePool,
    slot_id: i64,
    user_id: Uuid,
    lang: Language,
    feedback: &str,
) -> Result<Response, AppError> {
    let slot = find_slot(pool, slot_id)
        .await?
        .ok_or(AppError::BadRequest(Problem::GameMissing))?;
    Ok(Html(
        SlotCardTemplate {
            lang,
            slot,
            current_user_id: Some(user_id),
            current_user_is_admin: true,
            admin_mode: true,
            users: list_users(pool).await?,
            feedback: feedback.into(),
        }
        .render()?,
    )
    .into_response())
}

async fn users_fragment(
    State(pool): State<SqlitePool>,
    lang: Language,
    headers: HeaderMap,
) -> Result<Html<String>, AppError> {
    let current_user = current_user_from_headers(&pool, &headers).await?;
    Ok(Html(
        render_user_selector(&pool, current_user.as_ref(), false, lang).await?,
    ))
}

async fn render_user_selector(
    pool: &SqlitePool,
    user: Option<&UserIdentity>,
    out_of_band: bool,
    lang: Language,
) -> Result<String, AppError> {
    let template = UserSelectorTemplate {
        lang,
        out_of_band,
        users: if user.is_none() {
            list_users(pool).await?
        } else {
            Vec::new()
        },
        selected_user_id: user.map(|user| user.id),
        current_user_label: user.map_or_else(String::new, |user| {
            if user.has_admin_session {
                format!("{} | Admin", user.name)
            } else {
                user.name.clone()
            }
        }),
    };
    Ok(template.render()?)
}

async fn select_user(
    State(pool): State<SqlitePool>,
    Extension(push_config): Extension<push::Config>,
    uri: Uri,
    headers: HeaderMap,
    Form(form): Form<UserSelectionForm>,
) -> Result<Response, AppError> {
    origin::check_form_post(&headers, &uri, push_config.origin.as_deref())?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let member_name = form
        .member_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    let selected_user_id = if let Some(selected_user_id) = form.selected_user_id {
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM users WHERE id = ?")
            .bind(selected_user_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(AppError::BadRequest(Problem::SelectedMemberMissing))?
    } else if let Some(member_name) = member_name {
        exact_member(&mut tx, member_name)
            .await?
            .ok_or(AppError::BadRequest(Problem::ExactNameRequired))?
    } else if let Some(new_user_name) = form.new_user_name {
        let trimmed_name = new_user_name.trim();
        if trimmed_name.is_empty()
            || trimmed_name.chars().count() > 64
            || trimmed_name.chars().any(is_invisible)
        {
            return Err(AppError::BadRequest(Problem::BadName));
        }
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE name = ? COLLATE NOCASE)")
                .bind(trimmed_name)
                .fetch_one(&mut *tx)
                .await?;
        if exists {
            return Err(AppError::BadRequest(Problem::DuplicateName));
        }
        sqlx::query_scalar("INSERT INTO users (id, name) VALUES (?, ?) RETURNING id")
            .bind(Uuid::new_v4())
            .bind(trimmed_name)
            .fetch_one(&mut *tx)
            .await?
    } else {
        return Err(AppError::BadRequest(Problem::ChooseMember));
    };

    if let Some(token) = cookie_value(&headers, "admin_session") {
        sqlx::query("DELETE FROM admin_sessions WHERE token = ?")
            .bind(token)
            .execute(&mut *tx)
            .await?;
    }
    let device_cookie = push::detach(&mut tx, &headers, &push_config).await?;
    let identity_cookie = user_cookie_header_value(selected_user_id)?;
    tx.commit().await?;
    let mut response = identity_redirect(&headers, "/slots");
    response
        .headers_mut()
        .insert(header::SET_COOKIE, identity_cookie);
    response
        .headers_mut()
        .append(header::SET_COOKIE, admin_cookie("", 0)?);
    if let Some(cookie) = device_cookie {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
    Ok(response)
}

/// Returns true for control characters and for common invisible or
/// text-direction characters. Such characters make two names look the same.
fn is_invisible(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{00AD}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

/// Sends a plain form post back to its game card.
///
/// The `303 See Other` keeps a reload from posting the form again.
fn card_redirect(slot_id: i64) -> Response {
    Redirect::to(&format!("/slots#slot-{slot_id}")).into_response()
}

/// Finds the member whose name matches `name` exactly, ignoring the case of A–Z.
///
/// SQLite `NOCASE` folds only ASCII letters. The duplicate check for new
/// members uses the same rule.
///
/// Older data can have names that differ only in case. Then only the
/// case-sensitive match counts, so a typed name never picks another member.
async fn exact_member(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    name: &str,
) -> Result<Option<Uuid>, sqlx::Error> {
    let matches: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, name FROM users WHERE name = ? COLLATE NOCASE ORDER BY id")
            .bind(name)
            .fetch_all(&mut **tx)
            .await?;
    Ok(match matches.as_slice() {
        [(id, _)] => Some(*id),
        _ => matches
            .iter()
            .find(|(_, stored)| stored == name)
            .map(|(id, _)| *id),
    })
}

/// Asks a member without JavaScript to confirm a cancellation.
///
/// With JavaScript, the card posts the cancellation directly after a confirm
/// dialog. Without it, the Cancel form opens this page instead.
async fn cancel_page(
    State(pool): State<SqlitePool>,
    lang: Language,
    Path(slot_id): Path<i64>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let Some(user) = current_user_from_headers(&pool, &headers).await? else {
        return Ok(Redirect::to("/").into_response());
    };
    let slot = find_slot(&pool, slot_id)
        .await?
        .ok_or(AppError::BadRequest(Problem::SlotMissing))?;
    if !slot.has_user(&user.id) || slot.has_started() {
        return Ok(card_redirect(slot_id));
    }
    Ok(Html(
        CancelConfirmTemplate {
            title: lang.text.cancel_booking,
            lang,
            theme_awards: themes::awards(&pool, user.id).await?,
            slot,
            user_id: user.id,
        }
        .render()?,
    )
    .into_response())
}

fn identity_redirect(headers: &HeaderMap, destination: &str) -> Response {
    if headers
        .get("hx-request")
        .is_some_and(|value| value == "true")
    {
        ([(HeaderName::from_static("hx-redirect"), destination)], "").into_response()
    } else {
        Redirect::to(destination).into_response()
    }
}

async fn logout(
    State(pool): State<SqlitePool>,
    Extension(push_config): Extension<push::Config>,
    uri: Uri,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    origin::check_form_post(&headers, &uri, push_config.origin.as_deref())?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if let Some(token) = cookie_value(&headers, "admin_session") {
        sqlx::query("DELETE FROM admin_sessions WHERE token = ?")
            .bind(token)
            .execute(&mut *tx)
            .await?;
    }
    let device_cookie = push::detach(&mut tx, &headers, &push_config).await?;
    tx.commit().await?;
    let mut response = identity_redirect(&headers, "/");
    response
        .headers_mut()
        .insert(header::SET_COOKIE, identity_cookie("", 0)?);
    response
        .headers_mut()
        .append(header::SET_COOKIE, admin_cookie("", 0)?);
    if let Some(cookie) = device_cookie {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
    Ok(response)
}

async fn admin_login_page(
    State(pool): State<SqlitePool>,
    lang: Language,
    headers: HeaderMap,
) -> Result<Html<String>, AppError> {
    let user = current_user_from_headers(&pool, &headers)
        .await?
        .ok_or(AppError::IdentityChanged)?;
    admin_login_form(&pool, &user, lang, "").await
}

async fn admin_login_form(
    pool: &SqlitePool,
    user: &UserIdentity,
    lang: Language,
    error: &str,
) -> Result<Html<String>, AppError> {
    Ok(Html(
        AdminLoginTemplate {
            title: lang.text.admin_login,
            lang,
            theme_awards: themes::awards(pool, user.id).await?,
            error: error.into(),
            user_id: user.id,
            user_name: user.name.clone(),
        }
        .render()?,
    ))
}

async fn admin_login(
    State(pool): State<SqlitePool>,
    Extension(push_config): Extension<push::Config>,
    lang: Language,
    uri: Uri,
    headers: HeaderMap,
    Form(form): Form<AdminLoginForm>,
) -> Result<Response, AppError> {
    // Without this check, a same-site page could post wrong passwords and lock out an admin.
    origin::check_form_post(&headers, &uri, push_config.origin.as_deref())?;
    let user = current_user_from_headers(&pool, &headers)
        .await?
        .ok_or(AppError::IdentityChanged)?;
    if form.user_id != user.id {
        return Err(AppError::IdentityChanged);
    }
    let password = std::env::var("ADMIN_PASSWORD")
        .ok()
        .filter(|value| !value.is_empty())
        .ok_or(AppError::Forbidden(Problem::AdminNotConfigured))?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = clock::now().timestamp();
    sqlx::query("DELETE FROM admin_login_failures WHERE attempted_at <= ? - 900")
        .bind(now)
        .execute(&mut *tx)
        .await?;
    let failures: i64 =
        sqlx::query_scalar("SELECT count(*) FROM admin_login_failures WHERE user_id = ?")
            .bind(user.id)
            .fetch_one(&mut *tx)
            .await?;
    if failures >= 5 {
        tx.commit().await?;
        let message = lang.text.too_many_attempts;
        return Ok(admin_login_form(&pool, &user, lang, message)
            .await?
            .into_response());
    }
    if !bool::from(password.as_bytes().ct_eq(form.password.as_bytes())) {
        sqlx::query("INSERT INTO admin_login_failures (user_id, attempted_at) VALUES (?, ?)")
            .bind(user.id)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        let message = lang.text.wrong_password;
        return Ok(admin_login_form(&pool, &user, lang, message)
            .await?
            .into_response());
    }
    sqlx::query("DELETE FROM admin_login_failures WHERE user_id = ?")
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM admin_sessions WHERE expires_at <= ?")
        .bind(now)
        .execute(&mut *tx)
        .await?;
    if let Some(token) = cookie_value(&headers, "admin_session") {
        sqlx::query("DELETE FROM admin_sessions WHERE token = ?")
            .bind(token)
            .execute(&mut *tx)
            .await?;
    }
    let token: String = sqlx::query_scalar("SELECT lower(hex(randomblob(32)))")
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO admin_sessions (token, user_id, expires_at) VALUES (?, ?, ? + 43200)")
        .bind(&token)
        .bind(user.id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let mut response = identity_redirect(&headers, "/slots");
    response
        .headers_mut()
        .append(header::SET_COOKIE, admin_cookie(&token, 43_200)?);
    Ok(response)
}

async fn revoke_admin_session(pool: &SqlitePool, headers: &HeaderMap) -> Result<(), AppError> {
    if let Some(token) = cookie_value(headers, "admin_session") {
        sqlx::query("DELETE FROM admin_sessions WHERE token = ?")
            .bind(token)
            .execute(pool)
            .await?;
    }
    Ok(())
}

async fn admin_logout(
    State(pool): State<SqlitePool>,
    Extension(push_config): Extension<push::Config>,
    uri: Uri,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    origin::check_form_post(&headers, &uri, push_config.origin.as_deref())?;
    revoke_admin_session(&pool, &headers).await?;
    let mut response = identity_redirect(&headers, "/slots");
    response
        .headers_mut()
        .append(header::SET_COOKIE, admin_cookie("", 0)?);
    Ok(response)
}

fn admin_cookie(value: &str, max_age: u32) -> Result<HeaderValue, AppError> {
    let secure = if secure_cookies() { "; Secure" } else { "" };
    Ok(HeaderValue::from_str(&format!(
        "admin_session={value}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Lax{secure}"
    ))?)
}

async fn robots() -> &'static str {
    "User-agent: *\nDisallow: /"
}

/// Returns `ok` when the database answers, and `503` when it does not.
async fn healthz(State(pool): State<SqlitePool>) -> Response {
    match sqlx::query("SELECT 1").execute(&pool).await {
        Ok(_) => "ok".into_response(),
        Err(error) => {
            let mut response =
                (StatusCode::SERVICE_UNAVAILABLE, "database unavailable").into_response();
            error::record_causes(&mut response, &error);
            response
        }
    }
}

async fn manifest(Extension(brand): Extension<Brand>) -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "application/manifest+json")],
        match brand {
            Brand::Hoopline => include_str!("../assets/manifest.webmanifest"),
            Brand::Slomos => include_str!("../assets/img/favicons/manifest.webmanifest"),
        },
    )
}

async fn service_worker(Extension(brand): Extension<Brand>) -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        format!(
            "const appName = {:?};\n{}",
            brand.name(),
            include_str!("../assets/sw.js")
        ),
    )
}

fn user_cookie_header_value(user_id: Uuid) -> Result<HeaderValue, AppError> {
    identity_cookie(&user_id.to_string(), 31_536_000)
}

fn identity_cookie(value: &str, max_age: u32) -> Result<HeaderValue, AppError> {
    let secure = if secure_cookies() { "; Secure" } else { "" };
    let value =
        format!("user_id={value}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Lax{secure}");
    Ok(HeaderValue::from_str(&value)?)
}

/// Whether cookies get the `Secure` attribute. [`app`] sets it from `COOKIE_SECURE`.
static SECURE_COOKIES: OnceLock<bool> = OnceLock::new();

fn secure_cookies() -> bool {
    SECURE_COOKIES.get().copied().unwrap_or(false)
}

/// Reads `COOKIE_SECURE`. An unset or empty value means `false`.
///
/// # Errors
///
/// Returns a configuration error for a value other than `true` or `false`.
fn parse_cookie_secure(value: Option<&str>) -> Result<bool, AppError> {
    match value {
        None | Some("" | "false") => Ok(false),
        Some("true") => Ok(true),
        Some(_) => Err(AppError::Configuration(
            "COOKIE_SECURE must be true or false",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_secure_accepts_only_true_or_false() {
        assert!(!parse_cookie_secure(None).unwrap());
        assert!(!parse_cookie_secure(Some("")).unwrap());
        assert!(!parse_cookie_secure(Some("false")).unwrap());
        assert!(parse_cookie_secure(Some("true")).unwrap());
        for value in ["1", "0", "yes", "TRUE", "True", " true"] {
            assert!(
                matches!(
                    parse_cookie_secure(Some(value)),
                    Err(AppError::Configuration(_))
                ),
                "{value}"
            );
        }
    }
}
