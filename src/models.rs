use chrono::{DateTime, Datelike, NaiveDate, Utc};
use chrono_tz::{Europe::Berlin, Tz};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct Slot {
    pub id: i64,
    pub revision: i64,
    pub is_override: bool,
    /// Raw stored start time. Shown as is when it does not parse.
    pub datetime: String,
    /// Parsed start time. `None` when `datetime` is not valid RFC 3339.
    pub starts_at: Option<DateTime<Utc>>,
    pub venue: String,
    pub map_url: String,
    pub max_players: usize,
    pub max_waitlist: usize,
    /// Length of the game in minutes. See [`DURATION_MINUTES`].
    pub duration_minutes: i64,
    pub players: Vec<RosterEntry>,
    pub waitlist: Vec<RosterEntry>,
}

/// A member on the player list or the waitlist of a game.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RosterEntry {
    pub user_id: Uuid,
    pub name: String,
}

impl RosterEntry {
    /// Returns true when this entry belongs to `user_id`.
    pub fn is_user(&self, user_id: &Option<Uuid>) -> bool {
        *user_id == Some(self.user_id)
    }
}

/// The allowed game length in minutes. New schedules default to 120.
pub const DURATION_MINUTES: std::ops::RangeInclusive<i64> = 15..=600;

fn contains_user(entries: &[RosterEntry], user_id: Uuid) -> bool {
    entries.iter().any(|entry| entry.user_id == user_id)
}

#[derive(Clone, Debug)]
pub struct SlotWeek {
    pub monday: Option<NaiveDate>,
    pub key: String,
    pub slots: Vec<Slot>,
}

pub fn group_slots(slots: Vec<Slot>) -> Vec<SlotWeek> {
    let mut weeks: Vec<SlotWeek> = Vec::new();
    for slot in slots {
        let key = slot.week_key();
        if weeks.last().is_none_or(|week| week.key != key) {
            weeks.push(SlotWeek {
                monday: slot.week_start(),
                key,
                slots: Vec::new(),
            });
        }
        if let Some(week) = weeks.last_mut() {
            week.slots.push(slot);
        }
    }
    weeks
}

/// The booking state of one game, as seen by one member.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BookingStatus {
    /// The member is on the waitlist at this 1-based position.
    Waiting(usize),
    Confirmed,
    Started,
    /// The player list has free spots.
    Open {
        spots_left: usize,
    },
    /// The player list is full, but the waitlist has room.
    WaitlistOpen {
        waiting: usize,
        max_waitlist: usize,
    },
    /// The player list and the waitlist are full.
    Full,
}

impl Slot {
    pub fn edit_date(&self) -> String {
        self.local_start()
            .map_or_else(String::new, |value| value.format("%Y-%m-%d").to_string())
    }

    pub fn edit_time(&self) -> String {
        self.local_start()
            .map_or_else(String::new, |value| value.format("%H:%M").to_string())
    }
    pub fn has_user(&self, user_id: &Uuid) -> bool {
        contains_user(&self.players, *user_id) || contains_user(&self.waitlist, *user_id)
    }

    pub fn user_is_signed_up(&self, current_user_id: &Option<Uuid>) -> bool {
        current_user_id.is_some_and(|user_id| self.has_user(&user_id))
    }

    pub fn user_is_waitlisted(&self, current_user_id: &Option<Uuid>) -> bool {
        current_user_id.is_some_and(|user_id| contains_user(&self.waitlist, user_id))
    }

    pub fn can_accept_signup(&self) -> bool {
        !self.has_started()
            && (self.players.len() < self.max_players || self.waitlist.len() < self.max_waitlist)
    }

    pub fn can_promote_from_waitlist(&self) -> bool {
        self.players.len() < self.max_players
    }

    /// Returns the user IDs on the player list, in roster order.
    pub fn player_ids(&self) -> Vec<Uuid> {
        self.players.iter().map(|entry| entry.user_id).collect()
    }

    /// Returns the user IDs on the waitlist, in waitlist order.
    pub fn waitlist_ids(&self) -> Vec<Uuid> {
        self.waitlist.iter().map(|entry| entry.user_id).collect()
    }

    pub fn has_started(&self) -> bool {
        self.starts_at
            .is_none_or(|time| time <= crate::clock::now())
    }

    pub(crate) fn booking_status(&self, user_id: Option<Uuid>) -> BookingStatus {
        if let Some(position) =
            user_id.and_then(|id| self.waitlist.iter().position(|entry| entry.user_id == id))
        {
            return BookingStatus::Waiting(position + 1);
        }
        if user_id.is_some_and(|id| contains_user(&self.players, id)) {
            return BookingStatus::Confirmed;
        }
        if self.has_started() {
            BookingStatus::Started
        } else if self.players.len() < self.max_players {
            BookingStatus::Open {
                spots_left: self.max_players - self.players.len(),
            }
        } else if self.waitlist.len() < self.max_waitlist {
            BookingStatus::WaitlistOpen {
                waiting: self.waitlist.len(),
                max_waitlist: self.max_waitlist,
            }
        } else {
            BookingStatus::Full
        }
    }

    /// Returns the CSS name of the status style: `booked`, `open`, `full` or `started`.
    pub fn status_kind(&self, user_id: Option<Uuid>) -> &'static str {
        match self.booking_status(user_id) {
            BookingStatus::Waiting(_) | BookingStatus::Confirmed => "booked",
            BookingStatus::Open { .. } => "open",
            BookingStatus::WaitlistOpen { .. } | BookingStatus::Full => "full",
            BookingStatus::Started => "started",
        }
    }

    /// Returns true when the player list has no free spot.
    pub fn players_full(&self) -> bool {
        self.players.len() >= self.max_players
    }

    /// Returns the filled share of the player list in percent, from 0 to 100.
    pub fn player_fill_percent(&self) -> usize {
        if self.max_players == 0 {
            return 100;
        }
        (self.players.len() * 100 / self.max_players).min(100)
    }

    pub fn week_key(&self) -> String {
        self.local_start()
            .map_or_else(String::new, |time| time.format("%G-W%V").to_string())
    }

    fn week_start(&self) -> Option<NaiveDate> {
        let time = self.local_start()?;
        time.date_naive()
            .checked_sub_days(chrono::Days::new(u64::from(
                time.weekday().num_days_from_monday(),
            )))
    }

    /// Returns the start time in Berlin time.
    pub(crate) fn local_start(&self) -> Option<DateTime<Tz>> {
        self.starts_at.map(|time| time.with_timezone(&Berlin))
    }

    /// Returns the end time in Berlin time.
    pub(crate) fn local_end(&self) -> Option<DateTime<Tz>> {
        self.local_start()?
            .checked_add_signed(chrono::TimeDelta::try_minutes(self.duration_minutes)?)
    }
}

/// A member as selected by the `user_id` cookie.
///
/// `has_admin_session` is true only when the request also carries a valid
/// admin session for this member. The `users.is_admin` column is unused and
/// does not grant access.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UserIdentity {
    pub id: Uuid,
    pub name: String,
    pub has_admin_session: bool,
}

#[cfg(test)]
mod tests {
    use super::{BookingStatus, RosterEntry, Slot, group_slots};
    use crate::i18n::Locale;

    fn slot(datetime: &str) -> Slot {
        Slot {
            id: 1,
            revision: 0,
            is_override: false,
            datetime: datetime.into(),
            starts_at: chrono::DateTime::parse_from_rfc3339(datetime)
                .ok()
                .map(|time| time.with_timezone(&chrono::Utc)),
            venue: "Court".into(),
            map_url: String::new(),
            max_players: 1,
            max_waitlist: 1,
            duration_minutes: 120,
            players: vec![RosterEntry {
                user_id: uuid::Uuid::from_u128(1),
                name: "Alex".into(),
            }],
            waitlist: vec![RosterEntry {
                user_id: uuid::Uuid::from_u128(2),
                name: "Ben".into(),
            }],
        }
    }

    #[test]
    fn status_and_capacity_use_the_slot_limits() {
        let mut slot = slot("2099-01-05T19:00:00Z");
        assert_eq!(
            slot.booking_status(Some(uuid::Uuid::from_u128(1))),
            BookingStatus::Confirmed
        );
        assert_eq!(
            slot.booking_status(Some(uuid::Uuid::from_u128(2))),
            BookingStatus::Waiting(1)
        );
        assert_eq!(
            slot.booking_status(Some(uuid::Uuid::from_u128(3))),
            BookingStatus::Full
        );
        assert!(!slot.can_accept_signup());
        assert!(!slot.can_promote_from_waitlist());
        slot.max_players = 2;
        assert!(slot.can_accept_signup());
        assert!(slot.can_promote_from_waitlist());
        assert_eq!(
            slot.booking_status(Some(uuid::Uuid::from_u128(3))),
            BookingStatus::Open { spots_left: 1 }
        );
    }

    #[test]
    fn dates_use_local_time_and_iso_week_year() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-02T12:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let local = |value| slot(value).local_start().unwrap();
        assert_eq!(
            Locale::De.relative_time(local("2030-03-25T19:00:00Z"), None, now),
            "Mo., 25.03.2030 · 20:00"
        );
        assert_eq!(
            Locale::De.relative_time(local("2030-04-01T18:00:00Z"), None, now),
            "Mo., 01.04.2030 · 20:00"
        );
        let weeks = group_slots(vec![
            slot("2029-12-30T19:00:00Z"),
            slot("2029-12-31T19:00:00Z"),
            slot("2030-01-01T19:00:00Z"),
        ]);
        assert_eq!(weeks.len(), 2);
        assert_eq!(weeks[1].key, "2030-W01");
        assert_eq!(weeks[1].slots.len(), 2);
    }

    #[test]
    fn past_or_invalid_times_cannot_accept_bookings() {
        assert!(!slot("2000-01-01T20:00:00Z").can_accept_signup());
        assert!(slot("not a date").has_started());
    }
}
