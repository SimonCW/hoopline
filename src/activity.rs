//! Transactional booking history with stable fields and versioned JSON details.

use chrono::{DateTime, SecondsFormat, Utc};
use chrono_tz::Europe::Berlin;
use serde::{Deserialize, Serialize};
use sqlx::{Row, Sqlite, Transaction};
use uuid::Uuid;

/// The kind of a logged action.
///
/// Theme awards and late-cancellation queries read only `booking.*` kinds.
/// Admin actions use their own `admin.*` kinds so that they never count as
/// member cancellations or late promotions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ActivityKind {
    SignedUp,
    Cancelled,
    Promoted,
    AdminAdded,
    AdminRemoved,
    AdminMoved,
    AdminAutoPromoted,
    AdminGameEdited,
    AdminMemberRenamed,
    AdminMemberDeleted,
}

impl ActivityKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::SignedUp => "booking.signed_up",
            Self::Cancelled => "booking.cancelled",
            Self::Promoted => "booking.promoted",
            Self::AdminAdded => "admin.added",
            Self::AdminRemoved => "admin.removed",
            Self::AdminMoved => "admin.moved",
            Self::AdminAutoPromoted => "admin.auto_promoted",
            Self::AdminGameEdited => "admin.game_edited",
            Self::AdminMemberRenamed => "admin.member_renamed",
            Self::AdminMemberDeleted => "admin.member_deleted",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BookingList {
    Players,
    Waitlist,
}

/// Describes the booking at the time of an action.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct BookingDetails {
    pub booking_id: i64,
    pub booked_at: String,
    pub list: BookingList,
    pub position: i64,
    pub caused_by_activity_id: Option<i64>,
    #[serde(flatten)]
    pub extra: ExtraDetails,
}

/// Explains an admin removal that was not a single removal.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RemovalReason {
    /// The admin changed the game time or venue and cleared all bookings.
    GameEditClear,
}

/// Fields that only some kinds record. Absent fields are not written.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct ExtraDetails {
    /// `admin.moved`: the waitlist position before the swap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_position: Option<i64>,
    /// `admin.moved`: the waitlist position after the swap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_position: Option<i64>,
    /// `admin.removed`: set when a game edit cleared all bookings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<RemovalReason>,
}

pub(crate) struct BookingActivity {
    pub kind: ActivityKind,
    pub actor_user_id: Uuid,
    pub subject_user_id: Uuid,
    pub slot_id: i64,
    pub caused_by_activity_id: Option<i64>,
    pub extra: ExtraDetails,
}

impl BookingActivity {
    pub(crate) fn new(
        kind: ActivityKind,
        actor_user_id: Uuid,
        subject_user_id: Uuid,
        slot_id: i64,
    ) -> Self {
        Self {
            kind,
            actor_user_id,
            subject_user_id,
            slot_id,
            caused_by_activity_id: None,
            extra: ExtraDetails::default(),
        }
    }
}

// Call while the booking exists: before a removal or promotion, after an insert or a move.
pub(crate) async fn record_booking_at(
    tx: &mut Transaction<'_, Sqlite>,
    activity: BookingActivity,
    now: DateTime<Utc>,
) -> Result<i64, sqlx::Error> {
    let row = sqlx::query(
        "SELECT b.id, b.created_at, b.is_waitlist, b.position,
                s.datetime, s.venue, actor.name AS actor_name, subject.name AS subject_name
         FROM bookings b
         JOIN slots s ON s.id = b.slot_id
         JOIN users subject ON subject.id = b.user_id
         JOIN users actor ON actor.id = ?
         WHERE b.slot_id = ? AND b.user_id = ?",
    )
    .bind(activity.actor_user_id)
    .bind(activity.slot_id)
    .bind(activity.subject_user_id)
    .fetch_one(&mut **tx)
    .await?;
    let starts_at = DateTime::parse_from_rfc3339(&row.try_get::<String, _>("datetime")?)
        .map_err(|error| sqlx::Error::Decode(Box::new(error)))?;
    let details = BookingDetails {
        booking_id: row.try_get("id")?,
        booked_at: row.try_get("created_at")?,
        list: if row.try_get::<bool, _>("is_waitlist")? {
            BookingList::Waitlist
        } else {
            BookingList::Players
        },
        position: row.try_get("position")?,
        caused_by_activity_id: activity.caused_by_activity_id,
        extra: activity.extra,
    };
    let details =
        serde_json::to_string(&details).map_err(|error| sqlx::Error::Encode(Box::new(error)))?;
    sqlx::query_scalar(
        "INSERT INTO activity_log
         (occurred_at, occurred_local_date, kind, actor_user_id, actor_name, subject_user_id, subject_name,
          slot_id, slot_starts_at, slot_local_date, venue, details)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(now.to_rfc3339_opts(SecondsFormat::Micros, true))
    .bind(now.with_timezone(&Berlin).date_naive().to_string())
    .bind(activity.kind.as_str())
    .bind(activity.actor_user_id)
    .bind(row.try_get::<String, _>("actor_name")?)
    .bind(activity.subject_user_id)
    .bind(row.try_get::<String, _>("subject_name")?)
    .bind(activity.slot_id)
    .bind(
        starts_at
            .with_timezone(&Utc)
            .to_rfc3339_opts(SecondsFormat::Micros, true),
    )
    .bind(starts_at.with_timezone(&Berlin).date_naive().to_string())
    .bind(row.try_get::<String, _>("venue")?)
    .bind(details)
    .fetch_one(&mut **tx)
    .await
}

/// The admin's choice for existing bookings when a game moves.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BookingsChoice {
    Keep,
    Clear,
}

/// Details of an `admin.game_edited` row. Times use UTC with microseconds.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct GameEditDetails {
    pub old_starts_at: String,
    pub new_starts_at: String,
    pub old_venue: String,
    pub new_venue: String,
    pub old_map_url: String,
    pub new_map_url: String,
    /// Game length in minutes. `None` in rows written before games had a length.
    #[serde(default)]
    pub old_duration_minutes: Option<i64>,
    #[serde(default)]
    pub new_duration_minutes: Option<i64>,
    /// `None` when the edit did not need a choice, for example a map-link-only change.
    pub bookings: Option<BookingsChoice>,
}

/// Records one `admin.game_edited` row after the game row has its new values.
///
/// A game edit has no single member subject, so the subject is the admin.
pub(crate) async fn record_game_edit(
    tx: &mut Transaction<'_, Sqlite>,
    admin_user_id: Uuid,
    slot_id: i64,
    new_starts_at: DateTime<Utc>,
    details: &GameEditDetails,
    now: DateTime<Utc>,
) -> Result<i64, sqlx::Error> {
    let json =
        serde_json::to_string(details).map_err(|error| sqlx::Error::Encode(Box::new(error)))?;
    sqlx::query_scalar(
        "INSERT INTO activity_log
         (occurred_at, occurred_local_date, kind, actor_user_id, actor_name, subject_user_id, subject_name,
          slot_id, slot_starts_at, slot_local_date, venue, details)
         SELECT ?, ?, ?, u.id, u.name, u.id, u.name, ?, ?, ?, ?, ?
         FROM users u WHERE u.id = ?
         RETURNING id",
    )
    .bind(now.to_rfc3339_opts(SecondsFormat::Micros, true))
    .bind(now.with_timezone(&Berlin).date_naive().to_string())
    .bind(ActivityKind::AdminGameEdited.as_str())
    .bind(slot_id)
    .bind(new_starts_at.to_rfc3339_opts(SecondsFormat::Micros, true))
    .bind(new_starts_at.with_timezone(&Berlin).date_naive().to_string())
    .bind(&details.new_venue)
    .bind(json)
    .bind(admin_user_id)
    .fetch_one(&mut **tx)
    .await
}

/// Details of an `admin.member_renamed` row.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct MemberRenameDetails {
    pub old_name: String,
    pub new_name: String,
}

/// Details of an `admin.member_deleted` row. The `subject_name` column keeps the name.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct MemberDeleteDetails {
    /// Bookings for games that had not started. Each has its own `admin.removed` row.
    pub upcoming_bookings_removed: usize,
    /// Bookings for games that had started. These have no row of their own.
    pub past_bookings_deleted: usize,
}

/// Records one `admin.member_renamed` row after the member row has its new name.
///
/// The row has no game. Older rows keep the name that the member had then.
///
/// # Errors
///
/// Returns an error when the admin or the member does not exist, or a query fails.
pub(crate) async fn record_member_rename(
    tx: &mut Transaction<'_, Sqlite>,
    admin_user_id: Uuid,
    member_id: Uuid,
    details: &MemberRenameDetails,
    now: DateTime<Utc>,
) -> Result<i64, sqlx::Error> {
    let json =
        serde_json::to_string(details).map_err(|error| sqlx::Error::Encode(Box::new(error)))?;
    record_member_activity(
        tx,
        ActivityKind::AdminMemberRenamed,
        admin_user_id,
        member_id,
        json,
        now,
    )
    .await
}

/// Records one `admin.member_deleted` row. Call it before the member row is deleted.
///
/// The delete sets `subject_user_id` to `NULL`; `subject_name` keeps the name.
///
/// # Errors
///
/// Returns an error when the admin or the member does not exist, or a query fails.
pub(crate) async fn record_member_delete(
    tx: &mut Transaction<'_, Sqlite>,
    admin_user_id: Uuid,
    member_id: Uuid,
    details: &MemberDeleteDetails,
    now: DateTime<Utc>,
) -> Result<i64, sqlx::Error> {
    let json =
        serde_json::to_string(details).map_err(|error| sqlx::Error::Encode(Box::new(error)))?;
    record_member_activity(
        tx,
        ActivityKind::AdminMemberDeleted,
        admin_user_id,
        member_id,
        json,
        now,
    )
    .await
}

/// Records a member-level admin action that has no game.
async fn record_member_activity(
    tx: &mut Transaction<'_, Sqlite>,
    kind: ActivityKind,
    admin_user_id: Uuid,
    member_id: Uuid,
    details: String,
    now: DateTime<Utc>,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO activity_log
         (occurred_at, occurred_local_date, kind, actor_user_id, actor_name, subject_user_id, subject_name, details)
         SELECT ?, ?, ?, actor.id, actor.name, subject.id, subject.name, ?
         FROM users actor JOIN users subject ON subject.id = ?
         WHERE actor.id = ?
         RETURNING id",
    )
    .bind(now.to_rfc3339_opts(SecondsFormat::Micros, true))
    .bind(now.with_timezone(&Berlin).date_naive().to_string())
    .bind(kind.as_str())
    .bind(details)
    .bind(member_id)
    .bind(admin_user_id)
    .fetch_one(&mut **tx)
    .await
}

#[cfg(test)]
mod tests;
