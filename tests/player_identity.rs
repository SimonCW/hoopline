use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use hoopline::{app_with_pool, db};
use http_body_util::BodyExt;
use sqlx::SqlitePool;
use tower::ServiceExt;
use uuid::Uuid;

async fn register(pool: &SqlitePool) -> String {
    let response = app_with_pool(pool.clone())
        .oneshot(
            Request::post("/users/select")
                .header("sec-fetch-site", "same-origin")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("new_user_name=Volker"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    response.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}

async fn recognized(pool: &SqlitePool, cookie: &str) -> bool {
    let response = app_with_pool(pool.clone())
        .oneshot(
            Request::get("/users")
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    std::str::from_utf8(&body)
        .unwrap()
        .contains("class=\"identity-name\"")
}

#[tokio::test]
async fn cookie_survives_restart_but_not_member_or_database_replacement() {
    let directory = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", directory.path().join("first.db").display());
    let pool = db::init_pool(&url).await.unwrap();
    let cookie = register(&pool).await;
    let id: Uuid = cookie.strip_prefix("user_id=").unwrap().parse().unwrap();
    assert_eq!(
        db::find_user_by_name(&pool, "Volker")
            .await
            .unwrap()
            .unwrap()
            .id,
        id
    );
    pool.close().await;

    let pool = db::init_pool(&url).await.unwrap();
    assert!(recognized(&pool, &cookie).await);
    sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let replacement = register(&pool).await;
    assert_ne!(replacement, cookie);
    assert!(!recognized(&pool, &cookie).await);
    assert!(recognized(&pool, &replacement).await);

    let fresh = db::init_pool("sqlite::memory:").await.unwrap();
    let fresh_cookie = register(&fresh).await;
    assert!(recognized(&fresh, &fresh_cookie).await);
    sqlx::query(
        "INSERT INTO slots (id, datetime, venue) VALUES (1, '2099-01-05T19:00:00Z', 'Test court')",
    )
    .execute(&fresh)
    .await
    .unwrap();
    for stale in [&cookie[..], &replacement, "user_id=1"] {
        assert!(!recognized(&fresh, stale).await);
        let response = app_with_pool(fresh.clone())
            .oneshot(
                Request::post("/slots/1/signup")
                    .header(header::COOKIE, stale)
                    .header("x-hoopline-user", stale.strip_prefix("user_id=").unwrap())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);
    }
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM bookings")
        .fetch_one(&fresh)
        .await
        .unwrap();
    assert_eq!(count, 0);
}
