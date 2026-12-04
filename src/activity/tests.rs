use chrono::{DateTime, Utc};
use sqlx::{Row, SqlitePool};

use super::{
    ActivityKind, BookingActivity, BookingDetails, BookingList, BookingsChoice, ExtraDetails,
    GameEditDetails, RemovalReason, record_booking_at,
};
use crate::db::{self, CancelOutcome, SignupOutcome};

async fn fixture() -> SqlitePool {
    let pool = db::init_pool("sqlite::memory:").await.unwrap();
    seed(&pool).await;
    pool
}

async fn seed(pool: &SqlitePool) {
    sqlx::raw_sql(
        "INSERT INTO users (id, name) VALUES (x'00000000000000000000000000000001', 'Alex'), (x'00000000000000000000000000000002', 'Ben'), (x'00000000000000000000000000000003', 'Chris'), (x'00000000000000000000000000000004', 'Admin');
         INSERT INTO slots (id, datetime, venue, max_players, max_waitlist)
         VALUES (1, '2099-07-01T22:30:00Z', 'Court', 1, 1);",
    )
    .execute(pool)
    .await
    .unwrap();
}

/// Asserts that the change failed because of the test trigger, not for another reason.
fn assert_trigger_failure<T: std::fmt::Debug, E: std::fmt::Debug>(result: Result<T, E>) {
    let error = format!(
        "{:?}",
        result.expect_err("the trigger must reject the change")
    );
    assert!(error.contains("test failure"), "{error}");
}

async fn count(pool: &SqlitePool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM activity_log")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn signup_and_cancellation_keep_booking_snapshots() {
    let pool = fixture().await;
    let before = Utc::now();
    assert_eq!(
        db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
            .await
            .unwrap(),
        SignupOutcome::AddedPlayer
    );
    assert_eq!(
        db::cancel_booking_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
            .await
            .unwrap(),
        CancelOutcome::Cancelled
    );
    let rows = sqlx::query("SELECT * FROM activity_log ORDER BY id")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    for (row, kind) in rows.iter().zip(["booking.signed_up", "booking.cancelled"]) {
        assert_eq!(row.get::<String, _>("kind"), kind);
        assert_eq!(row.get::<i64, _>("schema_version"), 1);
        assert_eq!(
            row.get::<uuid::Uuid, _>("actor_user_id"),
            uuid::Uuid::from_u128(1)
        );
        assert_eq!(
            row.get::<uuid::Uuid, _>("subject_user_id"),
            uuid::Uuid::from_u128(1)
        );
        assert_eq!(row.get::<String, _>("actor_name"), "Alex");
        assert_eq!(row.get::<String, _>("subject_name"), "Alex");
        assert_eq!(row.get::<i64, _>("slot_id"), 1);
        assert_eq!(row.get::<String, _>("slot_local_date"), "2099-07-02");
        assert_eq!(
            row.get::<String, _>("slot_starts_at"),
            "2099-07-01T22:30:00.000000Z"
        );
        let time = DateTime::parse_from_rfc3339(&row.get::<String, _>("occurred_at")).unwrap();
        assert!(time >= before && time <= Utc::now());
    }
    let details: Vec<BookingDetails> = rows
        .iter()
        .map(|row| serde_json::from_str(&row.get::<String, _>("details")).unwrap())
        .collect();
    assert_eq!(details[0], details[1]);
    assert_eq!(details[0].list, BookingList::Players);
    assert_eq!(details[0].position, 1);
    assert_ne!(details[0].booked_at, "");
}

#[tokio::test]
async fn cancellation_links_automatic_promotion_to_the_correct_actor() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    assert_eq!(
        db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(2))
            .await
            .unwrap(),
        SignupOutcome::AddedWaitlist
    );
    db::cancel_booking_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    let rows = sqlx::query("SELECT * FROM activity_log ORDER BY id")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(rows.len(), 4);
    let promotion = &rows[3];
    assert_eq!(promotion.get::<String, _>("kind"), "booking.promoted");
    assert_eq!(
        promotion.get::<uuid::Uuid, _>("actor_user_id"),
        uuid::Uuid::from_u128(1)
    );
    assert_eq!(
        promotion.get::<uuid::Uuid, _>("subject_user_id"),
        uuid::Uuid::from_u128(2)
    );
    let details: BookingDetails =
        serde_json::from_str(&promotion.get::<String, _>("details")).unwrap();
    assert_eq!(details.list, BookingList::Waitlist);
    assert_eq!(details.caused_by_activity_id, Some(rows[2].get("id")));
    let slot = db::find_slot(&pool, 1).await.unwrap().unwrap();
    assert_eq!(slot.player_ids(), vec![uuid::Uuid::from_u128(2)]);
}

#[tokio::test]
async fn waitlist_cancellation_is_not_a_player_cancellation() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(2))
        .await
        .unwrap();
    db::cancel_booking_for_slot(&pool, 1, uuid::Uuid::from_u128(2))
        .await
        .unwrap();
    let details: String =
        sqlx::query_scalar("SELECT details FROM activity_log WHERE kind = 'booking.cancelled'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let details: BookingDetails = serde_json::from_str(&details).unwrap();
    assert_eq!(details.list, BookingList::Waitlist);
    assert_eq!(count(&pool).await, 3);
}

#[tokio::test]
async fn rejected_and_repeated_actions_do_not_create_activity() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    assert_eq!(
        db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
            .await
            .unwrap(),
        SignupOutcome::AlreadySignedUp
    );
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(2))
        .await
        .unwrap();
    assert_eq!(
        db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(3))
            .await
            .unwrap(),
        SignupOutcome::Full
    );
    assert_eq!(
        db::signup_for_slot(&pool, 999, uuid::Uuid::from_u128(3))
            .await
            .unwrap(),
        SignupOutcome::SlotNotFound
    );
    assert_eq!(
        db::cancel_booking_for_slot(&pool, 1, uuid::Uuid::from_u128(3))
            .await
            .unwrap(),
        CancelOutcome::NotSignedUp
    );
    assert_eq!(
        db::cancel_booking_for_slot(&pool, 999, uuid::Uuid::from_u128(3))
            .await
            .unwrap(),
        CancelOutcome::SlotNotFound
    );
    sqlx::query("UPDATE slots SET datetime = '2000-01-01T00:00:00Z'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(3))
            .await
            .unwrap(),
        SignupOutcome::Started
    );
    assert_eq!(count(&pool).await, 2);
}

#[tokio::test]
async fn activity_failure_rolls_back_signup_and_cancellation() {
    let pool = fixture().await;
    sqlx::raw_sql(
        "CREATE TRIGGER reject_activity BEFORE INSERT ON activity_log
         BEGIN SELECT RAISE(ABORT, 'test failure'); END;",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_trigger_failure(db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1)).await);
    let slot = db::find_slot(&pool, 1).await.unwrap().unwrap();
    assert_eq!(slot.players.len(), 0);
    assert_eq!(slot.revision, 0);
    sqlx::query("DROP TRIGGER reject_activity")
        .execute(&pool)
        .await
        .unwrap();
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(2))
        .await
        .unwrap();
    // Fail the second event, after the cancellation has already been recorded.
    sqlx::raw_sql(
        "CREATE TRIGGER reject_promotion BEFORE INSERT ON activity_log
         WHEN NEW.kind = 'booking.promoted'
         BEGIN SELECT RAISE(ABORT, 'test failure'); END;",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_trigger_failure(db::cancel_booking_for_slot(&pool, 1, uuid::Uuid::from_u128(1)).await);
    let slot = db::find_slot(&pool, 1).await.unwrap().unwrap();
    assert_eq!(slot.player_ids(), vec![uuid::Uuid::from_u128(1)]);
    assert_eq!(slot.waitlist_ids(), vec![uuid::Uuid::from_u128(2)]);
    assert_eq!(slot.revision, 2);
    assert_eq!(count(&pool).await, 2);
}

#[tokio::test]
async fn history_survives_edits_deletion_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("activity.db").display());
    let pool = db::init_pool(&url).await.unwrap();
    seed(&pool).await;
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    sqlx::raw_sql(
        "UPDATE slots SET datetime = '2099-08-01T10:00:00Z', venue = 'Other court';
         UPDATE users SET name = 'New name' WHERE id = x'00000000000000000000000000000001';
         DELETE FROM bookings;
         DELETE FROM slots;
         DELETE FROM users;",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    let pool = db::init_pool(&url).await.unwrap();
    // Reuse the member and game IDs. Old events must not attach to these records.
    seed(&pool).await;
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    let row = sqlx::query("SELECT * FROM activity_log ORDER BY id LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row.get::<String, _>("subject_name"), "Alex");
    assert_eq!(row.get::<String, _>("venue"), "Court");
    assert_eq!(row.get::<String, _>("slot_local_date"), "2099-07-02");
    assert_eq!(row.get::<Option<uuid::Uuid>, _>("subject_user_id"), None);
    assert_eq!(row.get::<Option<uuid::Uuid>, _>("actor_user_id"), None);
    assert_eq!(row.get::<Option<i64>, _>("slot_id"), None);
    let new_subject: uuid::Uuid =
        sqlx::query_scalar("SELECT subject_user_id FROM activity_log ORDER BY id DESC LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(new_subject, uuid::Uuid::from_u128(1));
}

#[tokio::test]
async fn concurrent_duplicate_signups_create_one_event() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("concurrent.db").display());
    let pool = db::init_pool(&url).await.unwrap();
    seed(&pool).await;
    let (first, second) = tokio::join!(
        db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1)),
        db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1)),
    );
    let outcomes = [first.unwrap(), second.unwrap()];
    assert!(outcomes.contains(&SignupOutcome::AddedPlayer));
    assert!(outcomes.contains(&SignupOutcome::AlreadySignedUp));
    assert_eq!(count(&pool).await, 1);
}

async fn booking_details(pool: &SqlitePool) -> Vec<BookingDetails> {
    let values: Vec<String> = sqlx::query_scalar("SELECT details FROM activity_log ORDER BY id")
        .fetch_all(pool)
        .await
        .unwrap();
    values
        .iter()
        .map(|value| serde_json::from_str(value).unwrap())
        .collect()
}

#[tokio::test]
async fn same_second_rebooking_has_a_new_lifecycle() {
    let pool = fixture().await;
    // Force both real signups into the same stored second, without a timing race.
    sqlx::raw_sql(
        "CREATE TRIGGER fixed_booking_time AFTER INSERT ON bookings
         BEGIN UPDATE bookings SET created_at = '2099-07-01 12:00:00' WHERE id = NEW.id; END;",
    )
    .execute(&pool)
    .await
    .unwrap();
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    db::cancel_booking_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    db::cancel_booking_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    let details = booking_details(&pool).await;
    assert_eq!(details.len(), 4);
    assert_eq!(details[0].booking_id, details[1].booking_id);
    assert_eq!(details[2].booking_id, details[3].booking_id);
    assert_eq!(details[0].booked_at, details[2].booked_at);
    assert_ne!(details[0].booking_id, details[2].booking_id);
}

#[tokio::test]
async fn booking_constraints_hold_and_ids_are_never_reused() {
    let pool = fixture().await;
    let insert = "INSERT INTO bookings (slot_id, user_id, position) VALUES (?, ?, ?) RETURNING id";
    let mut ids = Vec::new();
    for (user, position) in [(1, 1), (2, 2), (3, 3)] {
        let id: i64 = sqlx::query_scalar(insert)
            .bind(1)
            .bind(uuid::Uuid::from_u128(user))
            .bind(position)
            .fetch_one(&pool)
            .await
            .unwrap();
        ids.push(id);
    }
    let violation = |result: Result<i64, sqlx::Error>| {
        result
            .expect_err("the constraint must reject the booking")
            .into_database_error()
            .expect("a database constraint error")
    };
    // A member has at most one booking per game.
    let duplicate = sqlx::query_scalar(insert)
        .bind(1)
        .bind(uuid::Uuid::from_u128(1))
        .bind(4)
        .fetch_one(&pool)
        .await;
    assert!(violation(duplicate).is_unique_violation());
    // A booking needs an existing game and an existing member.
    for (slot, user) in [(999, 4), (1, 999)] {
        let orphan = sqlx::query_scalar(insert)
            .bind(slot)
            .bind(uuid::Uuid::from_u128(user))
            .bind(4)
            .fetch_one(&pool)
            .await;
        assert!(
            violation(orphan).is_foreign_key_violation(),
            "{slot}, {user}"
        );
    }
    // Activity rows refer to booking IDs, so a deleted ID is never used again.
    let old_max = *ids.iter().max().unwrap();
    sqlx::query("DELETE FROM bookings")
        .execute(&pool)
        .await
        .unwrap();
    let new_id: i64 = sqlx::query_scalar(insert)
        .bind(1)
        .bind(uuid::Uuid::from_u128(1))
        .bind(1)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(new_id > old_max);
}

async fn record_cancellation_at(pool: &SqlitePool, occurred_at: &str) {
    let mut tx = pool.begin().await.unwrap();
    record_booking_at(
        &mut tx,
        BookingActivity {
            kind: ActivityKind::Cancelled,
            actor_user_id: uuid::Uuid::from_u128(1),
            subject_user_id: uuid::Uuid::from_u128(1),
            slot_id: 1,
            caused_by_activity_id: None,
            extra: ExtraDetails::default(),
        },
        occurred_at.parse().unwrap(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn snapshots_use_berlin_dates_in_winter_summer_and_dst_transitions() {
    for (instant, local_date) in [
        ("2099-01-01T22:30:00Z", "2099-01-01"),
        ("2099-07-01T22:30:00Z", "2099-07-02"),
        ("2030-03-31T00:30:00Z", "2030-03-31"),
        ("2030-03-31T01:30:00Z", "2030-03-31"),
        ("2030-10-27T00:30:00Z", "2030-10-27"),
        ("2030-10-27T01:30:00Z", "2030-10-27"),
    ] {
        let pool = fixture().await;
        sqlx::query("UPDATE slots SET datetime = ?")
            .bind(instant)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO bookings (slot_id, user_id, position) VALUES (1, x'00000000000000000000000000000001', 1)")
            .execute(&pool)
            .await
            .unwrap();
        record_cancellation_at(&pool, instant).await;
        let dates: (String, String) =
            sqlx::query_as("SELECT occurred_local_date, slot_local_date FROM activity_log")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(dates, (local_date.into(), local_date.into()), "{instant}");
    }
}

/// Returns the SQL block after `<!-- readme-query: {name} -->` in the README.
fn readme_query(name: &str) -> &'static str {
    let readme = include_str!("../../README.md");
    let marker = format!("<!-- readme-query: {name} -->\n```sql\n");
    let (_, rest) = readme
        .split_once(&marker)
        .unwrap_or_else(|| panic!("README has no query marker {name}"));
    rest.split("```").next().unwrap()
}

#[tokio::test]
async fn documented_query_counts_only_game_day_player_cancellations_within_two_hours() {
    // Execute the documented SQL itself so the example cannot drift from this test.
    let query = readme_query("late-cancellations");
    for (game, cancellation, waitlist, expected) in [
        ("2099-07-02T18:00:00Z", "2099-07-02T16:00:00Z", false, 1),
        ("2099-07-02T18:00:00Z", "2099-07-02T15:59:59Z", false, 0),
        ("2099-07-02T18:00:00Z", "2099-07-02T16:00:01Z", false, 1),
        ("2099-07-02T18:00:00Z", "2099-07-02T18:00:00Z", false, 1),
        ("2099-07-02T18:00:00Z", "2099-07-02T18:00:01Z", false, 0),
        ("2099-07-02T18:00:00Z", "2099-07-02T17:00:00Z", true, 0),
        // Within two hours, but before Berlin midnight on the previous day.
        ("2099-07-01T22:30:00Z", "2099-07-01T21:30:00Z", false, 0),
        // Different UTC dates, but both on the same Berlin calendar day.
        ("2099-07-02T00:00:00Z", "2099-07-01T22:30:00Z", false, 1),
        ("2099-01-02T00:00:00Z", "2099-01-01T23:30:00Z", false, 1),
    ] {
        let pool = fixture().await;
        sqlx::query("UPDATE slots SET datetime = ?")
            .bind(game)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO bookings (slot_id, user_id, position, is_waitlist) VALUES (1, x'00000000000000000000000000000001', 1, ?)",
        )
        .bind(waitlist)
        .execute(&pool)
        .await
        .unwrap();
        record_cancellation_at(&pool, cancellation).await;
        let results: Vec<(uuid::Uuid, i64)> = sqlx::query_as(query).fetch_all(&pool).await.unwrap();
        let actual = results.first().map_or(0, |(_, count)| *count);
        assert_eq!(
            actual, expected,
            "{game}, {cancellation}, waitlist={waitlist}"
        );
    }
}

const ADMIN: i64 = 4;
const ADMIN_ID: db::AdminId = db::AdminId(uuid::Uuid::from_u128(4));

/// Returns `(id, kind, actor, actor_name, subject, subject_name, details)` of booking rows in log order.
async fn logged(pool: &SqlitePool) -> Vec<(i64, String, i64, String, i64, String, BookingDetails)> {
    sqlx::query(
        "SELECT id, kind, actor_user_id, actor_name, subject_user_id, subject_name, details
         FROM activity_log WHERE kind != 'admin.game_edited' ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
    .iter()
    .map(|row| {
        (
            row.get("id"),
            row.get("kind"),
            i64::try_from(row.get::<uuid::Uuid, _>("actor_user_id").as_u128()).unwrap(),
            row.get("actor_name"),
            i64::try_from(row.get::<uuid::Uuid, _>("subject_user_id").as_u128()).unwrap(),
            row.get("subject_name"),
            serde_json::from_str(&row.get::<String, _>("details")).unwrap(),
        )
    })
    .collect()
}

async fn member_kinds(pool: &SqlitePool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM activity_log WHERE kind LIKE 'booking.%'")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn admin_add_records_the_admin_and_the_added_member() {
    let pool = fixture().await;
    db::admin_add_member(
        &pool,
        ADMIN_ID,
        1,
        uuid::Uuid::from_u128(1),
        0,
        db::RosterList::Players,
    )
    .await
    .unwrap();
    let rows = logged(&pool).await;
    assert_eq!(rows.len(), 1);
    let (_, kind, actor, actor_name, subject, subject_name, details) = &rows[0];
    assert_eq!(
        (kind.as_str(), *actor, actor_name.as_str()),
        ("admin.added", ADMIN, "Admin")
    );
    assert_eq!((*subject, subject_name.as_str()), (1, "Alex"));
    assert_eq!(details.list, BookingList::Players);
    assert_eq!(details.position, 1);
    assert_eq!(details.caused_by_activity_id, None);
    assert_eq!(details.extra, ExtraDetails::default());
    let json: String = sqlx::query_scalar("SELECT details FROM activity_log")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!json.contains("from_position"), "{json}");
}

#[tokio::test]
async fn admin_removal_records_removal_and_linked_automatic_promotion() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(2))
        .await
        .unwrap();
    assert_eq!(
        db::cancel_booking_checked(&pool, ADMIN_ID, 1, uuid::Uuid::from_u128(1), Some(0))
            .await
            .unwrap(),
        CancelOutcome::Stale
    );
    assert_eq!(count(&pool).await, 2);
    assert_eq!(
        db::cancel_booking_checked(&pool, ADMIN_ID, 1, uuid::Uuid::from_u128(1), Some(2))
            .await
            .unwrap(),
        CancelOutcome::Cancelled
    );
    let rows = logged(&pool).await;
    assert_eq!(rows.len(), 4);
    let (removal_id, kind, actor, actor_name, subject, subject_name, details) = &rows[2];
    assert_eq!(
        (kind.as_str(), *actor, actor_name.as_str()),
        ("admin.removed", ADMIN, "Admin")
    );
    assert_eq!((*subject, subject_name.as_str()), (1, "Alex"));
    // The snapshot is taken before the delete.
    assert_eq!((details.list, details.position), (BookingList::Players, 1));
    assert_eq!(details.booking_id, rows[0].6.booking_id);
    assert_eq!(details.caused_by_activity_id, None);
    let (_, kind, actor, _, subject, subject_name, details) = &rows[3];
    assert_eq!((kind.as_str(), *actor), ("admin.auto_promoted", ADMIN));
    assert_eq!((*subject, subject_name.as_str()), (2, "Ben"));
    // The snapshot is taken before the update.
    assert_eq!((details.list, details.position), (BookingList::Waitlist, 1));
    assert_eq!(details.caused_by_activity_id, Some(*removal_id));
    // Admin actions never use the member kinds that theme awards read.
    assert_eq!(member_kinds(&pool).await, 2);
    let slot = db::find_slot(&pool, 1).await.unwrap().unwrap();
    assert_eq!(slot.player_ids(), vec![uuid::Uuid::from_u128(2)]);
}

#[tokio::test]
async fn admin_waitlist_removal_does_not_promote() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(2))
        .await
        .unwrap();
    db::cancel_booking_checked(&pool, ADMIN_ID, 1, uuid::Uuid::from_u128(2), None)
        .await
        .unwrap();
    let rows = logged(&pool).await;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[2].1, "admin.removed");
    assert_eq!(rows[2].6.list, BookingList::Waitlist);
}

#[tokio::test]
async fn admin_move_records_both_positions_after_the_swap() {
    let pool = fixture().await;
    sqlx::query("UPDATE slots SET max_waitlist = 2")
        .execute(&pool)
        .await
        .unwrap();
    db::admin_add_member(
        &pool,
        ADMIN_ID,
        1,
        uuid::Uuid::from_u128(1),
        0,
        db::RosterList::Waitlist,
    )
    .await
    .unwrap();
    db::admin_add_member(
        &pool,
        ADMIN_ID,
        1,
        uuid::Uuid::from_u128(2),
        1,
        db::RosterList::Waitlist,
    )
    .await
    .unwrap();
    db::admin_move_waiter(
        &pool,
        ADMIN_ID,
        1,
        uuid::Uuid::from_u128(2),
        2,
        db::MoveDirection::Up,
    )
    .await
    .unwrap();
    let rows = logged(&pool).await;
    assert_eq!(rows.len(), 3);
    let (_, kind, actor, _, subject, _, details) = &rows[2];
    assert_eq!((kind.as_str(), *actor, *subject), ("admin.moved", ADMIN, 2));
    assert_eq!((details.list, details.position), (BookingList::Waitlist, 1));
    assert_eq!(
        details.extra,
        ExtraDetails {
            from_position: Some(2),
            to_position: Some(1),
            ..ExtraDetails::default()
        }
    );
    let json: String =
        sqlx::query_scalar("SELECT details FROM activity_log WHERE kind = 'admin.moved'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(json["from_position"], 2);
    assert_eq!(json["to_position"], 1);
    let slot = db::find_slot(&pool, 1).await.unwrap().unwrap();
    assert_eq!(
        slot.waitlist_ids(),
        vec![uuid::Uuid::from_u128(2), uuid::Uuid::from_u128(1)]
    );
}

#[tokio::test]
async fn admin_promotion_records_the_waitlist_snapshot() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(2))
        .await
        .unwrap();
    sqlx::query("UPDATE slots SET max_players = 2")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        db::promote_waitlist_checked(&pool, ADMIN_ID, 1, uuid::Uuid::from_u128(2), Some(2))
            .await
            .unwrap(),
        db::PromoteOutcome::Promoted
    );
    let rows = logged(&pool).await;
    assert_eq!(rows.len(), 3);
    let (_, kind, actor, actor_name, subject, subject_name, details) = &rows[2];
    assert_eq!(
        (kind.as_str(), *actor, actor_name.as_str()),
        ("admin.promoted", ADMIN, "Admin")
    );
    assert_eq!((*subject, subject_name.as_str()), (2, "Ben"));
    assert_eq!((details.list, details.position), (BookingList::Waitlist, 1));
    assert_eq!(details.booking_id, rows[1].6.booking_id);
    assert_eq!(details.caused_by_activity_id, None);
    assert_eq!(member_kinds(&pool).await, 2);
}

#[tokio::test]
async fn rejected_admin_actions_do_not_create_activity() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    assert!(
        db::admin_add_member(
            &pool,
            ADMIN_ID,
            1,
            uuid::Uuid::from_u128(1),
            1,
            db::RosterList::Waitlist
        )
        .await
        .is_err()
    );
    assert!(
        db::admin_add_member(
            &pool,
            ADMIN_ID,
            1,
            uuid::Uuid::from_u128(2),
            1,
            db::RosterList::Players
        )
        .await
        .is_err()
    );
    assert_eq!(
        db::cancel_booking_checked(&pool, ADMIN_ID, 1, uuid::Uuid::from_u128(2), None)
            .await
            .unwrap(),
        CancelOutcome::NotSignedUp
    );
    assert_eq!(
        db::promote_waitlist_checked(&pool, ADMIN_ID, 1, uuid::Uuid::from_u128(1), None)
            .await
            .unwrap(),
        db::PromoteOutcome::PlayerListFull
    );
    assert_eq!(count(&pool).await, 1);
}

async fn roster(pool: &SqlitePool) -> (Vec<i64>, Vec<i64>, i64) {
    let slot = db::find_slot(pool, 1).await.unwrap().unwrap();
    (
        slot.player_ids()
            .iter()
            .map(|id| i64::try_from(id.as_u128()).unwrap())
            .collect(),
        slot.waitlist_ids()
            .iter()
            .map(|id| i64::try_from(id.as_u128()).unwrap())
            .collect(),
        slot.revision,
    )
}

#[tokio::test]
async fn activity_failure_rolls_back_admin_changes() {
    let pool = fixture().await;
    sqlx::raw_sql(
        "UPDATE slots SET max_players = 2, max_waitlist = 3;
         INSERT INTO bookings (slot_id, user_id, position, is_waitlist)
         VALUES (1, x'00000000000000000000000000000001', 1, 0), (1, x'00000000000000000000000000000002', 1, 1), (1, x'00000000000000000000000000000003', 2, 1);
         CREATE TRIGGER reject_admin_activity BEFORE INSERT ON activity_log
         WHEN NEW.kind LIKE 'admin.%'
         BEGIN SELECT RAISE(ABORT, 'test failure'); END;",
    )
    .execute(&pool)
    .await
    .unwrap();
    let before = roster(&pool).await;
    assert_trigger_failure(
        db::admin_add_member(&pool, ADMIN_ID, 1, ADMIN_ID.0, 0, db::RosterList::Players).await,
    );
    assert_trigger_failure(
        db::admin_move_waiter(
            &pool,
            ADMIN_ID,
            1,
            uuid::Uuid::from_u128(3),
            0,
            db::MoveDirection::Up,
        )
        .await,
    );
    assert_trigger_failure(
        db::promote_waitlist_checked(&pool, ADMIN_ID, 1, uuid::Uuid::from_u128(3), Some(0)).await,
    );
    assert_trigger_failure(
        db::cancel_booking_checked(&pool, ADMIN_ID, 1, uuid::Uuid::from_u128(1), Some(0)).await,
    );
    assert_eq!(roster(&pool).await, before);
    assert_eq!(count(&pool).await, 0);

    // Fail only the automatic promotion, after the removal row was written.
    sqlx::raw_sql(
        "DROP TRIGGER reject_admin_activity;
         CREATE TRIGGER reject_auto_promotion BEFORE INSERT ON activity_log
         WHEN NEW.kind = 'admin.auto_promoted'
         BEGIN SELECT RAISE(ABORT, 'test failure'); END;",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_trigger_failure(
        db::cancel_booking_checked(&pool, ADMIN_ID, 1, uuid::Uuid::from_u128(1), Some(0)).await,
    );
    assert_eq!(roster(&pool).await, before);
    assert_eq!(count(&pool).await, 0);
    let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM push_jobs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(jobs, 0);
}

#[tokio::test]
async fn admin_replacement_starts_a_new_lifecycle() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    db::cancel_booking_checked(&pool, ADMIN_ID, 1, uuid::Uuid::from_u128(1), Some(1))
        .await
        .unwrap();
    db::admin_add_member(
        &pool,
        ADMIN_ID,
        1,
        uuid::Uuid::from_u128(1),
        2,
        db::RosterList::Players,
    )
    .await
    .unwrap();
    db::cancel_booking_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    let details = booking_details(&pool).await;
    assert_eq!(details.len(), 4);
    assert_eq!(details[0].booking_id, details[1].booking_id);
    assert_eq!(details[2].booking_id, details[3].booking_id);
    assert_ne!(details[0].booking_id, details[2].booking_id);
}

const PROGRESS: &str = "SELECT user_id, qualifying_games FROM theme_progress ORDER BY user_id";

async fn progress(pool: &SqlitePool) -> Vec<(i64, i64)> {
    sqlx::query_as::<_, (uuid::Uuid, i64)>(PROGRESS)
        .fetch_all(pool)
        .await
        .unwrap()
        .into_iter()
        .map(|(id, count)| (i64::try_from(id.as_u128()).unwrap(), count))
        .collect()
}

/// Players 1 and 4, waiters 2 and 3, all booked an hour before the start.
async fn theme_fixture(starts_at: &str) -> SqlitePool {
    let pool = fixture().await;
    sqlx::raw_sql(&format!(
        "UPDATE slots SET datetime = '{starts_at}', max_players = 3, max_waitlist = 3;
         INSERT INTO bookings (slot_id, user_id, position, is_waitlist, created_at) VALUES
           (1, x'00000000000000000000000000000001', 1, 0, '2000-01-01T00:00:00Z'), (1, x'00000000000000000000000000000004', 2, 0, '2000-01-01T00:00:00Z'),
           (1, x'00000000000000000000000000000002', 1, 1, '2000-01-01T00:00:00Z'), (1, x'00000000000000000000000000000003', 2, 1, '2000-01-01T00:00:00Z');"
    ))
    .execute(&pool)
    .await
    .unwrap();
    pool
}

/// Removes player 1, which promotes waiter 2. Then promotes waiter 3 and adds member 1 again.
async fn admin_edits(pool: &SqlitePool) {
    db::cancel_booking_checked(pool, ADMIN_ID, 1, uuid::Uuid::from_u128(1), None)
        .await
        .unwrap();
    db::promote_waitlist_checked(pool, ADMIN_ID, 1, uuid::Uuid::from_u128(3), None)
        .await
        .unwrap();
    let revision = db::find_slot(pool, 1).await.unwrap().unwrap().revision;
    db::admin_add_member(
        pool,
        ADMIN_ID,
        1,
        uuid::Uuid::from_u128(1),
        revision,
        db::RosterList::Waitlist,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn admin_changes_after_tip_off_keep_progress_of_the_started_roster() {
    let start = "2000-07-01T22:30:00Z";
    let untouched = theme_fixture(start).await;
    crate::themes::process_started_games(&untouched, Utc::now())
        .await
        .unwrap();
    let expected = progress(&untouched).await;
    assert_eq!(expected, [(1, 1), (ADMIN, 1)]);

    let pool = theme_fixture(start).await;
    admin_edits(&pool).await;
    crate::themes::process_started_games(&pool, Utc::now())
        .await
        .unwrap();
    assert_eq!(progress(&pool).await, expected);
    assert_eq!(roster(&pool).await.0, vec![ADMIN, 2, 3]);
    let kinds: Vec<String> =
        sqlx::query_scalar("SELECT kind FROM activity_log WHERE kind LIKE 'admin.%' ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        kinds,
        [
            "admin.removed",
            "admin.auto_promoted",
            "admin.promoted",
            "admin.added"
        ]
    );
}

#[tokio::test]
async fn admin_changes_before_tip_off_count_like_the_final_roster() {
    let pool = theme_fixture("2099-07-01T22:30:00Z").await;
    admin_edits(&pool).await;
    crate::themes::process_started_games(&pool, "2099-07-01T22:30:00Z".parse().unwrap())
        .await
        .unwrap();
    // Admin promotions are not late member promotions, and the removal is not a
    // member cancellation. The final roster gets credit, as before this log existed.
    assert_eq!(progress(&pool).await, [(2, 1), (3, 1), (ADMIN, 1)]);
}

fn game_edit(revision: i64, datetime: &str, map_url: Option<&str>) -> db::GameEdit {
    db::GameEdit {
        slot_id: 1,
        revision,
        datetime: datetime.parse().unwrap(),
        venue: "Court".into(),
        map_url: map_url.map(Into::into),
        duration_minutes: None,
        bookings: None,
    }
}

async fn game_edits(pool: &SqlitePool) -> Vec<(i64, i64, String, String, String, GameEditDetails)> {
    sqlx::query(
        "SELECT actor_user_id, subject_user_id, subject_name, slot_starts_at, venue, details
         FROM activity_log WHERE kind = 'admin.game_edited' ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
    .iter()
    .map(|row| {
        (
            i64::try_from(row.get::<uuid::Uuid, _>("actor_user_id").as_u128()).unwrap(),
            i64::try_from(row.get::<uuid::Uuid, _>("subject_user_id").as_u128()).unwrap(),
            row.get("subject_name"),
            row.get("slot_starts_at"),
            row.get("venue"),
            serde_json::from_str(&row.get::<String, _>("details")).unwrap(),
        )
    })
    .collect()
}

#[tokio::test]
async fn time_change_that_keeps_bookings_records_one_game_edit() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    db::edit_game(
        &pool,
        ADMIN_ID,
        &db::GameEdit {
            venue: "New court".into(),
            bookings: Some(BookingsChoice::Keep),
            ..game_edit(1, "2099-07-02T18:00:00Z", None)
        },
    )
    .await
    .unwrap();
    let edits = game_edits(&pool).await;
    assert_eq!(edits.len(), 1);
    let (actor, subject, subject_name, starts_at, venue, details) = &edits[0];
    // A game has no single member subject, so the admin is the subject.
    assert_eq!(
        (*actor, *subject, subject_name.as_str()),
        (ADMIN, ADMIN, "Admin")
    );
    assert_eq!(starts_at, "2099-07-02T18:00:00.000000Z");
    assert_eq!(venue, "New court");
    assert_eq!(
        details,
        &GameEditDetails {
            old_starts_at: "2099-07-01T22:30:00.000000Z".into(),
            new_starts_at: "2099-07-02T18:00:00.000000Z".into(),
            old_venue: "Court".into(),
            new_venue: "New court".into(),
            old_map_url: String::new(),
            new_map_url: String::new(),
            old_duration_minutes: Some(120),
            new_duration_minutes: Some(120),
            bookings: Some(BookingsChoice::Keep),
        }
    );
    let json: String =
        sqlx::query_scalar("SELECT details FROM activity_log WHERE kind = 'admin.game_edited'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(json.contains(r#""bookings":"keep""#), "{json}");
    assert_eq!(count(&pool).await, 2);
    assert_eq!(roster(&pool).await.0, vec![1]);
}

#[tokio::test]
async fn time_change_that_clears_bookings_records_each_removed_member() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(2))
        .await
        .unwrap();
    db::edit_game(
        &pool,
        ADMIN_ID,
        &db::GameEdit {
            bookings: Some(BookingsChoice::Clear),
            ..game_edit(2, "2099-07-02T18:00:00Z", None)
        },
    )
    .await
    .unwrap();
    let kinds: Vec<String> = sqlx::query_scalar("SELECT kind FROM activity_log ORDER BY id")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(
        kinds,
        [
            "booking.signed_up",
            "booking.signed_up",
            "admin.removed",
            "admin.removed",
            "admin.game_edited"
        ]
    );
    let rows = logged(&pool).await;
    for (row, (member, list)) in rows[2..4]
        .iter()
        .zip([(1, BookingList::Players), (2, BookingList::Waitlist)])
    {
        assert_eq!((row.2, row.4), (ADMIN, member));
        assert_eq!(row.6.list, list);
        assert_eq!(row.6.extra.reason, Some(RemovalReason::GameEditClear));
        // The removal keeps the time the member had booked.
        let starts_at: String =
            sqlx::query_scalar("SELECT slot_starts_at FROM activity_log WHERE id = ?")
                .bind(row.0)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(starts_at, "2099-07-01T22:30:00.000000Z");
    }
    let json: String =
        sqlx::query_scalar("SELECT details FROM activity_log WHERE kind = 'admin.removed' LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(json.contains(r#""reason":"game_edit_clear""#), "{json}");
    let edits = game_edits(&pool).await;
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].5.bookings, Some(BookingsChoice::Clear));
    assert_eq!(roster(&pool).await.0, Vec::<i64>::new());
    assert_eq!(member_kinds(&pool).await, 2);
}

#[tokio::test]
async fn map_link_only_change_records_one_game_edit_without_a_booking_choice() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    let link = "https://maps.example/court";
    db::edit_game(
        &pool,
        ADMIN_ID,
        &game_edit(1, "2099-07-01T22:30:00Z", Some(link)),
    )
    .await
    .unwrap();
    let edits = game_edits(&pool).await;
    assert_eq!(edits.len(), 1);
    let details = &edits[0].5;
    assert_eq!(details.old_starts_at, details.new_starts_at);
    assert_eq!(details.old_venue, details.new_venue);
    assert_eq!(
        (details.old_map_url.as_str(), details.new_map_url.as_str()),
        ("", link)
    );
    assert_eq!(details.bookings, None);
    let json: String =
        sqlx::query_scalar("SELECT details FROM activity_log WHERE kind = 'admin.game_edited'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(json.contains(r#""bookings":null"#), "{json}");

    // An edit that changes nothing does not create a row.
    db::edit_game(
        &pool,
        ADMIN_ID,
        &game_edit(2, "2099-07-01T22:30:00Z", Some(link)),
    )
    .await
    .unwrap();
    assert_eq!(game_edits(&pool).await.len(), 1);
}

#[tokio::test]
async fn length_only_change_keeps_bookings_and_records_both_lengths() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    db::edit_game(
        &pool,
        ADMIN_ID,
        &db::GameEdit {
            duration_minutes: Some(105),
            ..game_edit(1, "2099-07-01T22:30:00Z", None)
        },
    )
    .await
    .unwrap();
    let slot = db::find_slot(&pool, 1).await.unwrap().unwrap();
    assert_eq!(slot.duration_minutes, 105);
    assert!(!slot.is_override);
    assert_eq!(slot.player_ids(), vec![uuid::Uuid::from_u128(1)]);
    let edits = game_edits(&pool).await;
    assert_eq!(edits.len(), 1);
    let details = &edits[0].5;
    assert_eq!(
        (details.old_duration_minutes, details.new_duration_minutes),
        (Some(120), Some(105))
    );
    assert_eq!(details.bookings, None);
}

#[tokio::test]
async fn activity_failure_rolls_back_a_game_edit() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    sqlx::raw_sql(
        "CREATE TRIGGER reject_game_edit BEFORE INSERT ON activity_log
         WHEN NEW.kind = 'admin.game_edited'
         BEGIN SELECT RAISE(ABORT, 'test failure'); END;",
    )
    .execute(&pool)
    .await
    .unwrap();
    let edit = db::GameEdit {
        bookings: Some(BookingsChoice::Clear),
        ..game_edit(1, "2099-07-02T18:00:00Z", None)
    };
    assert_trigger_failure(db::edit_game(&pool, ADMIN_ID, &edit).await);
    let slot = db::find_slot(&pool, 1).await.unwrap().unwrap();
    assert_eq!(slot.datetime, "2099-07-01T22:30:00Z");
    assert_eq!(slot.player_ids(), vec![uuid::Uuid::from_u128(1)]);
    assert_eq!(count(&pool).await, 1);
}

#[tokio::test]
async fn documented_removal_query_lists_member_and_admin_removals_with_the_actor() {
    let query = readme_query("member-removals");
    let pool = fixture().await;
    sqlx::query("UPDATE slots SET max_waitlist = 2")
        .execute(&pool)
        .await
        .unwrap();
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    db::cancel_booking_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(1))
        .await
        .unwrap();
    db::signup_for_slot(&pool, 1, uuid::Uuid::from_u128(2))
        .await
        .unwrap();
    db::cancel_booking_checked(&pool, ADMIN_ID, 1, uuid::Uuid::from_u128(1), None)
        .await
        .unwrap();
    let rows: Vec<(String, String, String, Option<String>)> = sqlx::query(query)
        .bind(uuid::Uuid::from_u128(1))
        .fetch_all(&pool)
        .await
        .unwrap()
        .iter()
        .map(|row| {
            (
                row.get("kind"),
                row.get("actor_name"),
                row.get("list"),
                row.get("reason"),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (
                "booking.cancelled".into(),
                "Alex".into(),
                "players".into(),
                None
            ),
            (
                "admin.removed".into(),
                "Admin".into(),
                "players".into(),
                None
            ),
        ]
    );
}
