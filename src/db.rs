use std::{str::FromStr, time::Duration};

use chrono::{DateTime, Datelike, Days, NaiveDate, NaiveTime, SecondsFormat, TimeZone, Utc};
use chrono_tz::Europe::Berlin;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions, SqliteRow};
use sqlx::{Row, SqlitePool};
use uuid::Uuid;

use crate::{
    activity::{
        ActivityKind, BookingActivity, BookingList, BookingsChoice, ExtraDetails, GameEditDetails,
        RemovalReason, record_booking_at, record_game_edit,
    },
    error::{AppError, Problem},
    i18n::Locale,
    models::{RosterEntry, Slot, UserIdentity},
};

#[derive(Clone, Copy, Debug, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MoveDirection {
    Up,
    Down,
}

/// Identifies who changes a roster, with the member ID or the admin's member ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Actor {
    /// A member changes their own booking. The start-time check applies.
    Member(Uuid),
    /// An admin changes a roster. Admins can edit games that have started.
    Admin(AdminId),
}

/// The member ID of the acting admin. Get it from `AdminIdentity::admin_id()`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AdminId(pub(crate) Uuid);

async fn checked_admin_slot(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    slot_id: i64,
    revision: i64,
) -> Result<(i64, i64), AppError> {
    let row = sqlx::query("SELECT revision, max_players, max_waitlist FROM slots WHERE id = ?")
        .bind(slot_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(AppError::BadRequest(Problem::GameMissing))?;
    if row.try_get::<i64, _>("revision")? != revision {
        return Err(AppError::StaleSlot);
    }
    Ok((row.try_get("max_players")?, row.try_get("max_waitlist")?))
}

/// Counts the players (`is_waitlist = 0`) or the waiters (`is_waitlist = 1`) of a game.
async fn list_count(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    slot_id: i64,
    is_waitlist: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT COUNT(*) FROM bookings WHERE slot_id = ? AND is_waitlist = ?")
        .bind(slot_id)
        .bind(is_waitlist)
        .fetch_one(&mut **tx)
        .await
}

/// Adds a member like a member sign-up and returns the list that they joined.
///
/// A free player place comes first, then a free waitlist place. Unlike a
/// sign-up, an admin can also add a member after the game starts.
///
/// # Errors
///
/// Returns [`AppError::StaleSlot`] for an old revision, and
/// [`Problem::ListsFull`] when both lists are full. Each error leaves the
/// roster, the revision, and the activity log unchanged.
pub(crate) async fn admin_add_member(
    pool: &SqlitePool,
    admin: AdminId,
    slot_id: i64,
    user_id: Uuid,
    revision: i64,
) -> Result<BookingList, AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let (max_players, max_waitlist) = checked_admin_slot(&mut tx, slot_id, revision).await?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id = ?)")
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await?;
    if !exists {
        return Err(AppError::BadRequest(Problem::MemberMissing));
    }
    let duplicate: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM bookings WHERE slot_id = ? AND user_id = ?)",
    )
    .bind(slot_id)
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;
    if duplicate {
        return Err(AppError::BadRequest(Problem::DuplicateMember));
    }
    let players = list_count(&mut tx, slot_id, 0).await?;
    let (list, count) = if players < max_players {
        (BookingList::Players, players)
    } else {
        let waiters = list_count(&mut tx, slot_id, 1).await?;
        if waiters >= max_waitlist {
            return Err(AppError::BadRequest(Problem::ListsFull));
        }
        (BookingList::Waitlist, waiters)
    };
    let is_waitlist = i64::from(list == BookingList::Waitlist);
    let now = crate::clock::now();
    crate::themes::settle_before_roster_edit(&mut tx, slot_id, now).await?;
    sqlx::query(
        "INSERT INTO bookings (slot_id, user_id, position, is_waitlist, created_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(slot_id)
    .bind(user_id)
    .bind(count + 1)
    .bind(is_waitlist)
    .bind(now.to_rfc3339_opts(SecondsFormat::Micros, true))
    .execute(&mut *tx)
    .await?;
    record_booking_at(
        &mut tx,
        BookingActivity::new(ActivityKind::AdminAdded, admin.0, user_id, slot_id),
        now,
    )
    .await?;
    increment_slot_revision(&mut tx, slot_id).await?;
    tx.commit().await?;
    Ok(list)
}

pub(crate) async fn admin_move_waiter(
    pool: &SqlitePool,
    admin: AdminId,
    slot_id: i64,
    user_id: Uuid,
    revision: i64,
    direction: MoveDirection,
) -> Result<(), AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    checked_admin_slot(&mut tx, slot_id, revision).await?;
    let position: i64 = sqlx::query_scalar(
        "SELECT position FROM bookings WHERE slot_id = ? AND user_id = ? AND is_waitlist = 1",
    )
    .bind(slot_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::BadRequest(Problem::MemberNotWaiting))?;
    let other = position
        + match direction {
            MoveDirection::Up => -1,
            MoveDirection::Down => 1,
        };
    let other_id: i64 = sqlx::query_scalar(
        "SELECT id FROM bookings WHERE slot_id = ? AND is_waitlist = 1 AND position = ?",
    )
    .bind(slot_id)
    .bind(other)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::BadRequest(Problem::CannotMoveMember))?;
    sqlx::query("UPDATE bookings SET position = ? WHERE id = ?")
        .bind(position)
        .bind(other_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE bookings SET position = ? WHERE slot_id = ? AND user_id = ?")
        .bind(other)
        .bind(slot_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    record_booking_at(
        &mut tx,
        BookingActivity {
            extra: ExtraDetails {
                from_position: Some(position),
                to_position: Some(other),
                ..ExtraDetails::default()
            },
            ..BookingActivity::new(ActivityKind::AdminMoved, admin.0, user_id, slot_id)
        },
        crate::clock::now(),
    )
    .await?;
    increment_slot_revision(&mut tx, slot_id).await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) struct GameEdit {
    pub slot_id: i64,
    pub revision: i64,
    pub datetime: DateTime<Utc>,
    pub venue: String,
    pub map_url: Option<String>,
    /// The new game length in minutes. `None` keeps the current length.
    pub duration_minutes: Option<i64>,
    /// What happens to existing bookings when the time or venue changes.
    pub bookings: Option<BookingsChoice>,
}

pub(crate) async fn edit_game(
    pool: &SqlitePool,
    admin: AdminId,
    edit: &GameEdit,
) -> Result<(), AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    checked_admin_slot(&mut tx, edit.slot_id, edit.revision).await?;
    let now = crate::clock::now();
    if edit.datetime <= now {
        return Err(AppError::BadRequest(Problem::PastGameTime));
    }
    let row = sqlx::query(
        "SELECT datetime, venue, map_url, duration_minutes, schedule_id FROM slots WHERE id = ?",
    )
    .bind(edit.slot_id)
    .fetch_one(&mut *tx)
    .await?;
    let old_datetime: String = row.try_get("datetime")?;
    let old_venue: String = row.try_get("venue")?;
    let old_map_url: String = row.try_get("map_url")?;
    let map_url = edit.map_url.as_deref().unwrap_or(&old_map_url);
    let old_duration: i64 = row.try_get("duration_minutes")?;
    let duration = edit.duration_minutes.unwrap_or(old_duration);
    let old = DateTime::parse_from_rfc3339(&old_datetime)
        .map_err(|_| AppError::BadRequest(Problem::InvalidExistingTime))?;
    let old = old.with_timezone(&Utc);
    if old <= now {
        return Err(AppError::BadRequest(Problem::GameStarted));
    }
    let mut details = GameEditDetails {
        old_starts_at: old.to_rfc3339_opts(SecondsFormat::Micros, true),
        new_starts_at: edit.datetime.to_rfc3339_opts(SecondsFormat::Micros, true),
        old_venue: old_venue.clone(),
        new_venue: edit.venue.clone(),
        old_map_url: old_map_url.clone(),
        new_map_url: map_url.to_owned(),
        old_duration_minutes: Some(old_duration),
        new_duration_minutes: Some(duration),
        bookings: None,
    };
    if old == edit.datetime && old_venue == edit.venue {
        // The start and venue stay, so bookings stay valid without a choice.
        if old_map_url != map_url || old_duration != duration {
            sqlx::query("UPDATE slots SET map_url = ?, duration_minutes = ?, revision = revision + 1 WHERE id = ?")
                .bind(map_url)
                .bind(duration)
                .bind(edit.slot_id)
                .execute(&mut *tx)
                .await?;
            record_game_edit(&mut tx, admin.0, edit.slot_id, old, &details, now).await?;
            tx.commit().await?;
        }
        return Ok(());
    }
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM bookings WHERE slot_id = ?")
        .bind(edit.slot_id)
        .fetch_one(&mut *tx)
        .await?;
    if count > 0 && edit.bookings.is_none() {
        return Err(AppError::BadRequest(Problem::ChooseBookingAction));
    }
    let collision: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM slots WHERE id != ? AND venue = ? AND julianday(datetime) = julianday(?))")
        .bind(edit.slot_id).bind(&edit.venue).bind(edit.datetime.to_rfc3339())
        .fetch_one(&mut *tx).await?;
    if collision {
        return Err(AppError::BadRequest(Problem::DuplicateGame));
    }
    if row.try_get::<Option<i64>, _>("schedule_id")?.is_none() {
        sqlx::query(
            "INSERT OR IGNORE INTO slot_generation_exclusions (venue, local_date) VALUES (?, ?)",
        )
        .bind(&old_venue)
        .bind(old.with_timezone(&Berlin).date_naive().to_string())
        .execute(&mut *tx)
        .await?;
    }
    details.bookings = edit.bookings;
    if edit.bookings == Some(BookingsChoice::Clear) {
        clear_bookings_for_edit(&mut tx, admin, edit.slot_id, now).await?;
    }
    sqlx::query("UPDATE slots SET datetime = ?, venue = ?, map_url = ?, duration_minutes = ?, is_override = 1, revision = revision + 1 WHERE id = ?")
        .bind(edit.datetime.to_rfc3339_opts(SecondsFormat::Secs, true))
        .bind(&edit.venue).bind(map_url).bind(duration).bind(edit.slot_id).execute(&mut *tx).await?;
    record_game_edit(&mut tx, admin.0, edit.slot_id, edit.datetime, &details, now).await?;
    tx.commit().await?;
    Ok(())
}

/// Removes every booking of a moved game and logs one `admin.removed` row per member.
async fn clear_bookings_for_edit(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    admin: AdminId,
    slot_id: i64,
    now: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    // One row per member, so a member can find who removed them.
    let members: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM bookings WHERE slot_id = ? ORDER BY is_waitlist, position",
    )
    .bind(slot_id)
    .fetch_all(&mut **tx)
    .await?;
    for member in members {
        record_booking_at(
            tx,
            BookingActivity {
                extra: ExtraDetails {
                    reason: Some(RemovalReason::GameEditClear),
                    ..ExtraDetails::default()
                },
                ..BookingActivity::new(ActivityKind::AdminRemoved, admin.0, member, slot_id)
            },
            now,
        )
        .await?;
    }
    sqlx::query("DELETE FROM bookings WHERE slot_id = ?")
        .bind(slot_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SignupOutcome {
    AddedPlayer,
    AddedWaitlist,
    AlreadySignedUp,
    Full,
    SlotNotFound,
    Started,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CancelOutcome {
    Cancelled,
    NotSignedUp,
    SlotNotFound,
    Stale,
    Started,
}

#[derive(Clone, Debug)]
struct SlotSchedule {
    id: i64,
    weekday: i64,
    time_local: String,
    venue: String,
    map_url: String,
    max_players: i64,
    max_waitlist: i64,
    duration_minutes: i64,
}

/// Initializes a `SQLite` pool, enables foreign keys, and runs migrations.
///
/// # Errors
///
/// Returns an error if the database cannot be opened, PRAGMA execution fails,
/// or migrations cannot be applied.
pub async fn init_pool(database_url: &str) -> Result<SqlitePool, sqlx::Error> {
    let max_connections = if database_url == "sqlite::memory:" {
        1
    } else {
        5
    };

    let mut connect_options = SqliteConnectOptions::from_str(database_url)?
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5));
    if database_url != "sqlite::memory:" {
        connect_options = connect_options.create_if_missing(true);
    }

    let mut pool_options = SqlitePoolOptions::new().max_connections(max_connections);
    if database_url == "sqlite::memory:" {
        // Closing the only connection destroys the in-memory database.
        pool_options = pool_options.idle_timeout(None).max_lifetime(None);
    }
    let pool = pool_options.connect_with(connect_options).await?;

    sqlx::query("PRAGMA foreign_keys = ON;")
        .execute(&pool)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;

    Ok(pool)
}

/// Creates slots that have opened under the Sunday release rule.
///
/// # Errors
///
/// Returns an error when schedule or slot write queries fail.
pub async fn create_upcoming_slots(
    pool: &SqlitePool,
    now: DateTime<Utc>,
) -> Result<i64, sqlx::Error> {
    let report = create_upcoming_slots_report(pool, now).await?;
    for warning in &report.warnings {
        eprintln!("slot generation: {}", warning.message(Locale::En));
    }
    Ok(report.created)
}

/// Fills upcoming games with sample players without removing existing bookings.
///
/// # Errors
/// Returns an error if the example data cannot be written.
pub(crate) async fn seed_preview_roster(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let slot_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM slots WHERE julianday(datetime) > julianday(?) ORDER BY julianday(datetime) DESC, id DESC LIMIT 1",
    )
    .bind(crate::clock::now().to_rfc3339())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(slot_id) = slot_id else {
        return Ok(());
    };
    sqlx::query("UPDATE slots SET revision = revision + 1, max_players = MAX(max_players, 15), max_waitlist = MAX(max_waitlist, 5) WHERE id = ? AND (max_players < 15 OR max_waitlist < 5)")
        .bind(slot_id)
        .execute(&mut *tx)
        .await?;
    let names = [
        "Amir Hassan",
        "Ben Fischer",
        "Chris Weber",
        "Daniel Müller",
        "Emil Becker",
        "Farid Khan",
        "Gabriel Santos",
        "Hana Kim",
        "Isaac Brown",
        "Jonas Schmidt",
        "Kai Nguyen",
        "Leon Wagner",
        "Maya Johnson",
        "Nina Bauer",
        "Omar Ali",
        "Paul Meyer",
        "Samira Ahmed",
    ];
    for name in names {
        sqlx::query("INSERT INTO users (id, name) VALUES (?, ?) ON CONFLICT(name) DO NOTHING")
            .bind(Uuid::new_v4())
            .bind(name)
            .execute(&mut *tx)
            .await?;
    }
    let sample_names = serde_json::to_string(&names).expect("serializing sample names cannot fail");
    fill_preview_list(&mut tx, slot_id, 0, 15, &sample_names).await?;
    fill_preview_list(&mut tx, slot_id, 1, 2, &sample_names).await?;
    let other_slots: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT id, MIN(max_players, 3 + abs(random() % 5))
         FROM slots WHERE id != ? AND julianday(datetime) > julianday(?)",
    )
    .bind(slot_id)
    .bind(crate::clock::now().to_rfc3339())
    .fetch_all(&mut *tx)
    .await?;
    for (other_slot, player_count) in other_slots {
        fill_preview_list(&mut tx, other_slot, 0, player_count, &sample_names).await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn fill_preview_list(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    slot_id: i64,
    is_waitlist: i64,
    target: i64,
    sample_names: &str,
) -> Result<(), sqlx::Error> {
    let (count, last_position): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(MAX(position), 0) FROM bookings WHERE slot_id = ? AND is_waitlist = ?",
    )
    .bind(slot_id)
    .bind(is_waitlist)
    .fetch_one(&mut **tx)
    .await?;
    let added = sqlx::query(
        "INSERT INTO bookings (slot_id, user_id, position, is_waitlist)
         SELECT ?, id, ? + row_number() OVER (), ?
         FROM (SELECT id FROM users WHERE name IN (SELECT value FROM json_each(?))
               AND NOT EXISTS (SELECT 1 FROM bookings WHERE slot_id = ? AND user_id = users.id)
               ORDER BY random() LIMIT ?)",
    )
    .bind(slot_id)
    .bind(last_position)
    .bind(is_waitlist)
    .bind(sample_names)
    .bind(slot_id)
    .bind((target - count).max(0))
    .execute(&mut **tx)
    .await?;
    if added.rows_affected() > 0 {
        increment_slot_revision(tx, slot_id).await?;
    }
    Ok(())
}

pub(crate) struct GenerationReport {
    pub created: i64,
    pub warnings: Vec<GenerationWarning>,
}

/// Why generation skipped a game.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SkipReason {
    /// The local time does not exist or is ambiguous because of daylight saving.
    InvalidTime,
    /// Another generated game uses this time and venue.
    Duplicate,
}

impl SkipReason {
    const fn code(self) -> &'static str {
        match self {
            Self::InvalidTime => "invalid",
            Self::Duplicate => "duplicate",
        }
    }

    fn from_code(code: &str) -> Option<Self> {
        match code {
            "invalid" => Some(Self::InvalidTime),
            "duplicate" => Some(Self::Duplicate),
            _ => None,
        }
    }
}

/// One game that generation skipped.
pub(crate) struct GenerationWarning {
    pub reason: SkipReason,
    pub schedule_id: i64,
    pub venue: String,
    pub date: NaiveDate,
}

impl GenerationWarning {
    /// Encodes the warning as `reason,date,schedule_id` for a redirect query.
    ///
    /// The query holds only typed values. The venue is not included; the
    /// schedule page reads it from the schedule.
    pub(crate) fn to_query(&self) -> String {
        format!("{},{},{}", self.reason.code(), self.date, self.schedule_id)
    }

    /// Decodes a value from [`Self::to_query`].
    ///
    /// `venue_of` returns the venue of a schedule ID. Returns `None` for a
    /// malformed value or an unknown schedule.
    pub(crate) fn from_query(
        value: &str,
        venue_of: impl Fn(i64) -> Option<String>,
    ) -> Option<Self> {
        let mut parts = value.split(',');
        let reason = SkipReason::from_code(parts.next()?)?;
        let date = parts.next()?.parse().ok()?;
        let schedule_id = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            reason,
            schedule_id,
            venue: venue_of(schedule_id)?,
            date,
        })
    }

    pub(crate) fn message(&self, locale: Locale) -> String {
        let Self { venue, date, .. } = self;
        match (self.reason, locale) {
            (SkipReason::InvalidTime, Locale::En) => {
                format!("Skipped {venue} on {date}: local time is invalid or ambiguous.")
            }
            (SkipReason::Duplicate, Locale::En) => {
                format!("Skipped {venue} on {date}: another game uses this time and location.")
            }
            (SkipReason::InvalidTime, Locale::De) => format!(
                "{venue} am {} übersprungen: Die Uhrzeit ist ungültig oder nicht eindeutig.",
                date.format("%d.%m.%Y")
            ),
            (SkipReason::Duplicate, Locale::De) => format!(
                "{venue} am {} übersprungen: An diesem Ort findet zur selben Zeit bereits ein Spiel statt.",
                date.format("%d.%m.%Y")
            ),
        }
    }
}

pub(crate) async fn create_upcoming_slots_report(
    pool: &SqlitePool,
    now: DateTime<Utc>,
) -> Result<GenerationReport, sqlx::Error> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let schedules = list_active_slot_schedules(&mut tx).await?;
    if schedules.is_empty() {
        return Ok(GenerationReport {
            created: 0,
            warnings: Vec::new(),
        });
    }

    let release: String =
        sqlx::query_scalar("SELECT sunday_release_time FROM schedule_settings WHERE id = 1")
            .fetch_one(&mut *tx)
            .await?;
    let release_time = NaiveTime::parse_from_str(&release, "%H:%M")
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    let last_date = crate::scheduling::latest_open_date(now, release_time)
        .map_err(|error| sqlx::Error::Protocol(error.into()))?;
    let mut created_count = 0_i64;
    let mut warnings = Vec::new();
    let start_date = now.with_timezone(&Berlin).date_naive();

    for day_offset in 0_u64..21 {
        let Some(target_date) = start_date.checked_add_days(Days::new(day_offset)) else {
            continue;
        };
        if target_date > last_date {
            break;
        }
        let target_weekday = weekday_to_number(target_date.weekday());
        for schedule in &schedules {
            if schedule.weekday != target_weekday {
                continue;
            }
            let time = NaiveTime::parse_from_str(&schedule.time_local, "%H:%M")
                .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
            let Some(local) = Berlin
                .from_local_datetime(&target_date.and_time(time))
                .single()
            else {
                warnings.push(GenerationWarning {
                    reason: SkipReason::InvalidTime,
                    schedule_id: schedule.id,
                    venue: schedule.venue.clone(),
                    date: target_date,
                });
                continue;
            };
            if local <= now {
                continue;
            }
            let datetime = local
                .with_timezone(&Utc)
                .to_rfc3339_opts(SecondsFormat::Secs, true);
            let collision: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM slots WHERE venue = ? AND julianday(datetime) = julianday(?) AND schedule_id IS NOT NULL AND NOT (schedule_id = ? AND occurrence_date = ?))")
                .bind(&schedule.venue).bind(&datetime).bind(schedule.id).bind(target_date.to_string())
                .fetch_one(&mut *tx).await?;
            if collision {
                warnings.push(GenerationWarning {
                    reason: SkipReason::Duplicate,
                    schedule_id: schedule.id,
                    venue: schedule.venue.clone(),
                    date: target_date,
                });
                continue;
            }
            let created = insert_generated_slot(&mut tx, schedule, &datetime, target_date).await?;
            created_count += i64::try_from(created).unwrap_or_default();
        }
    }

    tx.commit().await?;
    Ok(GenerationReport {
        created: created_count,
        warnings,
    })
}

/// Inserts one generated game unless a manual game or an exclusion covers that date.
///
/// Returns the number of inserted rows, 0 or 1.
async fn insert_generated_slot(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    schedule: &SlotSchedule,
    datetime: &str,
    target_date: NaiveDate,
) -> Result<u64, sqlx::Error> {
    // Keep existing booked slots, including slots created under the old UTC schedule.
    let day_start = Berlin
        .from_local_datetime(&target_date.and_time(NaiveTime::MIN))
        .single()
        .ok_or_else(|| sqlx::Error::Protocol("invalid local date".into()))?;
    let day_end = Berlin
        .from_local_datetime(&(target_date + Days::new(1)).and_time(NaiveTime::MIN))
        .single()
        .ok_or_else(|| sqlx::Error::Protocol("invalid local date".into()))?;
    let result = sqlx::query(
        "INSERT INTO slots (datetime, venue, map_url, max_players, max_waitlist, duration_minutes, schedule_id, occurrence_date)
         SELECT ?, ?, ?, ?, ?, ?, ?, ? WHERE NOT EXISTS (
             SELECT 1 FROM slots WHERE schedule_id IS NULL AND venue = ?
             AND julianday(datetime) >= julianday(?) AND julianday(datetime) < julianday(?)
         ) AND NOT EXISTS (
             SELECT 1 FROM slot_generation_exclusions WHERE venue = ? AND local_date = ?
         ) ON CONFLICT DO NOTHING",
    )
    .bind(datetime)
    .bind(&schedule.venue)
    .bind(&schedule.map_url)
    .bind(schedule.max_players)
    .bind(schedule.max_waitlist)
    .bind(schedule.duration_minutes)
    .bind(schedule.id)
    .bind(target_date.to_string())
    .bind(&schedule.venue)
    .bind(day_start.to_rfc3339())
    .bind(day_end.to_rfc3339())
    .bind(&schedule.venue)
    .bind(target_date.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(result.rows_affected())
}

/// Returns slots with booking names split into players and waitlist.
///
/// # Errors
///
/// Returns an error when the slot or booking query fails, or row decoding fails.
pub async fn list_slots(pool: &SqlitePool) -> Result<Vec<Slot>, sqlx::Error> {
    list_slots_at(pool, crate::clock::now()).await
}

/// Returns slots from the current Berlin calendar day onward.
///
/// # Errors
/// Returns an error when querying or decoding slots fails.
pub async fn list_slots_at(
    pool: &SqlitePool,
    now: DateTime<Utc>,
) -> Result<Vec<Slot>, sqlx::Error> {
    let rows = sqlx::query(
        r"
        SELECT
            s.id,
            s.revision,
            s.is_override,
            s.datetime,
            s.venue,
            s.map_url,
            s.max_players,
            s.max_waitlist,
            s.duration_minutes,
            b.is_waitlist,
            b.user_id,
            u.name
        FROM slots s
        LEFT JOIN bookings b ON b.slot_id = s.id
        LEFT JOIN users u ON u.id = b.user_id
        WHERE julianday(s.datetime) >= julianday(?)
        ORDER BY julianday(s.datetime), s.id, b.is_waitlist, b.position
        ",
    )
    .bind(
        Berlin
            .from_local_datetime(
                &now.with_timezone(&Berlin)
                    .date_naive()
                    .and_time(NaiveTime::MIN),
            )
            .single()
            .ok_or_else(|| sqlx::Error::Protocol("invalid Berlin day start".into()))?
            .to_rfc3339(),
    )
    .fetch_all(pool)
    .await?;

    let mut slots = slots_from_rows(rows)?;
    crate::history::attach_departures(pool, &mut slots).await?;
    Ok(slots)
}

/// Returns a single slot with booking names split into players and waitlist.
///
/// # Errors
///
/// Returns an error when the slot query fails, or row decoding fails.
pub async fn find_slot(pool: &SqlitePool, slot_id: i64) -> Result<Option<Slot>, sqlx::Error> {
    let rows = sqlx::query(
        r"
        SELECT
            s.id,
            s.revision,
            s.is_override,
            s.datetime,
            s.venue,
            s.map_url,
            s.max_players,
            s.max_waitlist,
            s.duration_minutes,
            b.is_waitlist,
            b.user_id,
            u.name
        FROM slots s
        LEFT JOIN bookings b ON b.slot_id = s.id
        LEFT JOIN users u ON u.id = b.user_id
        WHERE s.id = ?
        ORDER BY s.datetime, s.id, b.is_waitlist, b.position
        ",
    )
    .bind(slot_id)
    .fetch_all(pool)
    .await?;

    let mut slots = slots_from_rows(rows)?;
    crate::history::attach_departures(pool, &mut slots).await?;
    Ok(slots.pop())
}

/// Signs up a user to either player list or waitlist for a slot.
/// Used by integration tests.
///
/// # Errors
///
/// Returns an error when querying or writing booking data fails.
pub async fn signup_for_slot(
    pool: &SqlitePool,
    slot_id: i64,
    user_id: Uuid,
) -> Result<SignupOutcome, sqlx::Error> {
    Ok(signup_with_push(pool, slot_id, user_id, None).await?.0)
}

pub(crate) async fn signup_with_push(
    pool: &SqlitePool,
    slot_id: i64,
    user_id: Uuid,
    binding: Option<&crate::push::Binding>,
) -> Result<(SignupOutcome, Option<crate::push::BindOutcome>), sqlx::Error> {
    signup_with_clock(pool, slot_id, user_id, binding, crate::clock::now).await
}

async fn signup_with_clock(
    pool: &SqlitePool,
    slot_id: i64,
    user_id: Uuid,
    binding: Option<&crate::push::Binding>,
    clock: impl FnOnce() -> DateTime<Utc>,
) -> Result<(SignupOutcome, Option<crate::push::BindOutcome>), sqlx::Error> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = clock();
    let slot_limits = sqlx::query("SELECT max_players, max_waitlist, julianday(datetime) <= julianday(?) AS started FROM slots WHERE id = ?")
        .bind(now.to_rfc3339())
        .bind(slot_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(slot_limits) = slot_limits else {
        return Ok((SignupOutcome::SlotNotFound, None));
    };
    if slot_limits.try_get::<i64, _>("started")? != 0 {
        return Ok((SignupOutcome::Started, None));
    }
    let max_players: i64 = slot_limits.try_get("max_players")?;
    let max_waitlist: i64 = slot_limits.try_get("max_waitlist")?;

    let already_signed_up: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM bookings WHERE slot_id = ? AND user_id = ?")
            .bind(slot_id)
            .bind(user_id)
            .fetch_one(&mut *tx)
            .await?;
    if already_signed_up > 0 {
        return Ok((SignupOutcome::AlreadySignedUp, None));
    }

    let player_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM bookings WHERE slot_id = ? AND is_waitlist = 0")
            .bind(slot_id)
            .fetch_one(&mut *tx)
            .await?;
    if player_count < max_players {
        sqlx::query(
            "INSERT INTO bookings (slot_id, user_id, position, is_waitlist, created_at) VALUES (?, ?, ?, 0, ?)",
        )
        .bind(slot_id)
        .bind(user_id)
        .bind(player_count + 1)
        .bind(now.to_rfc3339_opts(SecondsFormat::Micros, true))
        .execute(&mut *tx)
        .await?;
        increment_slot_revision(&mut tx, slot_id).await?;
        record_booking_at(
            &mut tx,
            BookingActivity::new(ActivityKind::SignedUp, user_id, user_id, slot_id),
            now,
        )
        .await?;
        tx.commit().await?;
        return Ok((SignupOutcome::AddedPlayer, None));
    }

    let waitlist_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM bookings WHERE slot_id = ? AND is_waitlist = 1")
            .bind(slot_id)
            .fetch_one(&mut *tx)
            .await?;
    if waitlist_count < max_waitlist {
        sqlx::query(
            "INSERT INTO bookings (slot_id, user_id, position, is_waitlist, created_at) VALUES (?, ?, ?, 1, ?)",
        )
        .bind(slot_id)
        .bind(user_id)
        .bind(waitlist_count + 1)
        .bind(now.to_rfc3339_opts(SecondsFormat::Micros, true))
        .execute(&mut *tx)
        .await?;
        increment_slot_revision(&mut tx, slot_id).await?;
        record_booking_at(
            &mut tx,
            BookingActivity::new(ActivityKind::SignedUp, user_id, user_id, slot_id),
            now,
        )
        .await?;
        let binding_result = if let Some(binding) = binding {
            Some(bind_without_blocking_booking(&mut tx, user_id, binding).await?)
        } else {
            None
        };
        tx.commit().await?;
        return Ok((SignupOutcome::AddedWaitlist, binding_result));
    }

    Ok((SignupOutcome::Full, None))
}

async fn bind_without_blocking_booking(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    user_id: Uuid,
    binding: &crate::push::Binding,
) -> Result<crate::push::BindOutcome, sqlx::Error> {
    sqlx::query("SAVEPOINT push_binding")
        .execute(&mut **tx)
        .await?;
    let result = crate::push::bind(tx, user_id, binding).await;
    if result.is_err() {
        sqlx::query("ROLLBACK TO push_binding")
            .execute(&mut **tx)
            .await?;
    }
    sqlx::query("RELEASE push_binding")
        .execute(&mut **tx)
        .await?;
    Ok(result.unwrap_or(crate::push::BindOutcome::Unavailable))
}

/// Cancels a user's booking and promotes waitlist #1 when needed.
///
/// # Errors
///
/// Returns an error when querying or writing booking data fails.
pub async fn cancel_booking_for_slot(
    pool: &SqlitePool,
    slot_id: i64,
    user_id: Uuid,
) -> Result<CancelOutcome, sqlx::Error> {
    cancel_booking(
        pool,
        slot_id,
        user_id,
        None,
        Actor::Member(user_id),
        crate::clock::now,
    )
    .await
}

/// Removes a member's booking as an admin, also from a game that has started.
pub(crate) async fn cancel_booking_checked(
    pool: &SqlitePool,
    admin: AdminId,
    slot_id: i64,
    user_id: Uuid,
    revision: Option<i64>,
) -> Result<CancelOutcome, sqlx::Error> {
    cancel_booking(
        pool,
        slot_id,
        user_id,
        revision,
        Actor::Admin(admin),
        crate::clock::now,
    )
    .await
}

async fn cancel_booking(
    pool: &SqlitePool,
    slot_id: i64,
    user_id: Uuid,
    revision: Option<i64>,
    actor: Actor,
    clock: impl FnOnce() -> DateTime<Utc>,
) -> Result<CancelOutcome, sqlx::Error> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = clock();
    if let Some(outcome) = cancellation_slot_status(&mut tx, slot_id, revision, actor, now).await? {
        return Ok(outcome);
    }
    if !remove_booking(&mut tx, slot_id, user_id, actor, now).await? {
        return Ok(CancelOutcome::NotSignedUp);
    }
    tx.commit().await?;
    Ok(CancelOutcome::Cancelled)
}

/// Removes one booking, logs it, and promotes the first waiter when a player leaves.
///
/// Returns `false` when the member has no booking for the game.
async fn remove_booking(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    slot_id: i64,
    user_id: Uuid,
    actor: Actor,
    now: DateTime<Utc>,
) -> Result<bool, sqlx::Error> {
    let booking = sqlx::query(
        "SELECT id, position, is_waitlist FROM bookings WHERE slot_id = ? AND user_id = ?",
    )
    .bind(slot_id)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(booking) = booking else {
        return Ok(false);
    };
    let (booking_id, booking_position, is_waitlist): (i64, i64, i64) = (
        booking.try_get("id")?,
        booking.try_get("position")?,
        booking.try_get("is_waitlist")?,
    );

    // Admin actions use `admin.*` kinds. Theme awards read `booking.cancelled`
    // and `booking.promoted`, so reusing those kinds would change award counts.
    let activity = match actor {
        Actor::Member(member_id) => {
            BookingActivity::new(ActivityKind::Cancelled, member_id, user_id, slot_id)
        }
        Actor::Admin(admin) => {
            crate::themes::settle_before_roster_edit(tx, slot_id, now).await?;
            BookingActivity::new(ActivityKind::AdminRemoved, admin.0, user_id, slot_id)
        }
    };
    let cancellation_id = record_booking_at(tx, activity, now).await?;
    delete_booking_row(tx, booking_id, slot_id, is_waitlist, booking_position).await?;

    if is_waitlist == 0 {
        promote_first_waiter(tx, slot_id, actor, cancellation_id, now).await?;
    }
    increment_slot_revision(tx, slot_id).await?;
    Ok(true)
}

/// Deletes one booking and closes the gap in its list.
async fn delete_booking_row(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    booking_id: i64,
    slot_id: i64,
    is_waitlist: i64,
    position: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM bookings WHERE id = ?")
        .bind(booking_id)
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        "UPDATE bookings
         SET position = position - 1
         WHERE slot_id = ? AND is_waitlist = ? AND position > ?",
    )
    .bind(slot_id)
    .bind(is_waitlist)
    .bind(position)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn promote_first_waiter(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    slot_id: i64,
    actor: Actor,
    cancellation_id: i64,
    now: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    let waitlist_top = sqlx::query(
        "SELECT id, position, user_id
         FROM bookings
         WHERE slot_id = ? AND is_waitlist = 1
         ORDER BY position ASC
         LIMIT 1",
    )
    .bind(slot_id)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(waitlist_top) = waitlist_top {
        let (kind, actor_user_id) = match actor {
            Actor::Member(member_id) => (ActivityKind::Promoted, member_id),
            Actor::Admin(admin) => (ActivityKind::AdminAutoPromoted, admin.0),
        };
        record_booking_at(
            tx,
            BookingActivity {
                caused_by_activity_id: Some(cancellation_id),
                ..BookingActivity::new(
                    kind,
                    actor_user_id,
                    waitlist_top.try_get("user_id")?,
                    slot_id,
                )
            },
            now,
        )
        .await?;
        let promoted_booking_id: i64 = waitlist_top.try_get("id")?;
        let promoted_waitlist_position: i64 = waitlist_top.try_get("position")?;

        let next_player_position: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(position), 0) + 1 FROM bookings WHERE slot_id = ? AND is_waitlist = 0",
        )
        .bind(slot_id)
        .fetch_one(&mut **tx)
        .await?;

        sqlx::query(
            "UPDATE bookings
             SET is_waitlist = 0, position = ?
             WHERE id = ?",
        )
        .bind(next_player_position)
        .bind(promoted_booking_id)
        .execute(&mut **tx)
        .await?;

        enqueue_promotion(tx, promoted_booking_id).await?;

        sqlx::query(
            "UPDATE bookings
             SET position = position - 1
             WHERE slot_id = ? AND is_waitlist = 1 AND position > ?",
        )
        .bind(slot_id)
        .bind(promoted_waitlist_position)
        .execute(&mut **tx)
        .await?;
    }

    Ok(())
}

async fn enqueue_promotion(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    booking_id: i64,
) -> Result<(), sqlx::Error> {
    let now = crate::clock::now().timestamp();
    sqlx::query(
        "INSERT INTO push_jobs
                    (kind, device_id, generation, user_id, booking_id,
                     created_at, next_attempt_at, expires_at)
                 SELECT 'waitlist_promoted', d.id, d.generation, b.user_id, b.id,
                        ?, ?, MIN(unixepoch(s.datetime), ?)
                 FROM bookings b
                 JOIN slots s ON s.id = b.slot_id
                 JOIN push_devices d ON d.user_id = b.user_id
                 WHERE b.id = ? AND d.enabled = 1 AND d.endpoint IS NOT NULL",
    )
    .bind(now)
    .bind(now)
    .bind(now + 30 * 60)
    .bind(booking_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn increment_slot_revision(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    slot_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE slots SET revision = revision + 1 WHERE id = ?")
        .bind(slot_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn cancellation_slot_status(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    slot_id: i64,
    revision: Option<i64>,
    actor: Actor,
    now: DateTime<Utc>,
) -> Result<Option<CancelOutcome>, sqlx::Error> {
    let slot = sqlx::query(
        "SELECT revision, julianday(datetime) <= julianday(?) AS started FROM slots WHERE id = ?",
    )
    .bind(now.to_rfc3339_opts(SecondsFormat::Micros, true))
    .bind(slot_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(slot) = slot else {
        return Ok(Some(CancelOutcome::SlotNotFound));
    };
    if let Some(revision) = revision
        && slot.try_get::<i64, _>("revision")? != revision
    {
        return Ok(Some(CancelOutcome::Stale));
    }
    // Members cannot cancel after the start. Admins can still correct the roster.
    let started = slot.try_get::<Option<bool>, _>("started")? == Some(true);
    match actor {
        Actor::Member(_) if started => Ok(Some(CancelOutcome::Started)),
        Actor::Member(_) | Actor::Admin(_) => Ok(None),
    }
}

async fn list_active_slot_schedules(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
) -> Result<Vec<SlotSchedule>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, weekday, time_local, venue, map_url, max_players, max_waitlist, duration_minutes
         FROM slot_schedules
         WHERE is_active = 1",
    )
    .fetch_all(&mut **tx)
    .await?;

    rows.into_iter()
        .map(|row| {
            Ok(SlotSchedule {
                id: row.try_get("id")?,
                weekday: row.try_get("weekday")?,
                time_local: row.try_get("time_local")?,
                venue: row.try_get("venue")?,
                map_url: row.try_get("map_url")?,
                max_players: row.try_get("max_players")?,
                max_waitlist: row.try_get("max_waitlist")?,
                duration_minutes: row.try_get("duration_minutes")?,
            })
        })
        .collect()
}

fn weekday_to_number(weekday: chrono::Weekday) -> i64 {
    match weekday {
        chrono::Weekday::Mon => 1,
        chrono::Weekday::Tue => 2,
        chrono::Weekday::Wed => 3,
        chrono::Weekday::Thu => 4,
        chrono::Weekday::Fri => 5,
        chrono::Weekday::Sat => 6,
        chrono::Weekday::Sun => 7,
    }
}

fn slots_from_rows(rows: Vec<SqliteRow>) -> Result<Vec<Slot>, sqlx::Error> {
    let mut slots = Vec::new();
    let mut current_slot: Option<Slot> = None;

    for row in rows {
        let slot_id: i64 = row.get("id");

        if current_slot.as_ref().map(|slot| slot.id) != Some(slot_id) {
            if let Some(finished) = current_slot.take() {
                slots.push(finished);
            }
            let datetime: String = row.get("datetime");
            // Parse once. An invalid time stays `None` and counts as started.
            let starts_at = DateTime::parse_from_rfc3339(&datetime)
                .ok()
                .map(|time| time.with_timezone(&Utc));
            current_slot = Some(Slot {
                id: slot_id,
                revision: row.get("revision"),
                is_override: row.get::<i64, _>("is_override") != 0,
                datetime,
                starts_at,
                venue: row.get("venue"),
                map_url: row.get("map_url"),
                max_players: usize::try_from(row.try_get::<i64, _>("max_players")?)
                    .map_err(|error| sqlx::Error::Decode(Box::new(error)))?,
                max_waitlist: usize::try_from(row.try_get::<i64, _>("max_waitlist")?)
                    .map_err(|error| sqlx::Error::Decode(Box::new(error)))?,
                duration_minutes: row.try_get("duration_minutes")?,
                players: Vec::new(),
                waitlist: Vec::new(),
                departures: Vec::new(),
            });
        }

        let maybe_name: Option<String> = row.try_get("name")?;
        if let Some(name) = maybe_name {
            let is_waitlist: i64 = row.get("is_waitlist");
            let user_id: Uuid = row.get("user_id");
            if let Some(slot) = current_slot.as_mut() {
                let entry = RosterEntry { user_id, name };
                if is_waitlist == 1 {
                    slot.waitlist.push(entry);
                } else {
                    slot.players.push(entry);
                }
            }
        }
    }

    if let Some(finished) = current_slot {
        slots.push(finished);
    }

    Ok(slots)
}

/// Returns all users ordered by display name.
///
/// # Errors
///
/// Returns an error when user querying or row decoding fails.
pub async fn list_users(pool: &SqlitePool) -> Result<Vec<UserIdentity>, sqlx::Error> {
    let rows = sqlx::query("SELECT id, name FROM users ORDER BY name ASC")
        .fetch_all(pool)
        .await?;

    rows.into_iter()
        .map(|row| {
            Ok(UserIdentity {
                id: row.try_get("id")?,
                name: row.try_get("name")?,
                has_admin_session: false,
            })
        })
        .collect()
}

/// Changes the display name of a member and logs the change.
///
/// Bookings, sessions, push devices and theme progress refer to the member ID,
/// so they keep working. Earlier activity rows keep the old name. The member
/// must type the new name to sign in on a new device.
///
/// # Errors
///
/// Returns [`Problem::BadName`] for an empty, too long or invisible-character
/// name, [`Problem::MemberMissing`] for an unknown member, and
/// [`Problem::NameTaken`] when another member has the name, ignoring the case
/// of A–Z. Returns [`Problem::AdminRequired`] when the admin was deleted
/// meanwhile. Returns a database error when a query fails.
pub(crate) async fn rename_member(
    pool: &SqlitePool,
    admin: AdminId,
    member_id: Uuid,
    new_name: &str,
    now: DateTime<Utc>,
) -> Result<(), AppError> {
    let new_name = crate::validated_member_name(new_name)?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    ensure_admin_exists(&mut tx, admin).await?;
    let old_name: String = sqlx::query_scalar("SELECT name FROM users WHERE id = ?")
        .bind(member_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(AppError::BadRequest(Problem::MemberMissing))?;
    if old_name == new_name {
        return Ok(());
    }
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM users WHERE name = ? COLLATE NOCASE AND id != ?)",
    )
    .bind(new_name)
    .bind(member_id)
    .fetch_one(&mut *tx)
    .await?;
    if taken {
        return Err(AppError::BadRequest(Problem::NameTaken));
    }
    sqlx::query("UPDATE users SET name = ? WHERE id = ?")
        .bind(new_name)
        .bind(member_id)
        .execute(&mut *tx)
        .await?;
    let details = crate::activity::MemberRenameDetails {
        old_name,
        new_name: new_name.to_owned(),
    };
    crate::activity::record_member_rename(&mut tx, admin.0, member_id, &details, now).await?;
    tx.commit().await?;
    Ok(())
}

/// Deletes a member and all of their bookings. This cannot be undone.
///
/// Bookings for games that have not started are removed like an admin
/// removal: each is logged and the first waiter moves up and gets a push
/// message. Theme progress for started games is saved first, so other members
/// keep their counts. If that saves a milestone for the deleted member, the
/// award row stays in the history, because the member earned it. Bookings for
/// started games are then deleted without a promotion, and their lists close
/// up. History rows keep the name but lose the link to the member. Sessions,
/// theme progress, push devices and push jobs are deleted.
///
/// # Errors
///
/// Returns [`Problem::CannotDeleteSelf`] when the admin selects themself,
/// [`Problem::AdminRequired`] when the admin was deleted meanwhile, and
/// [`Problem::MemberMissing`] for an unknown member. Returns a database error
/// when a query fails.
pub(crate) async fn delete_member(
    pool: &SqlitePool,
    admin: AdminId,
    member_id: Uuid,
    now: DateTime<Utc>,
) -> Result<(), AppError> {
    if admin.0 == member_id {
        return Err(AppError::BadRequest(Problem::CannotDeleteSelf));
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    ensure_admin_exists(&mut tx, admin).await?;
    if !member_exists(&mut tx, member_id).await? {
        return Err(AppError::BadRequest(Problem::MemberMissing));
    }
    crate::themes::settle_all_due(&mut tx, now).await?;

    let now_text = now.to_rfc3339_opts(SecondsFormat::Micros, true);
    let upcoming: Vec<i64> = sqlx::query_scalar(
        "SELECT b.slot_id FROM bookings b JOIN slots s ON s.id = b.slot_id
         WHERE b.user_id = ? AND julianday(s.datetime) > julianday(?)
         ORDER BY julianday(s.datetime), s.id",
    )
    .bind(member_id)
    .bind(&now_text)
    .fetch_all(&mut *tx)
    .await?;
    for &slot_id in &upcoming {
        remove_booking(&mut tx, slot_id, member_id, Actor::Admin(admin), now).await?;
    }
    let started: Vec<(i64, i64, i64, i64)> =
        sqlx::query_as("SELECT id, slot_id, is_waitlist, position FROM bookings WHERE user_id = ?")
            .bind(member_id)
            .fetch_all(&mut *tx)
            .await?;

    let details = crate::activity::MemberDeleteDetails {
        upcoming_bookings_removed: upcoming.len(),
        past_bookings_deleted: started.len(),
    };
    crate::activity::record_member_delete(&mut tx, admin.0, member_id, &details, now).await?;
    for &(booking_id, slot_id, is_waitlist, position) in &started {
        delete_booking_row(&mut tx, booking_id, slot_id, is_waitlist, position).await?;
        increment_slot_revision(&mut tx, slot_id).await?;
    }
    sqlx::query("DELETE FROM push_devices WHERE user_id = ?")
        .bind(member_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(member_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Returns `AdminRequired` when another admin deleted this admin after the session check.
async fn ensure_admin_exists(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    admin: AdminId,
) -> Result<(), AppError> {
    if member_exists(tx, admin.0).await? {
        Ok(())
    } else {
        Err(AppError::Forbidden(Problem::AdminRequired))
    }
}

async fn member_exists(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    member_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id = ?)")
        .bind(member_id)
        .fetch_one(&mut **tx)
        .await
}

/// Counts the member's bookings for games that have not started.
///
/// # Errors
///
/// Returns an error when the query fails.
pub(crate) async fn upcoming_booking_count(
    pool: &SqlitePool,
    member_id: Uuid,
    now: DateTime<Utc>,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT count(*) FROM bookings b JOIN slots s ON s.id = b.slot_id
         WHERE b.user_id = ? AND julianday(s.datetime) > julianday(?)",
    )
    .bind(member_id)
    .bind(now.to_rfc3339_opts(SecondsFormat::Micros, true))
    .fetch_one(pool)
    .await
}

/// Finds a user by id.
///
/// # Errors
///
/// Returns an error when querying fails.
pub async fn find_user_by_id(
    pool: &SqlitePool,
    user_id: Uuid,
) -> Result<Option<UserIdentity>, sqlx::Error> {
    let row = sqlx::query("SELECT id, name FROM users WHERE id = ?")
        .bind(user_id)
        .fetch_optional(pool)
        .await?;

    row.map(|record| {
        Ok(UserIdentity {
            id: record.try_get("id")?,
            name: record.try_get("name")?,
            has_admin_session: false,
        })
    })
    .transpose()
}

/// Finds a user by display name.
/// Used by integration tests.
///
/// # Errors
///
/// Returns an error when querying fails.
pub async fn find_user_by_name(
    pool: &SqlitePool,
    name: &str,
) -> Result<Option<UserIdentity>, sqlx::Error> {
    let row =
        sqlx::query("SELECT id, name FROM users WHERE name = ? COLLATE NOCASE ORDER BY id LIMIT 1")
            .bind(name)
            .fetch_optional(pool)
            .await?;

    row.map(|record| {
        Ok(UserIdentity {
            id: record.try_get("id")?,
            name: record.try_get("name")?,
            has_admin_session: false,
        })
    })
    .transpose()
}

/// Creates a user with the provided display name.
/// Used by integration tests.
///
/// # Errors
///
/// Returns an error when insertion fails.
pub async fn create_user(pool: &SqlitePool, name: &str) -> Result<UserIdentity, sqlx::Error> {
    sqlx::query("INSERT INTO users (id, name) VALUES (?, ?) ON CONFLICT(name) DO NOTHING")
        .bind(Uuid::new_v4())
        .bind(name)
        .execute(pool)
        .await?;

    let row = sqlx::query("SELECT id, name FROM users WHERE name = ?")
        .bind(name)
        .fetch_one(pool)
        .await?;

    Ok(UserIdentity {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        has_admin_session: false,
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use chrono::{TimeZone, Utc};
    use sqlx::Row;

    use super::{create_upcoming_slots, init_pool, seed_preview_roster};

    #[tokio::test]
    async fn member_changes_refuse_an_admin_who_was_deleted() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let member = Uuid::from_u128(2);
        sqlx::query("INSERT INTO users (id, name) VALUES (?, 'Ben')")
            .bind(member)
            .execute(&pool)
            .await
            .unwrap();
        let gone = super::AdminId(Uuid::from_u128(1));
        let now = Utc::now();
        let forbidden = |result: Result<(), crate::error::AppError>| {
            matches!(
                result,
                Err(crate::error::AppError::Forbidden(
                    crate::error::Problem::AdminRequired
                ))
            )
        };
        assert!(forbidden(
            super::rename_member(&pool, gone, member, "Ben W", now).await
        ));
        assert!(forbidden(
            super::delete_member(&pool, gone, member, now).await
        ));
        let name: String = sqlx::query_scalar("SELECT name FROM users WHERE id = ?")
            .bind(member)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(name, "Ben");
    }
    use uuid::Uuid;

    fn player(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    #[test]
    fn generation_warnings_survive_the_redirect_query() {
        use super::{GenerationWarning, SkipReason};
        let date = chrono::NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        let venue_of = |id| (id == 4).then(|| "Court, Hall 2".to_owned());
        for reason in [SkipReason::Duplicate, SkipReason::InvalidTime] {
            let warning = GenerationWarning {
                reason,
                schedule_id: 4,
                venue: "Court, Hall 2".into(),
                date,
            };
            // Only typed values travel in the URL.
            assert!(!warning.to_query().contains("Court"));
            let decoded = GenerationWarning::from_query(&warning.to_query(), venue_of).unwrap();
            assert_eq!(
                decoded.message(crate::i18n::Locale::En),
                warning.message(crate::i18n::Locale::En)
            );
        }
        for value in [
            "other,2026-12-10,4",
            "duplicate,not-a-date,4",
            "duplicate,2026-12-10,5",
            "duplicate,2026-12-10,4,Injected text",
            "duplicate,2026-12-10,Court",
        ] {
            assert!(
                GenerationWarning::from_query(value, venue_of).is_none(),
                "{value}"
            );
        }
    }

    #[tokio::test]
    async fn new_database_has_the_recurring_schedules_and_release_time() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let schedules: Vec<(i64, String, String, i64, i64, i64, bool)> = sqlx::query_as(
            "SELECT weekday, time_local, venue, duration_minutes, max_players, max_waitlist, is_active
             FROM slot_schedules ORDER BY weekday",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        // Monday 20:00-22:00, Tuesday 20:00-21:45 and Thursday 20:00-22:00.
        assert_eq!(
            schedules,
            vec![
                (1, "20:00".into(), "Ceci 2".into(), 120, 15, 5, true),
                (2, "20:00".into(), "Ceci".into(), 105, 15, 5, true),
                (4, "20:00".into(), "Diesterweg".into(), 120, 15, 5, true),
            ]
        );
        let map_urls: Vec<(i64, String)> =
            sqlx::query_as("SELECT weekday, map_url FROM slot_schedules ORDER BY weekday")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(
            map_urls,
            vec![
                (1, "https://maps.app.goo.gl/zeZXyWr8bHDot9Qg6".into()),
                (
                    2,
                    "https://www.google.com/maps/search/?api=1&query=Ceciliengymnasium+Halle+1%2C+Niederm%C3%BChlenkamp+5%2C+33604+Bielefeld".into()
                ),
                (
                    4,
                    "https://www.google.com/maps/search/?api=1&query=Diesterwegschule%2C+Rohrteichstra%C3%9Fe+73%2C+33602+Bielefeld".into()
                ),
            ]
        );
        let release: (String, i64) =
            sqlx::query_as("SELECT sunday_release_time, revision FROM schedule_settings")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(release, ("19:00".into(), 0));

        // Generated games take the venue, the local time and the length of their schedule.
        let now = Utc.with_ymd_and_hms(2030, 1, 6, 18, 30, 0).unwrap();
        assert!(create_upcoming_slots(&pool, now).await.unwrap() > 0);
        let games: Vec<(String, String, String, i64)> = sqlx::query_as(
            "SELECT occurrence_date, datetime, venue, duration_minutes FROM slots
             WHERE occurrence_date BETWEEN '2030-01-07' AND '2030-01-13' ORDER BY occurrence_date",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            games,
            vec![
                (
                    "2030-01-07".into(),
                    "2030-01-07T19:00:00Z".into(),
                    "Ceci 2".into(),
                    120
                ),
                (
                    "2030-01-08".into(),
                    "2030-01-08T19:00:00Z".into(),
                    "Ceci".into(),
                    105
                ),
                (
                    "2030-01-10".into(),
                    "2030-01-10T19:00:00Z".into(),
                    "Diesterweg".into(),
                    120
                ),
            ]
        );
    }

    async fn promotion_fixture() -> sqlx::SqlitePool {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        sqlx::raw_sql(
            "INSERT INTO users (id, name) VALUES (x'00000000000000000000000000000001', 'Player'), (x'00000000000000000000000000000002', 'Waiter'), (x'00000000000000000000000000000003', 'Other');
             INSERT INTO slots (id, datetime, venue, max_players, max_waitlist)
                 VALUES (1, '2099-01-01T19:00:00Z', 'Court', 1, 2);
             INSERT INTO bookings (slot_id, user_id, position, is_waitlist)
                 VALUES (1, x'00000000000000000000000000000001', 1, 0), (1, x'00000000000000000000000000000002', 1, 1), (1, x'00000000000000000000000000000003', 2, 1);
             INSERT INTO push_devices (token_hash, user_id, endpoint, p256dh, auth, generation, created_at, updated_at)
                 VALUES (x'01', x'00000000000000000000000000000002', 'https://one.example', 'key', 'auth', 3, 0, 0),
                        (x'02', x'00000000000000000000000000000002', 'https://two.example', 'key', 'auth', 4, 0, 0),
                        (x'03', x'00000000000000000000000000000003', 'https://three.example', 'key', 'auth', 0, 0, 0);
             UPDATE push_devices SET enabled = 0 WHERE token_hash = x'02';",
        )
        .execute(&pool)
        .await
        .unwrap();
        pool
    }

    #[tokio::test]
    async fn accepted_roster_mutations_keep_the_timestamp_from_before_tip_off() {
        let pool = promotion_fixture().await;
        sqlx::query("DELETE FROM bookings WHERE user_id = x'00000000000000000000000000000001'")
            .execute(&pool)
            .await
            .unwrap();
        let start = Utc.with_ymd_and_hms(2099, 1, 1, 19, 0, 0).unwrap();
        let before = start - chrono::Duration::seconds(1);
        let clock = Cell::new(before);
        let result = super::signup_with_clock(&pool, 1, player(1), None, || clock.replace(start))
            .await
            .unwrap();
        assert_eq!(result.0, super::SignupOutcome::AddedPlayer);
        assert_eq!(clock.get(), start);
        let booked_at: String = sqlx::query_scalar(
            "SELECT created_at FROM bookings WHERE user_id = x'00000000000000000000000000000001'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(booked_at, "2099-01-01T18:59:59.000000Z");

        clock.set(before);
        let result = super::cancel_booking(
            &pool,
            1,
            player(1),
            None,
            super::Actor::Member(player(1)),
            || clock.replace(start),
        )
        .await
        .unwrap();
        assert_eq!(result, super::CancelOutcome::Cancelled);
        assert_eq!(clock.get(), start);
        let times: Vec<String> =
            sqlx::query_scalar("SELECT occurred_at FROM activity_log ORDER BY id")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(times, [booked_at.as_str(); 3]);
        crate::themes::process_started_games(&pool, start)
            .await
            .unwrap();
        let user: Uuid = sqlx::query_scalar("SELECT user_id FROM theme_progress")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(user, player(2));
    }

    #[tokio::test]
    async fn admin_self_removal_on_game_day_is_not_a_member_cancellation() {
        // The game starts at 20:00 Berlin time. The actions happen at 12:00 on the
        // same Berlin day, far from midnight, with a fixed clock.
        let start = Utc.with_ymd_and_hms(2099, 7, 1, 18, 0, 0).unwrap();
        let action = Utc.with_ymd_and_hms(2099, 7, 1, 10, 0, 0).unwrap();
        for (actor, keeps_credit) in [
            (super::Actor::Admin(super::AdminId(player(4))), true),
            (super::Actor::Member(player(4)), false),
        ] {
            let pool = init_pool("sqlite::memory:").await.unwrap();
            sqlx::raw_sql(
                "INSERT INTO users (id, name) VALUES (x'00000000000000000000000000000001', 'Alex'), (x'00000000000000000000000000000004', 'Admin');
                 INSERT INTO slots (id, datetime, venue, max_players, max_waitlist)
                     VALUES (1, '2099-07-01T18:00:00Z', 'Court', 3, 3);
                 INSERT INTO bookings (slot_id, user_id, position, is_waitlist, created_at)
                     VALUES (1, x'00000000000000000000000000000001', 1, 0, '2099-06-30T10:00:00Z'), (1, x'00000000000000000000000000000004', 2, 0, '2099-06-30T10:00:00Z');",
            )
            .execute(&pool)
            .await
            .unwrap();
            let result = super::cancel_booking(&pool, 1, player(4), None, actor, || action)
                .await
                .unwrap();
            assert_eq!(result, super::CancelOutcome::Cancelled);
            let result = super::signup_with_clock(&pool, 1, player(4), None, || action)
                .await
                .unwrap();
            assert_eq!(result.0, super::SignupOutcome::AddedPlayer);
            crate::themes::process_started_games(&pool, start + chrono::Duration::seconds(1))
                .await
                .unwrap();
            let progress: Vec<(Uuid, i64)> = sqlx::query_as(
                "SELECT user_id, qualifying_games FROM theme_progress ORDER BY user_id",
            )
            .fetch_all(&pool)
            .await
            .unwrap();
            // An admin removal uses admin.removed. Only a member's own
            // booking.cancelled on game day costs the credit.
            let expected: &[(Uuid, i64)] = if keeps_credit {
                &[(player(1), 1), (player(4), 1)]
            } else {
                &[(player(1), 1)]
            };
            assert_eq!(progress, expected, "{actor:?}");
        }
    }

    #[tokio::test]
    async fn member_promotion_enqueues_only_enabled_promoted_devices() {
        let pool = promotion_fixture().await;
        super::cancel_booking_for_slot(&pool, 1, player(1))
            .await
            .unwrap();
        let jobs: Vec<(i64, i64, Uuid, i64)> =
            sqlx::query_as("SELECT device_id, generation, user_id, booking_id FROM push_jobs")
                .fetch_all(&pool)
                .await
                .unwrap();
        let booking: i64 = sqlx::query_scalar(
            "SELECT id FROM bookings WHERE user_id = x'00000000000000000000000000000002'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(jobs, vec![(1, 3, player(2), booking)]);
        super::cancel_booking_for_slot(&pool, 1, player(1))
            .await
            .unwrap();
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM push_jobs")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn admin_removal_enqueues_a_promotion_job() {
        let pool = promotion_fixture().await;
        super::cancel_booking_checked(&pool, super::AdminId(player(3)), 1, player(1), None)
            .await
            .unwrap();
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM push_jobs")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn waitlist_cancellation_does_not_enqueue_a_job() {
        let pool = promotion_fixture().await;
        super::cancel_booking_for_slot(&pool, 1, player(2))
            .await
            .unwrap();
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM push_jobs")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn promotion_jobs_expire_at_game_start_and_cover_each_enabled_device() {
        let pool = promotion_fixture().await;
        let now = crate::clock::now().timestamp();
        let starts = now + 300;
        sqlx::query("UPDATE slots SET datetime = ? WHERE id = 1")
            .bind(
                chrono::DateTime::from_timestamp(starts, 0)
                    .unwrap()
                    .to_rfc3339(),
            )
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE push_devices SET enabled = 1 WHERE id = 2")
            .execute(&pool)
            .await
            .unwrap();
        super::cancel_booking_for_slot(&pool, 1, player(1))
            .await
            .unwrap();
        let jobs: Vec<(i64, i64)> =
            sqlx::query_as("SELECT device_id, expires_at FROM push_jobs ORDER BY device_id")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(jobs, vec![(1, starts), (2, starts)]);
    }

    #[tokio::test]
    async fn job_failure_rolls_back_cancellation_promotion_and_activity() {
        let pool = promotion_fixture().await;
        sqlx::raw_sql(
            "CREATE TRIGGER fail_push BEFORE INSERT ON push_jobs
             BEGIN SELECT RAISE(ABORT, 'test failure'); END;",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert!(
            super::cancel_booking_for_slot(&pool, 1, player(1))
                .await
                .is_err()
        );
        let bookings: Vec<(Uuid, i64)> =
            sqlx::query_as("SELECT user_id, is_waitlist FROM bookings ORDER BY user_id")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(
            bookings,
            vec![(player(1), 0), (player(2), 1), (player(3), 1)]
        );
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM activity_log")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn memory_database_connection_does_not_expire() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        assert_eq!(pool.options().get_max_connections(), 1);
        assert_eq!(pool.options().get_idle_timeout(), None);
        assert_eq!(pool.options().get_max_lifetime(), None);
        create_upcoming_slots(&pool, Utc::now()).await.unwrap();
    }

    #[tokio::test]
    async fn new_database_has_no_players_or_bookings() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        // The migration creates no members, games or bookings.
        for table in ["users", "slots", "bookings"] {
            let count: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(count, 0, "{table}");
        }
        // Generation adds games, but no members or bookings.
        create_upcoming_slots(&pool, Utc::now()).await.unwrap();
        for table in ["users", "bookings"] {
            let count: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(count, 0);
        }
    }

    #[tokio::test]
    async fn preview_has_a_full_game_with_two_waiting() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        create_upcoming_slots(&pool, chrono::Utc::now())
            .await
            .unwrap();
        seed_preview_roster(&pool).await.unwrap();
        let row: (i64, i64) = sqlx::query_as(
            "SELECT SUM(b.is_waitlist = 0), SUM(b.is_waitlist = 1) FROM bookings b JOIN slots s ON s.id = b.slot_id WHERE s.schedule_id IS NOT NULL GROUP BY s.id HAVING SUM(b.is_waitlist = 0) = 15 AND SUM(b.is_waitlist = 1) = 2",
        )
        .fetch_one(&pool).await.unwrap();
        assert_eq!(row, (15, 2));
    }

    #[tokio::test]
    async fn preview_fills_the_farthest_upcoming_game() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        create_upcoming_slots(&pool, Utc::now()).await.unwrap();
        let future = (Utc::now() + chrono::Duration::days(365)).to_rfc3339();
        let slot_id: i64 = sqlx::query_scalar(
            "INSERT INTO slots (datetime, venue) VALUES (?, 'Future court') RETURNING id",
        )
        .bind(future)
        .fetch_one(&pool)
        .await
        .unwrap();
        seed_preview_roster(&pool).await.unwrap();
        let counts: (i64, i64) = sqlx::query_as(
            "SELECT SUM(is_waitlist = 0), SUM(is_waitlist = 1) FROM bookings WHERE slot_id = ?",
        )
        .bind(slot_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(counts, (15, 2));
        let other_counts: Vec<i64> = sqlx::query_scalar(
            "SELECT count(b.id) FROM slots s LEFT JOIN bookings b ON b.slot_id = s.id
             WHERE s.id != ? AND julianday(s.datetime) > julianday(?) GROUP BY s.id",
        )
        .bind(slot_id)
        .bind(Utc::now().to_rfc3339())
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_ne!(other_counts, [] as [i64; 0]);
        assert!(other_counts.iter().all(|count| (3..=7).contains(count)));
    }

    #[tokio::test]
    async fn new_file_database_uses_default_rollback_journal() {
        let dir = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}", dir.path().join("bookings.db").display());
        let pool = init_pool(&url).await.unwrap();
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(mode, "delete");
    }

    #[tokio::test]
    async fn memory_database_keeps_memory_journal() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(mode, "memory");
    }

    #[tokio::test]
    async fn file_preview_refills_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}", dir.path().join("preview.db").display());
        let pool = init_pool(&url).await.unwrap();
        create_upcoming_slots(&pool, Utc::now()).await.unwrap();
        seed_preview_roster(&pool).await.unwrap();
        pool.close().await;

        let pool = init_pool(&url).await.unwrap();
        seed_preview_roster(&pool).await.unwrap();
        let counts: (i64, i64) =
            sqlx::query_as("SELECT (SELECT count(*) FROM users), (SELECT count(*) FROM bookings)")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(counts.0, 17);
        assert!(counts.1 >= 17);
        sqlx::query("DELETE FROM bookings")
            .execute(&pool)
            .await
            .unwrap();
        seed_preview_roster(&pool).await.unwrap();
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM bookings")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(count >= 17);
    }

    #[tokio::test]
    async fn preview_preserves_existing_players_and_bookings() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        create_upcoming_slots(&pool, Utc::now()).await.unwrap();
        sqlx::query("INSERT INTO users (id,name) VALUES (x'00000000000000000000000000000001', 'Existing player')")
            .execute(&pool)
            .await
            .unwrap();
        let slot_id: i64 = sqlx::query_scalar(
            "SELECT id FROM slots WHERE julianday(datetime) > julianday(?) ORDER BY julianday(datetime) DESC, id DESC LIMIT 1",
        )
        .bind(Utc::now().to_rfc3339())
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO bookings (slot_id, user_id, position, is_waitlist) VALUES (?, (SELECT id FROM users WHERE name = 'Existing player'), 1, 0)")
            .bind(slot_id)
            .execute(&pool)
            .await
            .unwrap();
        seed_preview_roster(&pool).await.unwrap();
        let counts: (i64, i64) = sqlx::query_as(
            "SELECT SUM(is_waitlist = 0), SUM(is_waitlist = 1) FROM bookings WHERE slot_id = ?",
        )
        .bind(slot_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(counts, (15, 2));
        let existing: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM bookings b JOIN users u ON u.id = b.user_id
             WHERE b.slot_id = ? AND u.name = 'Existing player' AND b.position = 1 AND b.is_waitlist = 0",
        )
        .bind(slot_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(existing, 1);
    }

    #[tokio::test]
    async fn insert_and_query_users_slots_and_bookings() {
        let pool = init_pool("sqlite::memory:")
            .await
            .expect("in-memory db should initialize");

        sqlx::query("INSERT INTO users (id, name) VALUES (x'00000000000000000000000000000001', ?)")
            .bind("Zed")
            .execute(&pool)
            .await
            .expect("user insert should succeed");

        sqlx::query(
            "INSERT INTO slots (datetime, venue, max_players, max_waitlist) VALUES (?, ?, ?, ?)",
        )
        .bind("2026-03-20T20:00:00Z")
        .bind("Court D")
        .bind(15_i64)
        .bind(5_i64)
        .execute(&pool)
        .await
        .expect("slot insert should succeed");

        let user_id: Uuid = sqlx::query("SELECT id FROM users WHERE name = ?")
            .bind("Zed")
            .fetch_one(&pool)
            .await
            .expect("inserted user should exist")
            .get("id");

        let slot_id: i64 = sqlx::query("SELECT id FROM slots WHERE venue = ?")
            .bind("Court D")
            .fetch_one(&pool)
            .await
            .expect("inserted slot should exist")
            .get("id");

        sqlx::query(
            "INSERT INTO bookings (slot_id, user_id, position, is_waitlist) VALUES (?, ?, ?, ?)",
        )
        .bind(slot_id)
        .bind(user_id)
        .bind(1_i64)
        .bind(0_i64)
        .execute(&pool)
        .await
        .expect("booking insert should succeed");

        let booking_count: i64 =
            sqlx::query("SELECT COUNT(*) as count FROM bookings WHERE slot_id = ?")
                .bind(slot_id)
                .fetch_one(&pool)
                .await
                .expect("booking count query should succeed")
                .get("count");

        assert_eq!(booking_count, 1);
    }

    #[tokio::test]
    async fn create_upcoming_slots_is_idempotent() {
        let pool = init_pool("sqlite::memory:")
            .await
            .expect("in-memory db should initialize");
        let now = Utc
            .with_ymd_and_hms(2030, 1, 1, 0, 0, 0)
            .single()
            .expect("valid test date");

        let first_created = create_upcoming_slots(&pool, now)
            .await
            .expect("first generation should succeed");
        assert!(first_created > 0);

        let second_created = create_upcoming_slots(&pool, now)
            .await
            .expect("second generation should succeed");
        assert_eq!(second_created, 0);
    }

    #[tokio::test]
    async fn generation_keeps_local_time_across_both_dst_changes() {
        for (now, before, after) in [
            (
                "2030-03-24T18:00:00Z",
                "2030-03-25T19:00:00Z",
                "2030-04-01T18:00:00Z",
            ),
            (
                "2030-10-20T17:00:00Z",
                "2030-10-21T18:00:00Z",
                "2030-10-28T19:00:00Z",
            ),
        ] {
            let pool = init_pool("sqlite::memory:").await.unwrap();
            let now = chrono::DateTime::parse_from_rfc3339(now)
                .unwrap()
                .with_timezone(&Utc);
            create_upcoming_slots(&pool, now).await.unwrap();
            let dates: Vec<String> =
                sqlx::query_scalar("SELECT datetime FROM slots WHERE venue = 'Ceci 2'")
                    .fetch_all(&pool)
                    .await
                    .unwrap();
            assert!(dates.contains(&before.to_string()), "{dates:?}");
            assert!(dates.contains(&after.to_string()), "{dates:?}");
        }
    }

    #[tokio::test]
    async fn renewal_extends_window_and_preserves_legacy_booked_slots() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        sqlx::query(
            "INSERT INTO users (id, name) VALUES (x'00000000000000000000000000000001', 'Alex')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO slots (datetime, venue) VALUES ('2030-03-25T20:00:00Z', 'Ceci 2')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO bookings (slot_id, user_id, position) SELECT id, x'00000000000000000000000000000001', 1 FROM slots WHERE datetime = '2030-03-25T20:00:00Z'")
            .execute(&pool).await.unwrap();
        let now = Utc.with_ymd_and_hms(2030, 3, 25, 12, 0, 0).unwrap();
        create_upcoming_slots(&pool, now).await.unwrap();
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM slots WHERE venue = 'Ceci 2' AND date(datetime) = '2030-03-25'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 1);
        let bookings: i64 = sqlx::query_scalar("SELECT count(*) FROM bookings b JOIN slots s ON b.slot_id = s.id WHERE s.datetime = '2030-03-25T20:00:00Z'")
            .fetch_one(&pool).await.unwrap();
        assert_eq!(bookings, 1);
        assert!(
            create_upcoming_slots(&pool, now + chrono::Days::new(7))
                .await
                .unwrap()
                > 0
        );
        assert_eq!(
            create_upcoming_slots(&pool, now + chrono::Days::new(7))
                .await
                .unwrap(),
            0
        );
        let slots = super::list_slots_at(&pool, now).await.unwrap();
        assert!(slots.iter().all(|slot| slot.starts_at.unwrap() > now));
    }

    #[tokio::test]
    async fn generation_uses_berlin_date_at_utc_midnight_boundary() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let now = Utc.with_ymd_and_hms(2030, 4, 4, 22, 30, 0).unwrap();
        create_upcoming_slots(&pool, now).await.unwrap();
        let last: String =
            sqlx::query_scalar("SELECT max(datetime) FROM slots WHERE datetime LIKE '2030%'")
                .fetch_one(&pool)
                .await
                .unwrap();
        // The latest released week ends Sunday 14 April.
        assert_eq!(last, "2030-04-11T18:00:00Z");
        assert_eq!(create_upcoming_slots(&pool, now).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn generation_does_not_create_slots_that_have_already_started_today() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let now = Utc.with_ymd_and_hms(2030, 3, 25, 19, 30, 0).unwrap();
        create_upcoming_slots(&pool, now).await.unwrap();
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM slots WHERE date(datetime) = '2030-03-25'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(count, 0);
    }
}
