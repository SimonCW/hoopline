use chrono::Utc;
use sqlx::{Row, SqlitePool};
use uuid::Uuid;

use super::{DEPARTURES_QUERY, Departure, attach_departures, departures_for_slots};
use crate::{
    activity::BookingsChoice,
    db::{self, AdminId, GameEdit, MoveDirection},
};

const fn player(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

const ADMIN: AdminId = AdminId(player(4));

/// Two games with room for two players. The first game has two waitlist places.
async fn fixture() -> SqlitePool {
    let pool = db::init_pool("sqlite::memory:").await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO users (id, name) VALUES
             (x'00000000000000000000000000000001', 'Alex'),
             (x'00000000000000000000000000000002', 'Ben'),
             (x'00000000000000000000000000000003', 'Chris'),
             (x'00000000000000000000000000000004', 'Admin');
         INSERT INTO slots (id, datetime, venue, max_players, max_waitlist)
         VALUES (1, '2099-07-01T18:00:00Z', 'Court', 2, 2),
                (2, '2099-07-02T18:00:00Z', 'Hall', 2, 1);",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool
}

/// Asserts that a game lists no departure. A failure shows the names.
fn assert_nobody(listed: &[(String, bool)]) {
    assert_eq!(listed, [] as [(String, bool); 0]);
}

/// Returns the current revision of a game. Every roster change increases it.
async fn revision(pool: &SqlitePool, slot_id: i64) -> i64 {
    sqlx::query_scalar("SELECT revision FROM slots WHERE id = ?")
        .bind(slot_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Returns `(name, by_admin)` of the departures of one game, newest first.
async fn departures(pool: &SqlitePool, slot_id: i64) -> Vec<(String, bool)> {
    departures_for_slots(pool, &[slot_id])
        .await
        .unwrap()
        .remove(&slot_id)
        .unwrap_or_default()
        .into_iter()
        .map(|departure| (departure.name, departure.by_admin))
        .collect()
}

#[tokio::test]
async fn a_player_cancellation_is_listed() {
    let pool = fixture().await;
    let before = Utc::now();
    db::signup_for_slot(&pool, 1, player(1)).await.unwrap();
    db::cancel_booking_for_slot(&pool, 1, player(1))
        .await
        .unwrap();
    let rows = departures_for_slots(&pool, &[1]).await.unwrap();
    let listed = &rows[&1];
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "Alex");
    assert!(!listed[0].by_admin);
    assert!(listed[0].occurred_at >= before && listed[0].occurred_at <= Utc::now());
}

#[tokio::test]
async fn a_waitlist_departure_is_not_listed() {
    let pool = fixture().await;
    for member in [player(1), player(2), player(3)] {
        db::signup_for_slot(&pool, 1, member).await.unwrap();
    }
    // Chris is the only waiter. A waiter takes no spot from the team.
    db::cancel_booking_for_slot(&pool, 1, player(3))
        .await
        .unwrap();
    assert_nobody(&departures(&pool, 1).await);
}

#[tokio::test]
async fn an_admin_removal_is_listed_and_marked() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, player(1)).await.unwrap();
    assert_eq!(
        db::cancel_booking_checked(&pool, ADMIN, 1, player(1), Some(revision(&pool, 1).await))
            .await
            .unwrap(),
        db::CancelOutcome::Cancelled
    );
    assert_eq!(departures(&pool, 1).await, [("Alex".to_owned(), true)]);
}

#[tokio::test]
async fn a_game_edit_that_clears_bookings_lists_nobody() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, player(1)).await.unwrap();
    db::edit_game(
        &pool,
        ADMIN,
        &GameEdit {
            slot_id: 1,
            revision: revision(&pool, 1).await,
            datetime: "2099-07-03T18:00:00Z".parse().unwrap(),
            venue: "Other court".into(),
            map_url: None,
            duration_minutes: None,
            bookings: Some(BookingsChoice::Clear),
        },
    )
    .await
    .unwrap();
    assert_nobody(&departures(&pool, 1).await);
}

#[tokio::test]
async fn a_member_who_signed_up_again_is_not_listed() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, player(1)).await.unwrap();
    db::cancel_booking_for_slot(&pool, 1, player(1))
        .await
        .unwrap();
    assert_eq!(departures(&pool, 1).await.len(), 1);
    db::signup_for_slot(&pool, 1, player(1)).await.unwrap();
    assert_nobody(&departures(&pool, 1).await);
}

#[tokio::test]
async fn a_member_who_joined_the_waitlist_again_is_not_listed() {
    let pool = fixture().await;
    for member in [player(1), player(2)] {
        db::signup_for_slot(&pool, 1, member).await.unwrap();
    }
    db::cancel_booking_for_slot(&pool, 1, player(1))
        .await
        .unwrap();
    db::signup_for_slot(&pool, 1, player(3)).await.unwrap();
    // The player list is full again, so Alex can only take the waitlist.
    assert_eq!(
        db::signup_for_slot(&pool, 1, player(1)).await.unwrap(),
        db::SignupOutcome::AddedWaitlist
    );
    assert_nobody(&departures(&pool, 1).await);
}

#[tokio::test]
async fn only_the_last_departure_of_a_member_is_listed() {
    let pool = fixture().await;
    for _ in 0..2 {
        db::signup_for_slot(&pool, 1, player(1)).await.unwrap();
        db::cancel_booking_for_slot(&pool, 1, player(1))
            .await
            .unwrap();
    }
    let listed = &departures_for_slots(&pool, &[1]).await.unwrap()[&1];
    assert_eq!(listed.len(), 1);
    let last: String = sqlx::query_scalar(
        "SELECT max(occurred_at) FROM activity_log WHERE kind = 'booking.cancelled'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        listed[0]
            .occurred_at
            .to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
        last
    );
}

#[tokio::test]
async fn a_renamed_member_shows_the_new_name() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, player(1)).await.unwrap();
    db::cancel_booking_for_slot(&pool, 1, player(1))
        .await
        .unwrap();
    db::rename_member(&pool, ADMIN, player(1), "Alexandra", Utc::now())
        .await
        .unwrap();
    assert_eq!(
        departures(&pool, 1).await,
        [("Alexandra".to_owned(), false)]
    );
}

#[tokio::test]
async fn a_deleted_member_is_not_listed() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, player(1)).await.unwrap();
    db::cancel_booking_for_slot(&pool, 1, player(1))
        .await
        .unwrap();
    db::delete_member(&pool, ADMIN, player(1), Utc::now())
        .await
        .unwrap();
    assert_nobody(&departures(&pool, 1).await);
    // The activity log keeps the history for the admin page.
    let kept: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM activity_log WHERE kind = 'booking.cancelled' AND subject_name = 'Alex'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(kept, 1);
}

#[tokio::test]
async fn a_waitlist_move_is_not_a_departure() {
    let pool = fixture().await;
    // Alex and Ben take the player list. Chris and the admin wait.
    for member in [player(1), player(2), player(3), ADMIN.0] {
        db::signup_for_slot(&pool, 1, member).await.unwrap();
    }
    db::admin_move_waiter(
        &pool,
        ADMIN,
        1,
        ADMIN.0,
        revision(&pool, 1).await,
        MoveDirection::Up,
    )
    .await
    .unwrap();
    assert_nobody(&departures(&pool, 1).await);
}

#[tokio::test]
async fn departures_stay_with_their_own_game() {
    let pool = fixture().await;
    for slot_id in [1, 2] {
        db::signup_for_slot(&pool, slot_id, player(1))
            .await
            .unwrap();
        db::signup_for_slot(&pool, slot_id, player(2))
            .await
            .unwrap();
    }
    db::cancel_booking_for_slot(&pool, 1, player(1))
        .await
        .unwrap();
    db::cancel_booking_for_slot(&pool, 2, player(2))
        .await
        .unwrap();
    let rows = departures_for_slots(&pool, &[1, 2]).await.unwrap();
    assert_eq!(rows[&1].len(), 1);
    assert_eq!(rows[&1][0].name, "Alex");
    assert_eq!(rows[&2].len(), 1);
    assert_eq!(rows[&2][0].name, "Ben");
}

#[tokio::test]
async fn the_newest_departure_comes_first() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, player(1)).await.unwrap();
    db::signup_for_slot(&pool, 1, player(2)).await.unwrap();
    db::cancel_booking_for_slot(&pool, 1, player(1))
        .await
        .unwrap();
    db::cancel_booking_for_slot(&pool, 1, player(2))
        .await
        .unwrap();
    assert_eq!(
        departures(&pool, 1).await,
        [("Ben".to_owned(), false), ("Alex".to_owned(), false)]
    );
}

#[tokio::test]
async fn loading_a_game_fills_its_departures() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, player(1)).await.unwrap();
    db::cancel_booking_for_slot(&pool, 1, player(1))
        .await
        .unwrap();
    let slot = db::find_slot(&pool, 1).await.unwrap().unwrap();
    assert_eq!(slot.departures.len(), 1);
    assert_eq!(slot.departures[0].name, "Alex");
    let other = db::find_slot(&pool, 2).await.unwrap().unwrap();
    assert_eq!(other.departures, [] as [Departure; 0]);
    // An empty slice must not run a query that cannot bind a game.
    attach_departures(&pool, &mut []).await.unwrap();
}

#[tokio::test]
async fn documented_query_matches_the_shipped_query() {
    let readme = include_str!("../../README.md");
    let marker = "<!-- readme-query: public-cancellations -->\n```sql\n";
    let (_, rest) = readme
        .split_once(marker)
        .expect("README has no public-cancellations query");
    let documented = rest.split("```").next().unwrap();
    assert_eq!(documented.trim(), DEPARTURES_QUERY.trim());
}

#[tokio::test]
async fn a_game_edit_clear_does_not_resurrect_an_undone_cancellation() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, player(1)).await.unwrap();
    db::cancel_booking_for_slot(&pool, 1, player(1))
        .await
        .unwrap();
    // Alex changed their mind and plays again, so the mark is gone.
    db::signup_for_slot(&pool, 1, player(1)).await.unwrap();
    assert_nobody(&departures(&pool, 1).await);
    // The admin clears the roster. That is not a pull-out by Alex.
    db::edit_game(
        &pool,
        ADMIN,
        &GameEdit {
            slot_id: 1,
            revision: revision(&pool, 1).await,
            datetime: "2099-07-03T18:00:00Z".parse().unwrap(),
            venue: "Other court".into(),
            map_url: None,
            duration_minutes: None,
            bookings: Some(BookingsChoice::Clear),
        },
    )
    .await
    .unwrap();
    assert_nobody(&departures(&pool, 1).await);
}

#[tokio::test]
async fn a_player_departure_stays_listed_after_a_later_waitlist_cancellation() {
    let pool = fixture().await;
    for member in [player(1), player(2)] {
        db::signup_for_slot(&pool, 1, member).await.unwrap();
    }
    // Alex gives up a confirmed player place.
    db::cancel_booking_for_slot(&pool, 1, player(1))
        .await
        .unwrap();
    db::signup_for_slot(&pool, 1, player(3)).await.unwrap();
    // The player list is full, so Alex can only wait, and then leaves the queue.
    assert_eq!(
        db::signup_for_slot(&pool, 1, player(1)).await.unwrap(),
        db::SignupOutcome::AddedWaitlist
    );
    db::cancel_booking_for_slot(&pool, 1, player(1))
        .await
        .unwrap();
    // The player place that Alex gave up still counts. Leaving the queue does not.
    assert_eq!(departures(&pool, 1).await, [("Alex".to_owned(), false)]);
}

#[tokio::test]
async fn the_last_departure_decides_the_admin_mark_and_the_time() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, player(1)).await.unwrap();
    db::cancel_booking_for_slot(&pool, 1, player(1))
        .await
        .unwrap();
    db::signup_for_slot(&pool, 1, player(1)).await.unwrap();
    db::cancel_booking_checked(&pool, ADMIN, 1, player(1), Some(revision(&pool, 1).await))
        .await
        .unwrap();
    let listed = &departures_for_slots(&pool, &[1]).await.unwrap()[&1];
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (listed[0].name.as_str(), listed[0].by_admin),
        ("Alex", true)
    );
    let removed: String = sqlx::query_scalar(
        "SELECT occurred_at FROM activity_log WHERE kind = 'admin.removed' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        listed[0]
            .occurred_at
            .to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
        removed
    );
}

#[tokio::test]
async fn an_admin_who_removes_their_own_booking_is_not_marked_as_an_admin_removal() {
    let pool = fixture().await;
    db::signup_for_slot(&pool, 1, ADMIN.0).await.unwrap();
    db::cancel_booking_checked(&pool, ADMIN, 1, ADMIN.0, Some(revision(&pool, 1).await))
        .await
        .unwrap();
    // The admin removed nobody else. The mark follows the actor, not the kind.
    assert_eq!(departures(&pool, 1).await, [("Admin".to_owned(), false)]);
}

#[tokio::test]
async fn an_admin_removal_from_the_waitlist_is_not_listed() {
    let pool = fixture().await;
    for member in [player(1), player(2), player(3)] {
        db::signup_for_slot(&pool, 1, member).await.unwrap();
    }
    // Chris waits. An admin removal from the queue takes no player place.
    db::cancel_booking_checked(&pool, ADMIN, 1, player(3), Some(revision(&pool, 1).await))
        .await
        .unwrap();
    assert_nobody(&departures(&pool, 1).await);
}

/// The log grows forever, so the query must search by game, not by kind.
#[tokio::test]
async fn the_query_searches_by_game_and_not_by_kind() {
    let pool = fixture().await;
    let rows = sqlx::query(&format!(
        "EXPLAIN QUERY PLAN {}",
        DEPARTURES_QUERY.replace('?', "'[1]'")
    ))
    .fetch_all(&pool)
    .await
    .unwrap();
    let plan = rows
        .iter()
        .map(|row| row.get::<String, _>("detail"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(plan.contains("activity_log_slot_time"), "{plan}");
    assert!(!plan.contains("activity_log_kind_time"), "{plan}");
}
