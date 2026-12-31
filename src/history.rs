//! Public cancellation history for one game, read from the activity log.
//!
//! The game card shows who left the player list of that game. The list reports
//! a name and a time. It adds no score, no ranking, and no late marker.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use chrono_tz::{Europe::Berlin, Tz};
use sqlx::{Row, SqlitePool};

use crate::models::Slot;

/// A member who left the player list of a game and has no booking for it now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Departure {
    /// The member's current name. A rename shows the new name.
    pub name: String,
    /// When the member left the player list.
    pub occurred_at: DateTime<Utc>,
    /// True when an admin removed the member instead of the member cancelling.
    pub by_admin: bool,
}

impl Departure {
    /// Returns the time of the departure in Berlin time.
    pub(crate) fn local_time(&self) -> DateTime<Tz> {
        self.occurred_at.with_timezone(&Berlin)
    }
}

/// Reads the departures of several games in one query.
///
/// `slot_ids` is bound as a JSON array, so the statement text stays the same for
/// one game and for a page of games. See the README query `public-cancellations`.
///
/// # Errors
///
/// Returns an error when the query fails or a row does not decode.
async fn departures_for_slots(
    pool: &SqlitePool,
    slot_ids: &[i64],
) -> Result<HashMap<i64, Vec<Departure>>, sqlx::Error> {
    let ids =
        serde_json::to_string(slot_ids).map_err(|error| sqlx::Error::Encode(Box::new(error)))?;
    let rows = sqlx::query(DEPARTURES_QUERY)
        .bind(ids)
        .fetch_all(pool)
        .await?;
    let mut departures: HashMap<i64, Vec<Departure>> = HashMap::new();
    for row in rows {
        let occurred_at = DateTime::parse_from_rfc3339(&row.try_get::<String, _>("occurred_at")?)
            .map_err(|error| sqlx::Error::Decode(Box::new(error)))?
            .with_timezone(&Utc);
        departures
            .entry(row.try_get("slot_id")?)
            .or_default()
            .push(Departure {
                name: row.try_get("name")?,
                occurred_at,
                by_admin: row.try_get("by_admin")?,
            });
    }
    Ok(departures)
}

/// Fills [`Slot::departures`] for every game in `slots`.
///
/// # Errors
///
/// Returns an error when the departure query fails.
pub(crate) async fn attach_departures(
    pool: &SqlitePool,
    slots: &mut [Slot],
) -> Result<(), sqlx::Error> {
    if slots.is_empty() {
        return Ok(());
    }
    let ids: Vec<i64> = slots.iter().map(|slot| slot.id).collect();
    let mut departures = departures_for_slots(pool, &ids).await?;
    for slot in slots {
        slot.departures = departures.remove(&slot.id).unwrap_or_default();
    }
    Ok(())
}

/// Who left the player list of a game, newest first, one row per member.
///
/// `json_each` expands the bound JSON array of game IDs, so one statement serves
/// one game and a whole page. The unary `+` on `kind` keeps the planner on
/// `activity_log_slot_time`, so the cost follows the number of games on the
/// page and not the size of the log. SQLite takes the bare columns of a `max()`
/// group from the row that holds the maximum, so each member shows their last
/// departure. The README documents the same text. The test
/// `documented_query_matches_the_shipped_query` compares them.
const DEPARTURES_QUERY: &str = r"
SELECT a.slot_id AS slot_id,
       u.name AS name,
       a.occurred_at AS occurred_at,
       a.actor_user_id IS NOT a.subject_user_id AS by_admin,
       max(a.id) AS last_id
FROM activity_log a
JOIN users u ON u.id = a.subject_user_id
WHERE a.slot_id IN (SELECT value FROM json_each(?))
  AND +a.kind IN ('booking.cancelled', 'admin.removed')
  AND json_extract(a.details, '$.list') = 'players'
  AND json_extract(a.details, '$.reason') IS NULL
  AND NOT EXISTS (
      SELECT 1 FROM bookings b
      WHERE b.slot_id = a.slot_id AND b.user_id = a.subject_user_id
  )
  AND NOT EXISTS (
      SELECT 1 FROM activity_log cleared
      WHERE cleared.slot_id = a.slot_id
        AND cleared.subject_user_id = a.subject_user_id
        AND cleared.id > a.id
        AND cleared.kind = 'admin.removed'
        AND json_extract(cleared.details, '$.reason') IS NOT NULL
  )
GROUP BY a.slot_id, a.subject_user_id
ORDER BY a.slot_id, last_id DESC
";

#[cfg(test)]
mod tests;
