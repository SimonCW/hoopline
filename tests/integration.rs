use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use hoopline::{Brand, app_with_pool, app_with_pool_and_brand, db};
use http_body_util::BodyExt;
use sqlx::Row;
use tower::ServiceExt;
use uuid::Uuid;

fn player(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

async fn response_body_string(response: axum::response::Response) -> String {
    let body = response.into_body();
    let bytes = body.collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

/// Ten members and three games on fixed future dates, so that booking tests do
/// not depend on the current weekday. The games have no schedule.
const FIXTURE: &str = "
INSERT INTO users (id, name) VALUES
    (x'00000000000000000000000000000001', 'Alex'),
    (x'00000000000000000000000000000002', 'Ben'),
    (x'00000000000000000000000000000003', 'Chris'),
    (x'00000000000000000000000000000004', 'Dani'),
    (x'00000000000000000000000000000005', 'Eli'),
    (x'00000000000000000000000000000006', 'Farid'),
    (x'00000000000000000000000000000007', 'Gio'),
    (x'00000000000000000000000000000008', 'Hana'),
    (x'00000000000000000000000000000009', 'Ira'),
    (x'0000000000000000000000000000000a', 'Jamali');

INSERT INTO slots (id, datetime, venue, max_players, max_waitlist) VALUES
    (1, '2099-01-05T19:00:00Z', 'Luisenschule', 15, 5),
    (2, '2099-01-06T19:00:00Z', 'Ceci', 15, 5),
    (3, '2099-01-08T19:00:00Z', 'Diesterweg', 15, 5);

INSERT INTO bookings (slot_id, user_id, position, is_waitlist) VALUES
    (1, x'00000000000000000000000000000001', 1, 0),
    (1, x'00000000000000000000000000000002', 2, 0),
    (1, x'00000000000000000000000000000003', 3, 0),
    (1, x'00000000000000000000000000000004', 4, 0),
    (1, x'00000000000000000000000000000005', 5, 0),
    (1, x'00000000000000000000000000000006', 6, 0),
    (2, x'00000000000000000000000000000009', 1, 0),
    (2, x'0000000000000000000000000000000a', 2, 0),
    (2, x'00000000000000000000000000000001', 3, 0),
    (2, x'00000000000000000000000000000002', 4, 0),
    (2, x'00000000000000000000000000000003', 5, 0),
    (2, x'00000000000000000000000000000004', 6, 0),
    (2, x'00000000000000000000000000000005', 7, 0),
    (2, x'00000000000000000000000000000006', 8, 0),
    (3, x'00000000000000000000000000000008', 1, 0),
    (3, x'00000000000000000000000000000009', 2, 0),
    (3, x'0000000000000000000000000000000a', 3, 0),
    (3, x'00000000000000000000000000000001', 4, 0),
    (3, x'00000000000000000000000000000002', 5, 0);
";

async fn test_pool() -> sqlx::SqlitePool {
    let pool = db::init_pool("sqlite::memory:").await.unwrap();
    sqlx::raw_sql(FIXTURE).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO admin_sessions (token, user_id, expires_at) VALUES ('test-session', x'00000000000000000000000000000001', unixepoch() + 3600)")
        .execute(&pool)
        .await
        .unwrap();
    pool
}

#[tokio::test]
async fn browser_language_respects_quality_and_cookie() {
    let app = app_with_pool(test_pool().await);
    for (preferences, cookie, language, label) in [
        ("de-CH, en;q=0.8", "", "de", "Dein Name"),
        ("de;q=0, en;q=0.8", "", "en", "Your name"),
        ("de;q=0.4, en-GB;q=0.8", "", "en", "Your name"),
        ("es, de;q=0.6", "hoopline_lang=unknown", "de", "Dein Name"),
        ("fr-CA", "", "en", "Your name"),
        ("de-DE", "hoopline_lang=en", "en", "Your name"),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header(header::ACCEPT_LANGUAGE, preferences)
                    .header(header::COOKIE, cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_LANGUAGE], language);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let body = response_body_string(response).await;
        assert!(body.contains(&format!(r#"<html lang="{language}">"#)));
        assert!(body.contains(label));
    }
}

#[tokio::test]
async fn language_form_redirects_only_to_safe_app_pages() {
    let app = app_with_pool(test_pool().await);
    for (target, expected) in [
        ("/slots?page=2", "/slots?page=2"),
        ("/slots?page=2#slot-23", "/slots?page=2#slot-23"),
        ("/admin/slots/1/edit", "/admin/slots/1/edit"),
        ("/admin/members", "/admin/members"),
        (
            "/admin/members/00000000-0000-0000-0000-000000000002",
            "/admin/members/00000000-0000-0000-0000-000000000002",
        ),
        (
            "/admin/members/00000000-0000-0000-0000-000000000002/delete",
            "/admin/members/00000000-0000-0000-0000-000000000002/delete",
        ),
        ("/admin/members/not-a-member", "/"),
        (
            "/admin/members/00000000-0000-0000-0000-000000000002/rename",
            "/",
        ),
        ("https://example.com/slots", "/"),
        ("//example.com/slots", "/"),
        ("/slots\\@example.com", "/"),
        ("/%2Fexample.com/slots", "/"),
        ("/slots/fragment", "/"),
        ("/slots#slot-1/../admin", "/"),
    ] {
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("locale", "de")
            .append_pair("return_to", target)
            .finish();
        let response = app
            .clone()
            .oneshot(
                Request::post("/language")
                    .header("sec-fetch-site", "same-origin")
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(form))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(response.headers()[header::LOCATION], expected);
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(cookie.starts_with("hoopline_lang=de;"));
        assert!(cookie.contains("HttpOnly; SameSite=Lax"));
        assert_eq!(
            response
                .headers()
                .get_all(header::SET_COOKIE)
                .iter()
                .count(),
            1
        );
    }
}

#[tokio::test]
async fn german_booking_errors_keep_status_and_return_localized_html() {
    let response = app_with_pool(test_pool().await)
        .oneshot(
            Request::post("/slots/9000/signup")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000001; hoopline_lang=de",
                )
                .header("x-hoopline-user", "00000000-0000-0000-0000-000000000001")
                .header("hx-request", "true")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(response.headers()[header::CONTENT_LANGUAGE], "de");
    let body = response_body_string(response).await;
    assert!(body.contains("Anfrage fehlgeschlagen"));
    assert!(body.contains("Dieses Spiel gibt es nicht."));
}

#[tokio::test]
async fn robots_discourages_indexing() {
    let response = app_with_pool(test_pool().await)
        .oneshot(
            Request::builder()
                .uri("/robots.txt")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response_body_string(response).await,
        "User-agent: *\nDisallow: /"
    );
}

#[tokio::test]
async fn pwa_resources_are_local_with_expected_cache_rules() {
    let app = app_with_pool_and_brand(test_pool().await, Brand::Slomos);
    for (path, content_type) in [
        ("/manifest.webmanifest", "application/manifest+json"),
        ("/sw.js", "text/javascript; charset=utf-8"),
        ("/assets/pwa.js", "text/javascript; charset=utf-8"),
        ("/assets/icon-192.png", "image/png"),
        ("/assets/icon-512.png", "image/png"),
        ("/assets/apple-touch-icon.png", "image/png"),
        ("/assets/img/favicons/favicon.svg", "image/svg+xml"),
        ("/assets/img/favicons/apple-touch-icon.png", "image/png"),
        (
            "/assets/img/favicons/manifest-icon-192.maskable.png",
            "image/png",
        ),
        (
            "/assets/img/favicons/manifest-icon-512.maskable.png",
            "image/png",
        ),
        (
            "/assets/img/favicons/manifest-icon-maskable.png",
            "image/png",
        ),
        ("/favicon.ico", "image/vnd.microsoft.icon"),
    ] {
        let response = app
            .clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(response.headers()[header::CONTENT_TYPE], content_type);
        let cache_control = match path {
            "/manifest.webmanifest" | "/sw.js" => "no-store",
            "/assets/pwa.js" => "public, max-age=31536000, immutable",
            _ => "public, max-age=86400",
        };
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            cache_control,
            "{path}"
        );
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        assert!(!bytes.is_empty(), "{path}");
        if content_type == "image/png" {
            assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        }
        if path == "/manifest.webmanifest" {
            let manifest: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(manifest["name"], "Slomos");
            assert_eq!(manifest["short_name"], "Slomos");
            assert_eq!(manifest["id"], "/");
            assert_eq!(manifest["scope"], "/");
            assert_eq!(manifest["start_url"], "/");
            assert_eq!(manifest["display"], "standalone");
            assert_eq!(
                manifest["icons"],
                serde_json::json!([
                    { "src": "/assets/icon-192.png", "sizes": "192x192", "type": "image/png" },
                    { "src": "/assets/img/favicons/manifest-icon-maskable.png", "sizes": "512x512", "type": "image/png", "purpose": "maskable" },
                    { "src": "/assets/icon-512.png", "sizes": "512x512", "type": "image/png" }
                ])
            );
        }
    }
}

#[tokio::test]
async fn page_and_icon_urls_use_new_favicons() {
    let app = app_with_pool_and_brand(test_pool().await, Brand::Slomos);
    let response = app
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let html = response_body_string(response).await;
    let browser_icons = html
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with(r#"<link rel="icon""#))
        .collect::<Vec<_>>();
    assert_eq!(
        browser_icons,
        [
            r#"<link rel="icon" href="/favicon.ico" sizes="32x32">"#,
            r#"<link rel="icon" type="image/svg+xml" href="/assets/img/favicons/favicon.svg">"#,
        ]
    );
    assert!(html.contains(
        r#"<link rel="apple-touch-icon" href="/assets/img/favicons/apple-touch-icon.png">"#
    ));

    for (path, expected) in [
        (
            "/assets/img/favicons/favicon.svg",
            include_bytes!("../assets/img/favicons/favicon.svg").as_slice(),
        ),
        (
            "/assets/apple-touch-icon.png",
            include_bytes!("../assets/img/favicons/apple-touch-icon.png").as_slice(),
        ),
        (
            "/assets/img/favicons/apple-touch-icon.png",
            include_bytes!("../assets/img/favicons/apple-touch-icon.png").as_slice(),
        ),
        (
            "/assets/icon-192.png",
            include_bytes!("../assets/img/favicons/manifest-icon-192.maskable.png").as_slice(),
        ),
        (
            "/assets/img/favicons/manifest-icon-192.maskable.png",
            include_bytes!("../assets/img/favicons/manifest-icon-192.maskable.png").as_slice(),
        ),
        (
            "/assets/icon-512.png",
            include_bytes!("../assets/img/favicons/manifest-icon-512.maskable.png").as_slice(),
        ),
        (
            "/assets/img/favicons/manifest-icon-512.maskable.png",
            include_bytes!("../assets/img/favicons/manifest-icon-512.maskable.png").as_slice(),
        ),
        (
            "/assets/img/favicons/manifest-icon-maskable.png",
            include_bytes!("../assets/img/favicons/manifest-icon-maskable.png").as_slice(),
        ),
    ] {
        let response = app
            .clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(bytes.as_ref(), expected, "{path}");
    }

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/assets/img/favicons/favicon.png")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let response = app
        .oneshot(
            Request::builder()
                .uri("/favicon.ico")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "image/vnd.microsoft.icon"
    );
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    assert!(bytes.starts_with(&[0, 0, 1, 0, 1, 0, 32, 32]));
}

#[tokio::test]
async fn welcome_and_overview_show_the_local_logo() {
    let app = app_with_pool_and_brand(test_pool().await, Brand::Slomos);
    for (path, cookie) in [
        ("/", ""),
        ("/slots", "user_id=00000000-0000-0000-0000-000000000001"),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header(header::COOKIE, cookie)
                    .header(header::ACCEPT_LANGUAGE, "de")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let html = response_body_string(response).await;
        assert!(html.contains(r#"src="/assets/img/slomos-logo.svg" alt="""#));
        assert!(html.contains("Slomos</h1>"));
        assert!(html.contains("<title>Slomos"));
        assert!(html.contains(r#"<meta name="apple-mobile-web-app-title" content="Slomos">"#));
        assert!(html.contains("Slomos installieren"));
        assert!(!html.contains("Hoopline installieren"));
    }

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/assets/img/slomos-logo.svg")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/svg+xml");
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(
        bytes.as_ref(),
        include_bytes!("../assets/img/slomos-logo.svg")
    );

    let response = app
        .oneshot(
            Request::builder()
                .uri("/missing")
                .header(header::ACCEPT_LANGUAGE, "de")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(
        response_body_string(response)
            .await
            .contains(" · Slomos</title>")
    );
}

#[tokio::test]
async fn default_brand_retains_the_hoopline_name_and_icons() {
    let app = app_with_pool(test_pool().await);
    let get = |path: &str| {
        app.clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
    };
    let html = response_body_string(get("/").await.unwrap()).await;
    assert!(html.contains("Hoopline</h1>"));
    assert!(html.contains(r#"<meta name="apple-mobile-web-app-title" content="Hoopline">"#));
    assert!(html.contains("Install Hoopline"));
    assert!(!html.contains("/assets/img/"));
    assert_eq!(
        get("/favicon.ico").await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        get("/assets/img/slomos-logo.svg").await.unwrap().status(),
        StatusCode::NOT_FOUND
    );

    for (path, expected) in [
        (
            "/manifest.webmanifest",
            include_bytes!("../assets/manifest.webmanifest").as_slice(),
        ),
        (
            "/assets/icon-192.png",
            include_bytes!("../assets/icon-192.png").as_slice(),
        ),
        (
            "/assets/icon-512.png",
            include_bytes!("../assets/icon-512.png").as_slice(),
        ),
        (
            "/assets/apple-touch-icon.png",
            include_bytes!("../assets/apple-touch-icon.png").as_slice(),
        ),
    ] {
        let response = get(path).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(
            response.into_body().collect().await.unwrap().to_bytes(),
            expected,
            "{path}"
        );
    }
    let worker = response_body_string(get("/sw.js").await.unwrap()).await;
    assert!(worker.starts_with("const appName = \"Hoopline\";"));
}

#[tokio::test]
async fn push_schema_rejects_incomplete_credentials_and_duplicate_promotions() {
    let pool = test_pool().await;
    let incomplete = sqlx::query(
        "INSERT INTO push_devices (token_hash, endpoint, created_at, updated_at) VALUES (?, ?, 0, 0)",
    )
    .bind([1_u8; 32].as_slice())
    .bind("https://example.com")
    .execute(&pool)
    .await;
    assert!(incomplete.is_err());

    sqlx::query("INSERT INTO push_devices (token_hash, user_id, created_at, updated_at) VALUES (?, x'00000000000000000000000000000001', 0, 0)")
        .bind([2_u8; 32].as_slice()).execute(&pool).await.unwrap();
    let booking: i64 =
        sqlx::query_scalar("SELECT id FROM bookings WHERE slot_id = 1 AND user_id = x'00000000000000000000000000000001'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let insert = || {
        sqlx::query("INSERT INTO push_jobs (kind, device_id, generation, user_id, booking_id, created_at, next_attempt_at, expires_at) VALUES ('waitlist_promoted', 1, 0, x'00000000000000000000000000000001', ?, 0, 0, 10)").bind(booking)
    };
    insert().execute(&pool).await.unwrap();
    assert!(insert().execute(&pool).await.is_err());
    sqlx::query("DELETE FROM bookings WHERE id = ?")
        .bind(booking)
        .execute(&pool)
        .await
        .unwrap();
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM push_jobs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn forwarded_clients_have_separate_rate_limits() {
    let app = app_with_pool(test_pool().await);
    for _ in 0..5 {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/users/select")
                    .header("sec-fetch-site", "same-origin")
                    .header("x-forwarded-for", "203.0.113.99, 192.0.2.1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_ne!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    }
    for (header_value, expected_limited) in
        [("198.51.100.99, 192.0.2.1", true), ("192.0.2.2", false)]
    {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/users/select")
                    .header("sec-fetch-site", "same-origin")
                    .header("x-forwarded-for", header_value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status() == StatusCode::TOO_MANY_REQUESTS,
            expected_limited
        );
    }
}

#[tokio::test]
async fn invalid_forwarded_address_falls_back_to_peer() {
    use axum::extract::ConnectInfo;
    use std::net::SocketAddr;

    let app = app_with_pool(test_pool().await);
    for _ in 0..5 {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/users/select")
                    .header("sec-fetch-site", "same-origin")
                    .header("x-forwarded-for", "invalid")
                    .extension(ConnectInfo("192.0.2.1:1234".parse::<SocketAddr>().unwrap()))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_ne!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    }
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/users/select")
                .header("sec-fetch-site", "same-origin")
                .extension(ConnectInfo("192.0.2.1:5678".parse::<SocketAddr>().unwrap()))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn public_writes_and_admin_login_have_separate_limits() {
    let app = app_with_pool(test_pool().await);
    for _ in 0..5 {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/admin/login")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_ne!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    }
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/login")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(response_body_string(response).await.contains("Please wait"));
    for _ in 0..5 {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/users/select")
                    .header("sec-fetch-site", "same-origin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_ne!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    }
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/users/select")
                .header("sec-fetch-site", "same-origin")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    for _ in 0..10 {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/slots/1/signup")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_ne!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    }
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/slots/1/cancel")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    let response = app
        .oneshot(
            Request::builder()
                .uri("/robots.txt")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn wallpapers_are_served_as_webp() {
    let app = app_with_pool(test_pool().await);
    for path in [
        "/assets/wallpaper/rockets.webp",
        "/assets/wallpaper/bulls.webp",
        "/assets/wallpaper/germany.webp",
        "/assets/wallpaper/dirk_nowitzki_2011_retro.webp",
        "/assets/wallpaper/larry_bird_dark_graphic_novel.webp",
        "/assets/wallpaper/alba_berlin_2026_yellow_blue.webp",
        "/assets/wallpaper/knicks_2026_champions.webp",
    ] {
        let response = app
            .clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "image/webp");
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        assert!(bytes.starts_with(b"RIFF"));
        assert_eq!(&bytes[8..12], b"WEBP");
    }
}

async fn insert_waitlist_booking(
    pool: &sqlx::SqlitePool,
    slot_id: i64,
    user_id: u128,
    position: i64,
) {
    sqlx::query(
        "INSERT INTO bookings (slot_id, user_id, position, is_waitlist) VALUES (?, ?, ?, 1)",
    )
    .bind(slot_id)
    .bind(player(user_id))
    .bind(position)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn booking_mutations_increment_revision_once_and_failures_do_not() {
    let pool = test_pool().await;
    let before = db::find_slot(&pool, 1).await.unwrap().unwrap().revision;
    assert_eq!(
        db::signup_for_slot(&pool, 1, player(7)).await.unwrap(),
        db::SignupOutcome::AddedPlayer
    );
    assert_eq!(
        db::find_slot(&pool, 1).await.unwrap().unwrap().revision,
        before + 1
    );
    assert_eq!(
        db::signup_for_slot(&pool, 1, player(7)).await.unwrap(),
        db::SignupOutcome::AlreadySignedUp
    );
    assert_eq!(
        db::find_slot(&pool, 1).await.unwrap().unwrap().revision,
        before + 1
    );
    assert_eq!(
        db::cancel_booking_for_slot(&pool, 1, player(7))
            .await
            .unwrap(),
        db::CancelOutcome::Cancelled
    );
    assert_eq!(
        db::find_slot(&pool, 1).await.unwrap().unwrap().revision,
        before + 2
    );
    assert_eq!(
        db::cancel_booking_for_slot(&pool, 1, player(7))
            .await
            .unwrap(),
        db::CancelOutcome::NotSignedUp
    );
    assert_eq!(
        db::find_slot(&pool, 1).await.unwrap().unwrap().revision,
        before + 2
    );
}

#[tokio::test]
async fn admin_mode_requires_admin_session() {
    let pool = test_pool().await;
    for (cookie, uri, expected) in [
        (
            "user_id=00000000-0000-0000-0000-000000000001",
            "/slots",
            false,
        ),
        (
            "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
            "/slots",
            true,
        ),
        (
            "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
            "/slots/fragment",
            true,
        ),
        (
            "user_id=00000000-0000-0000-0000-000000000002",
            "/slots",
            false,
        ),
    ] {
        let response = app_with_pool(pool.clone())
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header(header::COOKIE, cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = response_body_string(response).await;
        assert_eq!(body.contains("admin-mode-card"), expected, "{cookie} {uri}");
    }
}

#[tokio::test]
async fn admin_session_is_bound_to_member_and_leave_revokes_it() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    let token = "admin_session=test-session";
    for cookie in [
        format!("user_id=00000000-0000-0000-0000-000000000002; {token}"),
        "user_id=00000000-0000-0000-0000-000000000001".into(),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/admin/schedule")
                    .header(header::COOKIE, cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    let cookie = format!("user_id=00000000-0000-0000-0000-000000000001; {token}");
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/logout")
                .header("sec-fetch-site", "same-origin")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert!(
        response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .any(|v| v.to_str().unwrap().contains("Max-Age=0"))
    );
    let response = app
        .oneshot(
            Request::builder()
                .uri("/admin/schedule")
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn expired_admin_session_cannot_access_admin_pages() {
    let pool = test_pool().await;
    sqlx::query("UPDATE admin_sessions SET expires_at = unixepoch() - 1")
        .execute(&pool)
        .await
        .unwrap();
    let response = app_with_pool(pool)
        .oneshot(
            Request::builder()
                .uri("/admin/schedule")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn selecting_another_member_revokes_admin_session() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/users/select")
                .header("sec-fetch-site", "same-origin")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
                )
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(
                    "selected_user_id=00000000-0000-0000-0000-000000000002",
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let response = app
        .oneshot(
            Request::builder()
                .uri("/admin/schedule")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn admin_can_append_members_and_reorder_waitlist_with_revision_checks() {
    let pool = test_pool().await;
    // Game 1 has 6 players. With 6 places, admin adds go to the waitlist.
    sqlx::query("UPDATE slots SET max_players = 6 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let app = app_with_pool(pool.clone());
    let post = |uri: &str, body: &str, cookie: &str| {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header(header::COOKIE, cookie)
            .header(
                "x-hoopline-user",
                if cookie.starts_with("user_id=00000000-0000-0000-0000-000000000001") {
                    "00000000-0000-0000-0000-000000000001"
                } else {
                    "00000000-0000-0000-0000-000000000002"
                },
            )
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let add = "/admin/slots/1/add";
    let response = app
        .clone()
        .oneshot(post(
            add,
            "user_id=00000000-0000-0000-0000-000000000007&revision=0",
            "user_id=00000000-0000-0000-0000-000000000002",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = app
        .clone()
        .oneshot(post(
            add,
            "user_id=00000000-0000-0000-0000-000000000007&revision=0",
            "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let response = app
        .clone()
        .oneshot(post(
            add,
            "user_id=00000000-0000-0000-0000-000000000008&revision=0",
            "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let response = app
        .clone()
        .oneshot(post(
            add,
            "user_id=00000000-0000-0000-0000-000000000008&revision=1",
            "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let response = app
        .clone()
        .oneshot(post(
            "/admin/slots/1/move/00000000-0000-0000-0000-000000000008",
            "revision=2&direction=up",
            "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let slot = db::find_slot(&pool, 1).await.unwrap().unwrap();
    assert_eq!(slot.waitlist_ids(), vec![player(8), player(7)]);
    assert_eq!(slot.revision, 3);
    let response = app
        .oneshot(post(
            "/admin/slots/1/move/00000000-0000-0000-0000-000000000008",
            "revision=3&direction=up",
            "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(db::find_slot(&pool, 1).await.unwrap().unwrap().revision, 3);
}

#[tokio::test]
async fn stale_admin_remove_leaves_bookings_unchanged() {
    let pool = test_pool().await;
    insert_waitlist_booking(&pool, 1, 7, 1).await;
    assert_eq!(
        db::signup_for_slot(&pool, 1, player(8)).await.unwrap(),
        db::SignupOutcome::AddedPlayer
    );
    let response = app_with_pool(pool.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/slots/1/remove/00000000-0000-0000-0000-000000000002")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
                )
                .header("x-hoopline-user", "00000000-0000-0000-0000-000000000001")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("revision=0"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let slot = db::find_slot(&pool, 1).await.unwrap().unwrap();
    assert!(slot.player_ids().contains(&player(2)));
    assert_eq!(slot.waitlist_ids(), vec![player(7)]);
    assert_eq!(slot.revision, 1);
}

#[tokio::test]
async fn admin_roster_actions_work_after_a_game_starts() {
    let pool = test_pool().await;
    // Game 1 has 6 players. With 6 places, admin adds go to the waitlist.
    sqlx::query("UPDATE slots SET datetime = '2000-01-01T20:00:00Z', max_players = 6 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let app = app_with_pool(pool.clone());
    let post = |uri: &'static str, body: &'static str| {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header(
                header::COOKIE,
                "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
            )
            .header("x-hoopline-user", "00000000-0000-0000-0000-000000000001")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap()
    };
    for (uri, body) in [
        (
            "/admin/slots/1/add",
            "user_id=00000000-0000-0000-0000-000000000007&revision=0",
        ),
        (
            "/admin/slots/1/add",
            "user_id=00000000-0000-0000-0000-000000000008&revision=1",
        ),
        (
            "/admin/slots/1/move/00000000-0000-0000-0000-000000000008",
            "revision=2&direction=up",
        ),
        // The removal promotes member 8, the first waiter after the move.
        (
            "/admin/slots/1/remove/00000000-0000-0000-0000-000000000002",
            "revision=3",
        ),
    ] {
        let response = app.clone().oneshot(post(uri, body)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
    }
    let slot = db::find_slot(&pool, 1).await.unwrap().unwrap();
    assert!(!slot.player_ids().contains(&player(2)));
    assert!(slot.player_ids().contains(&player(8)));
    assert_eq!(slot.waitlist_ids(), vec![player(7)]);
    assert_eq!(slot.revision, 4);
}

/// Posts an admin add for game 1 with HTMX and the given language.
fn admin_add_request(member: u128, revision: i64, language: &str) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("/admin/slots/1/add")
        .header(
            header::COOKIE,
            "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
        )
        .header("x-hoopline-user", "00000000-0000-0000-0000-000000000001")
        .header(header::ACCEPT_LANGUAGE, language)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(format!(
            "user_id={}&revision={revision}",
            player(member)
        )))
        .unwrap()
}

#[tokio::test]
async fn admin_add_places_members_like_a_signup() {
    let pool = test_pool().await;
    // Game 1 has 6 players. One place and one waitlist place are free.
    sqlx::query("UPDATE slots SET max_players = 7, max_waitlist = 1 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let app = app_with_pool(pool.clone());
    let response = app
        .clone()
        .oneshot(admin_add_request(7, 0, "en"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response_body_string(response)
            .await
            .contains("Member added to the player list.")
    );
    let response = app
        .clone()
        .oneshot(admin_add_request(8, 1, "de"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response_body_string(response)
            .await
            .contains("Mitglied zur Warteliste hinzugefügt.")
    );
    let slot = db::find_slot(&pool, 1).await.unwrap().unwrap();
    assert_eq!(slot.player_ids().last(), Some(&player(7)));
    assert_eq!(slot.waitlist_ids(), vec![player(8)]);
    let lists: Vec<(String, String)> = sqlx::query_as(
        "SELECT kind, json_extract(details, '$.list') FROM activity_log ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        lists,
        [
            ("admin.added".into(), "players".into()),
            ("admin.added".into(), "waitlist".into())
        ]
    );

    // Both lists are full now.
    let before = booking_state(&pool).await;
    for (language, message) in [
        ("en", "slot and waitlist are already full"),
        ("de", "Spielerliste und Warteliste sind bereits voll."),
    ] {
        let response = app
            .clone()
            .oneshot(admin_add_request(9, 2, language))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{language}");
        assert!(
            response_body_string(response).await.contains(message),
            "{language}"
        );
    }
    // A form without JavaScript gets the same error.
    let response = app
        .oneshot(plain_post(
            "/admin/slots/1/add?as=00000000-0000-0000-0000-000000000001",
            "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
            Some("same-origin"),
            "user_id=00000000-0000-0000-0000-000000000009&revision=2",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(booking_state(&pool).await, before);
    assert_eq!(db::find_slot(&pool, 1).await.unwrap().unwrap().revision, 2);
    let activity: i64 = sqlx::query_scalar("SELECT count(*) FROM activity_log")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(activity, 2);
}

#[tokio::test]
async fn admin_add_after_the_start_places_like_a_signup() {
    let pool = test_pool().await;
    sqlx::query("UPDATE slots SET datetime = '2000-01-01T20:00:00Z', max_players = 7 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let app = app_with_pool(pool.clone());
    for (member, revision) in [(7, 0), (8, 1)] {
        let response = app
            .clone()
            .oneshot(admin_add_request(member, revision, "en"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{member}");
    }
    let slot = db::find_slot(&pool, 1).await.unwrap().unwrap();
    assert_eq!(slot.player_ids().last(), Some(&player(7)));
    assert_eq!(slot.waitlist_ids(), vec![player(8)]);
}

#[tokio::test]
async fn admin_game_edit_requires_booking_choice_and_rejects_stale_forms() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    let post = |body: &'static str| {
        Request::builder()
            .method("POST")
            .uri("/admin/slots/1/edit")
            .header(
                header::COOKIE,
                "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
            )
            .header("x-hoopline-user", "00000000-0000-0000-0000-000000000001")
            .header("hx-request", "true")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap()
    };
    let response = app
        .clone()
        .oneshot(post("date=2099-02-01&time=20%3A00&venue=New&revision=0"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let response = app
        .clone()
        .oneshot(post(
            "date=2099-02-01&time=20%3A00&venue=New&revision=0&bookings=keep",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let slot = db::find_slot(&pool, 1).await.unwrap().unwrap();
    assert_eq!(slot.venue, "New");
    assert_eq!(slot.players.len(), 6);
    assert!(slot.is_override);
    let response = app
        .oneshot(post(
            "date=2099-02-02&time=20%3A00&venue=Other&revision=0&bookings=clear",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        db::find_slot(&pool, 1)
            .await
            .unwrap()
            .unwrap()
            .players
            .len(),
        6
    );
}

#[tokio::test]
async fn game_edit_clear_and_noop_are_safe() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    let post = |body: &'static str| {
        Request::builder()
            .method("POST")
            .uri("/admin/slots/1/edit")
            .header(
                header::COOKIE,
                "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
            )
            .header("x-hoopline-user", "00000000-0000-0000-0000-000000000001")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap()
    };
    let slot = db::find_slot(&pool, 1).await.unwrap().unwrap();
    let noop = format!(
        "date={}&time=20%3A00&venue=Luisenschule&revision=0&bookings=clear",
        slot.edit_date()
    );
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/slots/1/edit")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
                )
                .header("x-hoopline-user", "00000000-0000-0000-0000-000000000001")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(noop))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        db::find_slot(&pool, 1)
            .await
            .unwrap()
            .unwrap()
            .players
            .len(),
        6
    );
    let response = app
        .oneshot(post(
            "date=2099-02-01&time=20%3A00&venue=New&revision=0&bookings=clear",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        db::find_slot(&pool, 1)
            .await
            .unwrap()
            .unwrap()
            .players
            .len(),
        0
    );
}

#[tokio::test]
async fn schedule_changes_require_admin_and_preserve_existing_games() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    let request = |cookie: &'static str, header_id: &'static str, body: &'static str| {
        Request::builder()
            .method("POST")
            .uri("/admin/schedule/1")
            .header(header::COOKIE, cookie)
            .header("x-hoopline-user", header_id)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap()
    };
    // Data migrations can change the seeded revision, so read it.
    let revision: i64 = sqlx::query_scalar("SELECT revision FROM slot_schedules WHERE id = 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let fields: &'static str = Box::leak(
        format!("weekday=2&time_local=21%3A00&venue=Other&max_players=12&max_waitlist=4&is_active=on&revision={revision}")
            .into_boxed_str(),
    );
    assert_eq!(
        app.clone()
            .oneshot(request(
                "user_id=00000000-0000-0000-0000-000000000002",
                "00000000-0000-0000-0000-000000000002",
                fields
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.clone()
            .oneshot(request(
                "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
                "00000000-0000-0000-0000-000000000002",
                fields
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        app.clone()
            .oneshot(request(
                "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
                "00000000-0000-0000-0000-000000000001",
                fields
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::SEE_OTHER
    );
    assert_eq!(
        app.oneshot(request(
            "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
            "00000000-0000-0000-0000-000000000001",
            fields
        ))
        .await
        .unwrap()
        .status(),
        StatusCode::CONFLICT
    );
    let game = db::find_slot(&pool, 1).await.unwrap().unwrap();
    assert_eq!(game.venue, "Luisenschule");
    assert_eq!(game.players.len(), 6);
}

#[tokio::test]
async fn schedule_length_carries_to_generated_games_and_shows_the_end_time() {
    use chrono::TimeZone;
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    let fields = "weekday=4&time_local=20%3A00&duration_minutes=105&venue=Length+court&max_players=12&max_waitlist=4&is_active=on";
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/schedule")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
                )
                .header("x-hoopline-user", "00000000-0000-0000-0000-000000000001")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(fields))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    // Tuesday 6 January 2099 opens that week, including Thursday 8 January.
    let now = chrono::Utc.with_ymd_and_hms(2099, 1, 6, 12, 0, 0).unwrap();
    db::create_upcoming_slots(&pool, now).await.unwrap();
    let (id, minutes): (i64, i64) =
        sqlx::query_as("SELECT id, duration_minutes FROM slots WHERE venue = 'Length court'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(minutes, 105);
    let page = app
        .oneshot(
            Request::builder()
                .uri("/slots")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000002",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body = response_body_string(page).await;
    let card = &body[body.find(&format!("id=\"slot-{id}\"")).unwrap()..];
    assert!(card.contains("Thu, 8 Jan 2099 · 20:00–21:45"), "{card}");
    // Existing games keep the default length of two hours.
    let fixture = &body[body.find("id=\"slot-1\"").unwrap()..];
    assert!(fixture.contains("Mon, 5 Jan 2099 · 20:00–22:00"));
}

#[tokio::test]
async fn schedule_times_are_zero_padded_and_duplicates_are_explained() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    let post = |uri: &str, body: String| {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header(
                header::COOKIE,
                "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
            )
            .header("x-hoopline-user", "00000000-0000-0000-0000-000000000001")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap()
    };
    let fields = |time: &str| {
        format!(
            "weekday=5&time_local={time}&venue=Early+court&max_players=12&max_waitlist=4&is_active=on"
        )
    };
    let response = app
        .clone()
        .oneshot(post("/admin/schedule", fields("9%3A05")))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let time: String =
        sqlx::query_scalar("SELECT time_local FROM slot_schedules WHERE venue = 'Early court'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(time, "09:05");

    for time in ["24%3A00", "9%3A5x", "09%3A05%3A00"] {
        let response = app
            .clone()
            .oneshot(post("/admin/schedule", fields(time)))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{time}");
        assert!(
            response_body_string(response)
                .await
                .contains("Check the weekday, time"),
            "{time}"
        );
    }

    let duplicate = "A recurring game with this day, time and location already exists.";
    let response = app
        .clone()
        .oneshot(post("/admin/schedule", fields("09%3A05")))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(response_body_string(response).await.contains(duplicate));

    let revision: i64 = sqlx::query_scalar("SELECT revision FROM slot_schedules WHERE id = 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut request = post(
        "/admin/schedule/1",
        format!("{}&revision={revision}", fields("9%3A05")),
    );
    request
        .headers_mut()
        .insert(header::ACCEPT_LANGUAGE, "de".parse().unwrap());
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(response_body_string(response).await.contains(
        "Ein regelmäßiges Spiel mit diesem Tag, dieser Uhrzeit und diesem Ort gibt es schon."
    ));
    let schedules: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM slot_schedules WHERE time_local = '09:05' AND venue = 'Early court'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(schedules, 1);
}

#[tokio::test]
async fn generation_opens_the_example_week_at_sunday_release() {
    use chrono::TimeZone;
    let pool = test_pool().await;
    let before = chrono::Utc
        .with_ymd_and_hms(2026, 11, 8, 17, 59, 59)
        .unwrap();
    db::create_upcoming_slots(&pool, before).await.unwrap();
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM slots WHERE occurrence_date >= '2026-11-16' AND occurrence_date <= '2026-11-22'")
        .fetch_one(&pool).await.unwrap();
    assert_eq!(count, 0);
    db::create_upcoming_slots(&pool, before + chrono::Duration::seconds(1))
        .await
        .unwrap();
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM slots WHERE occurrence_date >= '2026-11-16' AND occurrence_date <= '2026-11-22'")
        .fetch_one(&pool).await.unwrap();
    assert_eq!(count, 3);
}

#[tokio::test]
async fn moved_generated_game_is_not_recreated_by_renewal() {
    let pool = test_pool().await;
    let now = chrono::Utc::now();
    db::create_upcoming_slots(&pool, now).await.unwrap();
    let id: i64 = sqlx::query_scalar(
        "SELECT id FROM slots WHERE schedule_id IS NOT NULL ORDER BY datetime LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let slot = db::find_slot(&pool, id).await.unwrap().unwrap();
    let body = format!(
        "date={}&time={}&venue=Moved+court&revision={}",
        slot.edit_date(),
        slot.edit_time().replace(':', "%3A"),
        slot.revision
    );
    let response = app_with_pool(pool.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/admin/slots/{id}/edit"))
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
                )
                .header("x-hoopline-user", "00000000-0000-0000-0000-000000000001")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(db::create_upcoming_slots(&pool, now).await.unwrap(), 0);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM slots WHERE schedule_id = (SELECT schedule_id FROM slots WHERE id = ?) AND occurrence_date = (SELECT occurrence_date FROM slots WHERE id = ?)")
        .bind(id).bind(id).fetch_one(&pool).await.unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn conflicting_game_edit_keeps_all_bookings_and_original_location() {
    let pool = test_pool().await;
    let other = db::find_slot(&pool, 2).await.unwrap().unwrap();
    let body = format!(
        "date={}&time={}&venue={}&revision=0&bookings=clear",
        other.edit_date(),
        other.edit_time().replace(':', "%3A"),
        other.venue
    );
    let response = app_with_pool(pool.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/slots/1/edit")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
                )
                .header("x-hoopline-user", "00000000-0000-0000-0000-000000000001")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(
        response_body_string(response)
            .await
            .contains("already exists")
    );
    let slot = db::find_slot(&pool, 1).await.unwrap().unwrap();
    assert_eq!(slot.venue, "Luisenschule");
    assert_eq!(slot.players.len(), 6);
    assert_eq!(slot.revision, 0);
}

#[tokio::test]
async fn release_time_rejects_stale_and_ambiguous_settings() {
    let pool = test_pool().await;
    let app = app_with_pool(pool);
    let request = |body: &'static str| {
        Request::builder()
            .method("POST")
            .uri("/admin/release-time")
            .header(
                header::COOKIE,
                "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
            )
            .header("x-hoopline-user", "00000000-0000-0000-0000-000000000001")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap()
    };
    assert_eq!(
        app.clone()
            .oneshot(request("sunday_release_time=02%3A30&revision=0"))
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        app.clone()
            .oneshot(request("sunday_release_time=20%3A00&revision=0"))
            .await
            .unwrap()
            .status(),
        StatusCode::SEE_OTHER
    );
    assert_eq!(
        app.oneshot(request("sunday_release_time=21%3A00&revision=0"))
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn manual_generation_reports_conflicting_linked_game() {
    let pool = test_pool().await;
    db::create_upcoming_slots(&pool, chrono::Utc::now())
        .await
        .unwrap();
    let row = sqlx::query("SELECT id, datetime, venue, schedule_id FROM slots WHERE schedule_id IS NOT NULL ORDER BY datetime LIMIT 1")
        .fetch_one(&pool).await.unwrap();
    let id: i64 = row.get("id");
    let datetime: String = row.get("datetime");
    let venue: String = row.get("venue");
    let schedule: i64 = row.get("schedule_id");
    let other: i64 = sqlx::query_scalar("SELECT id FROM slot_schedules WHERE id != ? LIMIT 1")
        .bind(schedule)
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM slots WHERE id = ?")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO slots (datetime, venue, schedule_id, occurrence_date) VALUES (?, ?, ?, '2090-01-01')")
        .bind(datetime).bind(venue).bind(other).execute(&pool).await.unwrap();
    let app = app_with_pool(pool);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/slots/generate?as=00000000-0000-0000-0000-000000000001")
                .header("sec-fetch-site", "same-origin")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
                )
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let location = response.headers()[header::LOCATION].to_str().unwrap();
    assert!(location.contains("skipped=duplicate%2C"), "{location}");
    let page = schedule_after_redirect(&app, location).await;
    assert!(
        page.contains("another game uses this time and location"),
        "{page}"
    );
}

/// Follows the redirect after "Generate open games" and returns the schedule page.
async fn schedule_after_redirect(app: &axum::Router, location: &str) -> String {
    let path = location.split('#').next().unwrap();
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(path)
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    response_body_string(response).await
}

#[tokio::test]
async fn get_root_returns_ok_and_body() {
    let pool = test_pool().await;
    let app = app_with_pool(pool);

    let response = app
        .oneshot(
            Request::builder()
                .uri("/")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000002",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = response_body_string(response).await;
    assert!(body.contains("Hoopline"));
    assert!(body.contains("Luisenschule"));
    assert!(body.contains("Alex"));
    assert!(body.contains("20:00"));
    assert!(body.contains("Week of"));
    assert!(!body.contains("Berlin local time"));
    assert!(!body.contains(">You<"));
    assert_eq!(body.matches("data-testid=\"slot-card\"").count(), 3);
    assert_eq!(body.matches("data-testid=\"player-row\"").count(), 19);
    assert_eq!(body.matches("data-testid=\"waitlist-row\"").count(), 0);
    assert!(body.contains("slot-grid"));
    assert!(body.contains("roster"));
}

#[tokio::test]
async fn get_slots_returns_seeded_data() {
    let pool = test_pool().await;
    let app = app_with_pool(pool);

    let response = app
        .oneshot(
            Request::builder()
                .uri("/slots")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000002",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = response_body_string(response).await;
    assert!(body.contains("Ceci"));
    assert!(body.contains("Jamal"));
    assert!(body.contains("id=\"slots-content\""));
    assert!(body.contains("refresh-slots from:body"));
    assert!(body.contains("roster-list"));
}

#[tokio::test]
async fn get_slots_fragment_reflects_selected_user_from_cookie() {
    let pool = test_pool().await;
    let app = app_with_pool(pool);

    let response = app
        .oneshot(
            Request::builder()
                .uri("/slots/fragment")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000001",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = response_body_string(response).await;
    assert!(body.contains("identity-name\" title=\"Alex\">Alex"));
    assert!(body.contains("Cancel"));
}

#[tokio::test]
async fn get_healthz_returns_ok() {
    let pool = test_pool().await;
    let app = app_with_pool(pool);

    let response = app
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body();
    let bytes = body.collect().await.unwrap().to_bytes();
    assert_eq!(bytes.as_ref(), b"ok");
}

#[tokio::test]
async fn healthz_fails_when_the_database_does_not_answer() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    pool.close().await;

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response_body_string(response).await, "database unavailable");

    // Pages fail with the generic message. The cause goes to standard error.
    let response = app_with_pool(pool)
        .oneshot(
            Request::builder()
                .uri("/slots?secret=1")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000002",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

#[tokio::test]
async fn all_responses_forbid_framing() {
    let app = app_with_pool(test_pool().await);
    for uri in ["/", "/healthz", "/assets/app.css", "/missing"] {
        let response = app
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.headers()[header::X_FRAME_OPTIONS], "DENY", "{uri}");
        assert_eq!(
            response.headers()[header::CONTENT_SECURITY_POLICY],
            "frame-ancestors 'none'",
            "{uri}"
        );
    }
}

#[tokio::test]
async fn get_users_returns_selector_fragment() {
    let pool = test_pool().await;
    let app = app_with_pool(pool);

    let response = app
        .oneshot(
            Request::builder()
                .uri("/users")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = response_body_string(response).await;
    assert!(body.contains("id=\"name-step\""));
    assert!(body.contains("Alex"));
    assert!(body.contains("Jamali"));
    assert!(!body.contains("Admin mode"));
}

#[tokio::test]
async fn post_users_select_sets_cookie_and_persists_identity() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/users/select")
                .header("sec-fetch-site", "same-origin")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(
                    "selected_user_id=00000000-0000-0000-0000-000000000002",
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(response.headers()[header::LOCATION], "/slots");
    let set_cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(set_cookie.contains("user_id=00000000-0000-0000-0000-000000000002"));
    assert!(set_cookie.contains("Max-Age=31536000"));
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Lax"));

    let cookie_pair = set_cookie.split(';').next().unwrap().to_string();
    let response = app
        .oneshot(
            Request::builder()
                .uri("/")
                .header(header::COOKIE, cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = response_body_string(response).await;
    assert!(body.contains("identity-name\" title=\"Ben\">Ben"));
}

#[tokio::test]
async fn get_users_shows_admin_tools_for_admin_cookie() {
    let pool = test_pool().await;
    let app = app_with_pool(pool);

    let response = app
        .oneshot(
            Request::builder()
                .uri("/users")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = response_body_string(response).await;
    assert!(!body.contains("Admin tools"));
}

#[tokio::test]
async fn post_users_select_creates_user_when_missing() {
    let pool = test_pool().await;
    let app = app_with_pool(pool);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/users/select")
                .header("sec-fetch-site", "same-origin")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("new_user_name=Taylor"))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let set_cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let cookie_pair = set_cookie.split(';').next().unwrap().to_string();
    let response = app
        .oneshot(
            Request::builder()
                .uri("/users")
                .header(header::COOKIE, cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response_body_string(response).await;
    assert!(body.contains("Taylor"));
}

#[tokio::test]
async fn post_slots_signup_adds_player_and_highlights_current_user() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/slots/3/signup")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000006",
                )
                .header("x-hoopline-user", "00000000-0000-0000-0000-000000000006")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = response_body_string(response).await;
    assert!(body.contains("id=\"slot-3\""));
    assert!(body.contains("Farid"));
    assert!(body.contains("current-player"));
    assert!(body.contains("Booking saved. Confirmed 🏀."));
    assert!(!body.contains(">You<"));

    let booking =
        sqlx::query("SELECT is_waitlist, position FROM bookings WHERE slot_id = ? AND user_id = ?")
            .bind(3_i64)
            .bind(player(6))
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(booking.get::<i64, _>("is_waitlist"), 0);
    assert_eq!(booking.get::<i64, _>("position"), 6);
}

#[tokio::test]
async fn post_slots_cancel_promotes_waitlist_after_player_cancel() {
    let pool = test_pool().await;
    sqlx::query("UPDATE slots SET max_players = ? WHERE id = ?")
        .bind(6_i64)
        .bind(1_i64)
        .execute(&pool)
        .await
        .unwrap();
    insert_waitlist_booking(&pool, 1, 7, 1).await;
    insert_waitlist_booking(&pool, 1, 8, 2).await;
    let app = app_with_pool(pool.clone());

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/slots/1/cancel")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000002",
                )
                .header("x-hoopline-user", "00000000-0000-0000-0000-000000000002")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);

    let cancelled_count: i64 =
        sqlx::query("SELECT COUNT(*) as count FROM bookings WHERE slot_id = ? AND user_id = ?")
            .bind(1_i64)
            .bind(player(2))
            .fetch_one(&pool)
            .await
            .unwrap()
            .get("count");
    assert_eq!(cancelled_count, 0);

    let promoted_booking =
        sqlx::query("SELECT is_waitlist, position FROM bookings WHERE slot_id = ? AND user_id = ?")
            .bind(1_i64)
            .bind(player(7))
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(promoted_booking.get::<i64, _>("is_waitlist"), 0);
    assert_eq!(promoted_booking.get::<i64, _>("position"), 6);

    let shifted_waitlist =
        sqlx::query("SELECT is_waitlist, position FROM bookings WHERE slot_id = ? AND user_id = ?")
            .bind(1_i64)
            .bind(player(8))
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(shifted_waitlist.get::<i64, _>("is_waitlist"), 1);
    assert_eq!(shifted_waitlist.get::<i64, _>("position"), 1);
}

#[tokio::test]
async fn post_slots_cancel_shifts_waitlist_after_waitlist_cancel() {
    let pool = test_pool().await;
    sqlx::query("UPDATE slots SET max_players = ? WHERE id = ?")
        .bind(5_i64)
        .bind(3_i64)
        .execute(&pool)
        .await
        .unwrap();
    insert_waitlist_booking(&pool, 3, 3, 1).await;
    insert_waitlist_booking(&pool, 3, 4, 2).await;
    insert_waitlist_booking(&pool, 3, 5, 3).await;
    let app = app_with_pool(pool.clone());

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/slots/3/cancel")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000004",
                )
                .header("x-hoopline-user", "00000000-0000-0000-0000-000000000004")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);

    let cancelled_count: i64 =
        sqlx::query("SELECT COUNT(*) as count FROM bookings WHERE slot_id = ? AND user_id = ?")
            .bind(3_i64)
            .bind(player(4))
            .fetch_one(&pool)
            .await
            .unwrap()
            .get("count");
    assert_eq!(cancelled_count, 0);

    let shifted_waitlist =
        sqlx::query("SELECT is_waitlist, position FROM bookings WHERE slot_id = ? AND user_id = ?")
            .bind(3_i64)
            .bind(player(5))
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(shifted_waitlist.get::<i64, _>("is_waitlist"), 1);
    assert_eq!(shifted_waitlist.get::<i64, _>("position"), 2);
}

#[tokio::test]
async fn post_admin_remove_rejects_non_admin() {
    let pool = test_pool().await;
    let app = app_with_pool(pool);

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/slots/1/remove/00000000-0000-0000-0000-000000000002")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000002",
                )
                .header("x-hoopline-user", "00000000-0000-0000-0000-000000000002")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn post_admin_remove_triggers_waitlist_promotion() {
    let pool = test_pool().await;
    sqlx::query("UPDATE slots SET max_players = ? WHERE id = ?")
        .bind(6_i64)
        .bind(1_i64)
        .execute(&pool)
        .await
        .unwrap();
    insert_waitlist_booking(&pool, 1, 7, 1).await;
    let app = app_with_pool(pool.clone());

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/slots/1/remove/00000000-0000-0000-0000-000000000002")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
                )
                .header("x-hoopline-user", "00000000-0000-0000-0000-000000000001")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("revision=0"))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = response_body_string(response).await;
    assert!(body.contains("Remove"));
    assert!(body.contains("aria-label=\"Remove "), "{body}");

    let removed_count: i64 =
        sqlx::query("SELECT COUNT(*) as count FROM bookings WHERE slot_id = ? AND user_id = ?")
            .bind(1_i64)
            .bind(player(2))
            .fetch_one(&pool)
            .await
            .unwrap()
            .get("count");
    assert_eq!(removed_count, 0);

    let promoted_booking =
        sqlx::query("SELECT is_waitlist, position FROM bookings WHERE slot_id = ? AND user_id = ?")
            .bind(1_i64)
            .bind(player(7))
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(promoted_booking.get::<i64, _>("is_waitlist"), 0);
    assert_eq!(promoted_booking.get::<i64, _>("position"), 6);
}

#[tokio::test]
async fn post_admin_generate_slots_rejects_non_admin() {
    let pool = test_pool().await;
    let app = app_with_pool(pool);

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/slots/generate")
                .header("sec-fetch-site", "same-origin")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000002",
                )
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("user_id=00000000-0000-0000-0000-000000000002"))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn post_admin_generate_slots_rejects_a_stale_page_member() {
    let pool = test_pool().await;
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM slots")
        .fetch_one(&pool)
        .await
        .unwrap();
    for query in [
        "?as=00000000-0000-0000-0000-000000000002",
        "?as=",
        "",
        "?as=not-an-id",
        "?user_id=00000000-0000-0000-0000-000000000001",
    ] {
        let response = app_with_pool(pool.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/admin/slots/generate{query}"))
                    .header("sec-fetch-site", "same-origin")
                    .header(
                        header::COOKIE,
                        "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
                    )
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    // The old hidden field no longer counts as the displayed member.
                    .body(Body::from("user_id=00000000-0000-0000-0000-000000000001"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT, "{query}");
    }
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM slots")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(after, before);
}

async fn generate_with_headers(pool: &sqlx::SqlitePool, headers: &[(&str, &str)]) -> StatusCode {
    let mut request = Request::builder()
        .method("POST")
        .uri("/admin/slots/generate?as=00000000-0000-0000-0000-000000000001")
        .header(
            header::COOKIE,
            "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
        )
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    app_with_pool(pool.clone())
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn generate_rejects_cross_site_and_unmarked_posts() {
    let pool = test_pool().await;
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM slots")
        .fetch_one(&pool)
        .await
        .unwrap();
    for headers in [
        &[("sec-fetch-site", "cross-site")][..],
        // Another app on the same registrable domain, such as another *.hostim.app app.
        &[("sec-fetch-site", "same-site")][..],
        &[("sec-fetch-site", "none")][..],
        // A same-origin Origin does not override a cross-site Sec-Fetch-Site.
        &[
            ("sec-fetch-site", "cross-site"),
            ("host", "hoopline.test"),
            ("origin", "https://hoopline.test"),
        ][..],
        &[
            ("host", "hoopline.test"),
            ("origin", "https://other.hostim.app"),
        ][..],
        &[("host", "hoopline.test"), ("origin", "null")][..],
        &[("host", "hoopline.test")][..],
        &[][..],
    ] {
        assert_eq!(
            generate_with_headers(&pool, headers).await,
            StatusCode::FORBIDDEN,
            "{headers:?}"
        );
    }
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM slots")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(after, before);
}

#[tokio::test]
async fn generate_accepts_same_origin_posts() {
    let pool = test_pool().await;
    for headers in [
        &[("sec-fetch-site", "same-origin")][..],
        // Older browsers without Fetch Metadata: Origin must match Host.
        &[
            ("host", "hoopline.test"),
            ("origin", "https://hoopline.test"),
        ][..],
        &[
            ("host", "localhost:5050"),
            ("origin", "http://localhost:5050"),
        ][..],
    ] {
        assert_eq!(
            generate_with_headers(&pool, headers).await,
            StatusCode::SEE_OTHER,
            "{headers:?}"
        );
    }
}

#[tokio::test]
async fn generate_button_is_on_the_schedule_page_not_the_overview() {
    let pool = test_pool().await;
    let app = app_with_pool(pool);
    let get = |uri: &'static str| {
        Request::builder()
            .uri(uri)
            .header(
                header::COOKIE,
                "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
            )
            .body(Body::empty())
            .unwrap()
    };
    let overview = response_body_string(app.clone().oneshot(get("/slots")).await.unwrap()).await;
    assert!(overview.contains("Admin mode"), "{overview}");
    assert!(!overview.contains("/admin/slots/generate"), "{overview}");
    assert!(!overview.contains("Generate open games"), "{overview}");
    let fragment =
        response_body_string(app.clone().oneshot(get("/slots/fragment")).await.unwrap()).await;
    assert!(!fragment.contains("/admin/slots/generate"), "{fragment}");
    let schedule = response_body_string(app.oneshot(get("/admin/schedule")).await.unwrap()).await;
    assert!(
        schedule.contains("action=\"/admin/slots/generate?as=00000000-0000-0000-0000-000000000001\" method=\"post\""),
        "{schedule}"
    );
}

#[tokio::test]
async fn post_admin_generate_slots_creates_future_slots() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());

    let before_count: i64 = sqlx::query("SELECT COUNT(*) as count FROM slots")
        .fetch_one(&pool)
        .await
        .unwrap()
        .get("count");

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/slots/generate?as=00000000-0000-0000-0000-000000000001")
                .header("sec-fetch-site", "same-origin")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
                )
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    // A 303 redirect keeps a reload from posting again. The page shows the report.
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let location = response.headers()[header::LOCATION].to_str().unwrap();
    assert!(
        location.starts_with("/admin/schedule?created=")
            && location.ends_with("#generation-result"),
        "{location}"
    );
    let body = schedule_after_redirect(&app, location).await;
    assert!(body.contains("id=\"schedule-title\""), "{body}");
    assert!(body.contains("id=\"generation-result\""), "{body}");
    assert!(body.contains("Created "), "{body}");

    let after_count: i64 = sqlx::query("SELECT COUNT(*) as count FROM slots")
        .fetch_one(&pool)
        .await
        .unwrap()
        .get("count");
    assert!(after_count > before_count);
}

#[tokio::test]
async fn games_remain_visible_until_the_next_berlin_day() {
    use chrono::TimeZone;
    let pool = test_pool().await;
    sqlx::query("UPDATE slots SET datetime = '2030-03-26T19:00:00Z' WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    // 20:00 Berlin: show the game at its start and through 23:59:59.
    for now in [
        chrono::Utc.with_ymd_and_hms(2030, 3, 26, 19, 0, 0).unwrap(),
        chrono::Utc
            .with_ymd_and_hms(2030, 3, 26, 22, 59, 59)
            .unwrap(),
    ] {
        assert!(
            db::list_slots_at(&pool, now)
                .await
                .unwrap()
                .iter()
                .any(|slot| slot.id == 1)
        );
    }
    let midnight = chrono::Utc.with_ymd_and_hms(2030, 3, 26, 23, 0, 0).unwrap();
    assert!(
        !db::list_slots_at(&pool, midnight)
            .await
            .unwrap()
            .iter()
            .any(|slot| slot.id == 1)
    );
}

#[tokio::test]
async fn past_slots_are_hidden_and_reject_direct_signup() {
    let pool = test_pool().await;
    sqlx::query("UPDATE slots SET datetime = '2000-01-01T20:00:00Z' WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let app = app_with_pool(pool.clone());
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000002",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let body = response_body_string(response).await;
    assert!(!body.contains("id=\"slot-1\""));
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/slots/1/signup")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000007",
                )
                .header("x-hoopline-user", "00000000-0000-0000-0000-000000000007")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(
        response_body_string(response)
            .await
            .contains("This slot has started")
    );
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM bookings WHERE slot_id = 1 AND user_id = x'00000000000000000000000000000007'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn rendered_capacity_status_and_cancellation_match_database() {
    let pool = test_pool().await;
    sqlx::query("UPDATE slots SET max_players = 6, max_waitlist = 1 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let app = app_with_pool(pool);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/slots/1/signup")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000007",
                )
                .header("x-hoopline-user", "00000000-0000-0000-0000-000000000007")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body = response_body_string(response).await;
    assert!(body.contains("capacity-bar is-full"));
    assert!(body.contains("width: 100%"));
    assert!(body.contains("Booking saved. Waitlist #1."));
    assert!(body.contains("hx-confirm="));
    assert!(body.contains("hx-sync=\"body:drop\""));
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/slots/1/cancel")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000007",
                )
                .header("x-hoopline-user", "00000000-0000-0000-0000-000000000007")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body = response_body_string(response).await;
    assert!(body.contains("Booking cancelled"));
    assert!(body.contains("Join Waitlist"));
    assert!(body.contains("Full · waitlist 0/1"));
}

#[tokio::test]
async fn identity_selection_requires_an_existing_id() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    for (id, expected) in [
        (2, StatusCode::SEE_OTHER),
        (999_999, StatusCode::BAD_REQUEST),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/users/select")
                    .header("sec-fetch-site", "same-origin")
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!("selected_user_id={}", player(id))))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 10);
    let response = app
        .oneshot(
            Request::builder()
                .uri("/users")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000002",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body = response_body_string(response).await;
    assert!(body.contains("Log out"));
    assert!(!body.contains("Change name"));
    assert!(!body.contains("id=\"existing-user\""));
    assert!(!body.contains("id=\"new-member\""));
}

#[tokio::test]
async fn new_name_validation_and_empty_state_are_clear() {
    let pool = test_pool().await;
    sqlx::query("UPDATE slots SET datetime = '2000-01-01T20:00:00Z'")
        .execute(&pool)
        .await
        .unwrap();
    let app = app_with_pool(pool);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000002",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        response_body_string(response)
            .await
            .contains("No upcoming slots")
    );
    for name in [" ".to_string(), "x".repeat(65)] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/users/select")
                    .header("sec-fetch-site", "same-origin")
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!("new_user_name={name}")))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn new_names_with_invisible_characters_are_rejected() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    // Each request uses its own client address, so the rate limit does not apply.
    let client = std::sync::atomic::AtomicU8::new(1);
    let select = |name: &str| {
        let address = client.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Request::builder()
            .method("POST")
            .uri("/users/select")
            .header("sec-fetch-site", "same-origin")
            .header("x-forwarded-for", format!("192.0.2.{address}"))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(format!("new_user_name={name}")))
            .unwrap()
    };
    // Tab, soft hyphen, zero-width space, right-to-left override, word joiner,
    // left-to-right isolate, and byte order mark.
    for name in [
        "Ann%09Lee",
        "Ann%C2%ADLee",
        "Ann%E2%80%8B",
        "%E2%80%AEAnn",
        "Ann%E2%81%A0Lee",
        "%E2%81%A6Ann",
        "Ann%EF%BB%BF",
    ] {
        let response = app.clone().oneshot(select(name)).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{name}");
        assert!(
            response_body_string(response)
                .await
                .contains("Do not use invisible characters."),
            "{name}"
        );
    }
    let members: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(members, 10);
    let response = app.oneshot(select("Zo%C3%AB+M%C3%BCller")).await.unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn file_database_serializes_simultaneous_signups_without_overbooking() {
    let directory = tempfile::tempdir().unwrap();
    let database_url = format!(
        "sqlite://{}",
        directory.path().join("bookings.db").display()
    );
    let pool = db::init_pool(&database_url).await.unwrap();
    sqlx::query("INSERT INTO slots (id, datetime, venue, max_players, max_waitlist) VALUES (1, '2099-01-05T19:00:00Z', 'Test court', 2, 3)")
        .execute(&pool).await.unwrap();
    let mut users = Vec::new();
    for number in 0..20 {
        users.push(
            db::create_user(&pool, &format!("Concurrent {number}"))
                .await
                .unwrap()
                .id,
        );
    }
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(users.len()));
    let mut tasks = tokio::task::JoinSet::new();
    for user_id in users {
        let pool = pool.clone();
        let barrier = barrier.clone();
        tasks.spawn(async move {
            barrier.wait().await;
            db::signup_for_slot(&pool, 1, user_id).await.unwrap()
        });
    }
    let mut players = 0;
    let mut waiting = 0;
    let mut full = 0;
    while let Some(result) = tasks.join_next().await {
        match result.unwrap() {
            db::SignupOutcome::AddedPlayer => players += 1,
            db::SignupOutcome::AddedWaitlist => waiting += 1,
            db::SignupOutcome::Full => full += 1,
            outcome => panic!("unexpected signup result: {outcome:?}"),
        }
    }
    assert_eq!((players, waiting, full), (2, 3, 15));
    let rows = sqlx::query("SELECT is_waitlist, position FROM bookings WHERE slot_id = 1 ORDER BY is_waitlist, position")
        .fetch_all(&pool).await.unwrap();
    let positions: Vec<(i64, i64)> = rows
        .iter()
        .map(|row| (row.get("is_waitlist"), row.get("position")))
        .collect();
    assert_eq!(positions, [(0, 1), (0, 2), (1, 1), (1, 2), (1, 3)]);
    pool.close().await;
    let pool = db::init_pool(&database_url).await.unwrap();
    assert_eq!(
        db::find_slot(&pool, 1)
            .await
            .unwrap()
            .unwrap()
            .players
            .len(),
        2
    );
    pool.close().await;
}

#[tokio::test]
async fn overview_requires_a_valid_remembered_identity() {
    let app = app_with_pool(test_pool().await);
    for uri in ["/", "/slots"] {
        for cookie in [
            "",
            "user_id=invalid",
            "user_id=00000000-0000-0000-0000-0000000f423f",
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(uri)
                        .header(header::COOKIE, cookie)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let body = response_body_string(response).await;
            assert!(body.contains("Choose your name to see the next games"));
            assert!(body.contains("role=\"combobox\""));
            assert!(body.contains("role=\"listbox\""));
            assert!(!body.contains("id=\"slots-content\""));
            assert!(!body.contains("data-testid=\"slot-card\""));
        }
    }
    let response = app
        .oneshot(
            Request::builder()
                .uri("/slots/fragment")
                .header("hx-request", "true")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["hx-redirect"], "/");
    assert_eq!(response_body_string(response).await, "");
}

#[tokio::test]
async fn htmx_name_selection_uses_full_page_redirect_and_persistent_cookie() {
    let app = app_with_pool(test_pool().await);
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/users/select")
                .header("sec-fetch-site", "same-origin")
                .header("hx-request", "true")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(
                    "selected_user_id=00000000-0000-0000-0000-000000000002",
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["hx-redirect"], "/slots");
    let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.contains("user_id=00000000-0000-0000-0000-000000000002; Path=/; Max-Age=31536000; HttpOnly; SameSite=Lax"));
}

#[tokio::test]
async fn logout_clears_identity_without_removing_bookings() {
    let pool = test_pool().await;
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM bookings")
        .fetch_one(&pool)
        .await
        .unwrap();
    let app = app_with_pool(pool.clone());
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/users/logout")
                .header("sec-fetch-site", "same-origin")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000002",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(response.headers()[header::LOCATION], "/");
    let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.starts_with("user_id=; Path=/; Max-Age=0;"));
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM bookings")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(before, after);
    let response = app
        .oneshot(
            Request::builder()
                .uri("/slots")
                .header(header::COOKIE, "user_id=")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        !response_body_string(response)
            .await
            .contains("id=\"slots-content\"")
    );
}

#[tokio::test]
async fn explicit_selection_uses_id_when_legacy_names_differ_only_in_case() {
    let pool = test_pool().await;
    let id: Uuid =
        sqlx::query_scalar("INSERT INTO users (id, name) VALUES (x'0000000000000000000000000000000b', 'ben') RETURNING id")
            .fetch_one(&pool)
            .await
            .unwrap();
    let app = app_with_pool(pool);
    for (selected_id, name) in [(player(2), "Ben"), (id, "ben")] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/users/select")
                    .header("sec-fetch-site", "same-origin")
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!(
                        "selected_user_id={selected_id}&existing_user_name={name}"
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert!(
            response.headers()[header::SET_COOKIE]
                .to_str()
                .unwrap()
                .starts_with(&format!("user_id={selected_id};"))
        );
    }
}

#[tokio::test]
async fn typed_name_without_an_explicit_selection_cannot_choose_an_account() {
    let pool = test_pool().await;
    sqlx::query("INSERT INTO users (id, name) VALUES (x'0000000000000000000000000000000b', 'ben')")
        .execute(&pool)
        .await
        .unwrap();
    for form in [
        "existing_user_name=Ben",
        "existing_user_name=ben",
        "existing_user_name=BEN",
        "existing_user_name=Alex",
        "new_user_name=Ben",
        "new_user_name=ben",
        "new_user_name=BEN",
    ] {
        let response = app_with_pool(pool.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/users/select")
                    .header("sec-fetch-site", "same-origin")
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(form))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(!response.headers().contains_key(header::SET_COOKIE));
    }
}

async fn booking_state(pool: &sqlx::SqlitePool) -> Vec<(i64, Uuid, i64, i64)> {
    sqlx::query("SELECT slot_id, user_id, position, is_waitlist FROM bookings ORDER BY id")
        .fetch_all(pool)
        .await
        .unwrap()
        .iter()
        .map(|row| {
            (
                row.get("slot_id"),
                row.get("user_id"),
                row.get("position"),
                row.get("is_waitlist"),
            )
        })
        .collect()
}

#[tokio::test]
async fn stale_displayed_identity_cannot_change_bookings_or_generate_slots() {
    let pool = test_pool().await;
    insert_waitlist_booking(&pool, 3, 4, 1).await;
    let app = app_with_pool(pool.clone());
    let before = booking_state(&pool).await;
    let slots_before: i64 = sqlx::query_scalar("SELECT count(*) FROM slots")
        .fetch_one(&pool)
        .await
        .unwrap();
    for (uri, cookie, displayed_id) in [
        (
            "/slots/3/signup",
            "user_id=00000000-0000-0000-0000-000000000006",
            "7",
        ),
        (
            "/slots/1/cancel",
            "user_id=00000000-0000-0000-0000-000000000002",
            "00000000-0000-0000-0000-000000000001",
        ),
        (
            "/admin/slots/1/remove/00000000-0000-0000-0000-000000000002",
            "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
            "00000000-0000-0000-0000-000000000002",
        ),
        (
            "/admin/slots/3/move/00000000-0000-0000-0000-000000000004",
            "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
            "00000000-0000-0000-0000-000000000002",
        ),
        (
            "/admin/slots/generate",
            "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
            "00000000-0000-0000-0000-000000000002",
        ),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header(header::COOKIE, cookie)
                    .header("x-hoopline-user", displayed_id)
                    .header("sec-fetch-site", "same-origin")
                    // A plain form post sends the displayed ID as a field.
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!("user_id={displayed_id}")))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT, "{uri}");
        assert!(
            response_body_string(response)
                .await
                .contains("Your selected name changed")
        );
        assert_eq!(booking_state(&pool).await, before, "{uri}");
        let slots_after: i64 = sqlx::query_scalar("SELECT count(*) FROM slots")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(slots_after, slots_before);
    }
}

#[tokio::test]
async fn missing_or_invalid_displayed_identity_cannot_modify_bookings() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    let before = booking_state(&pool).await;
    for displayed in [None, Some(""), Some("not-an-id"), Some("999999")] {
        for (uri, cookie) in [
            (
                "/slots/3/signup",
                "user_id=00000000-0000-0000-0000-000000000006",
            ),
            (
                "/slots/3/cancel",
                "user_id=00000000-0000-0000-0000-000000000006",
            ),
            (
                "/admin/slots/1/remove/00000000-0000-0000-0000-000000000002",
                "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
            ),
            (
                "/admin/slots/3/move/00000000-0000-0000-0000-000000000004",
                "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
            ),
            (
                "/admin/slots/generate",
                "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session",
            ),
        ] {
            let mut request = Request::builder()
                .method("POST")
                .uri(uri)
                .header(header::COOKIE, cookie)
                .header("sec-fetch-site", "same-origin")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
            let mut body = String::new();
            if let Some(id) = displayed {
                request = request.header("x-hoopline-user", id);
                body = format!("user_id={id}");
            }
            let response = app
                .clone()
                .oneshot(request.body(Body::from(body)).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::CONFLICT);
            assert_eq!(booking_state(&pool).await, before);
        }
    }
}

#[tokio::test]
async fn logged_out_or_deleted_cookie_cannot_act_on_a_remembered_page() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    let before = booking_state(&pool).await;
    for cookie in [
        "",
        "user_id=",
        "user_id=invalid",
        "user_id=00000000-0000-0000-0000-0000000f423f",
    ] {
        for uri in ["/slots/3/signup", "/slots/3/cancel"] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(uri)
                        .header(header::COOKIE, cookie)
                        .header("x-hoopline-user", "00000000-0000-0000-0000-000000000006")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::CONFLICT);
            assert_eq!(booking_state(&pool).await, before);
        }
    }
}

/// Builds a plain form post, as a browser sends it without JavaScript.
///
/// Each request uses its own client address, so the per-IP rate limits do not apply.
fn plain_post(uri: &str, cookie: &str, site: Option<&str>, body: &str) -> Request<Body> {
    static CLIENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let client = CLIENT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut request = Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::COOKIE, cookie)
        .header(
            "x-forwarded-for",
            format!("10.9.{}.{}", client / 250, client % 250 + 1),
        )
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    if let Some(site) = site {
        request = request.header("sec-fetch-site", site);
    }
    request.body(Body::from(body.to_owned())).unwrap()
}

#[tokio::test]
async fn plain_signup_redirects_to_the_card_and_htmx_still_gets_the_card() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    let response = app
        .clone()
        .oneshot(plain_post(
            "/slots/3/signup?as=00000000-0000-0000-0000-000000000006",
            "user_id=00000000-0000-0000-0000-000000000006",
            Some("same-origin"),
            "",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(response.headers()[header::LOCATION], "/slots#slot-3");
    let slot = db::find_slot(&pool, 3).await.unwrap().unwrap();
    assert!(slot.player_ids().contains(&player(6)));

    // A form for member 7 after the cookie changed to member 8 still fails.
    let before = booking_state(&pool).await;
    let response = app
        .clone()
        .oneshot(plain_post(
            "/slots/3/signup?as=00000000-0000-0000-0000-000000000007",
            "user_id=00000000-0000-0000-0000-000000000008",
            Some("same-origin"),
            "",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = response_body_string(response).await;
    assert!(body.contains("Your selected name changed"), "{body}");
    assert!(body.contains("href=\"/slots\""), "{body}");
    assert_eq!(booking_state(&pool).await, before);

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/slots/3/signup")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000007",
                )
                .header("x-hoopline-user", "00000000-0000-0000-0000-000000000007")
                .header("hx-request", "true")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response_body_string(response).await;
    assert!(body.contains("id=\"slot-3\""), "{body}");
    assert!(body.contains("Booking saved."), "{body}");
}

#[tokio::test]
async fn plain_admin_roster_posts_redirect_to_the_card() {
    let pool = test_pool().await;
    // Game 1 has 6 players. With 6 places, admin adds go to the waitlist.
    sqlx::query("UPDATE slots SET max_players = 6 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let app = app_with_pool(pool.clone());
    let admin = "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session";
    let response = app
        .clone()
        .oneshot(plain_post(
            "/admin/slots/1/add?as=00000000-0000-0000-0000-000000000001",
            admin,
            Some("same-origin"),
            "user_id=00000000-0000-0000-0000-000000000007&revision=0",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(response.headers()[header::LOCATION], "/slots#slot-1");
    let response = app
        .oneshot(plain_post(
            "/admin/slots/1/remove/00000000-0000-0000-0000-000000000007?as=00000000-0000-0000-0000-000000000001",
            admin,
            Some("same-origin"),
            "revision=1",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let slot = db::find_slot(&pool, 1).await.unwrap().unwrap();
    assert_eq!(slot.waitlist_ids(), Vec::<Uuid>::new());
}

#[tokio::test]
async fn cross_site_plain_posts_are_rejected_without_changes() {
    let pool = test_pool().await;
    insert_waitlist_booking(&pool, 3, 4, 1).await;
    let app = app_with_pool(pool.clone());
    let before = booking_state(&pool).await;
    let users_before: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&pool)
        .await
        .unwrap();
    let admin = "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session";
    for site in [Some("cross-site"), Some("same-site"), None] {
        for (uri, cookie, body) in [
            (
                "/slots/3/signup?as=00000000-0000-0000-0000-000000000006",
                "user_id=00000000-0000-0000-0000-000000000006",
                "",
            ),
            (
                "/slots/1/cancel?as=00000000-0000-0000-0000-000000000002",
                "user_id=00000000-0000-0000-0000-000000000002",
                "",
            ),
            (
                "/admin/slots/3/add?as=00000000-0000-0000-0000-000000000001",
                admin,
                "user_id=00000000-0000-0000-0000-000000000007&revision=1",
            ),
            (
                "/admin/slots/1/remove/00000000-0000-0000-0000-000000000002?as=00000000-0000-0000-0000-000000000001",
                admin,
                "revision=0",
            ),
            (
                "/admin/slots/3/move/00000000-0000-0000-0000-000000000004?as=00000000-0000-0000-0000-000000000001",
                admin,
                "revision=1&direction=down",
            ),
            (
                "/admin/slots/generate?as=00000000-0000-0000-0000-000000000001",
                admin,
                "",
            ),
            (
                "/users/select",
                "user_id=00000000-0000-0000-0000-000000000002",
                "selected_user_id=00000000-0000-0000-0000-000000000003",
            ),
            ("/users/select", "", "member_name=Ben"),
            ("/users/select", "", "new_user_name=Mallory"),
            (
                "/users/logout",
                "user_id=00000000-0000-0000-0000-000000000002",
                "",
            ),
            ("/admin/logout", admin, ""),
            (
                "/admin/login",
                "user_id=00000000-0000-0000-0000-000000000001",
                "user_id=00000000-0000-0000-0000-000000000001&password=wrong",
            ),
            (
                "/language",
                "user_id=00000000-0000-0000-0000-000000000002",
                "locale=de&return_to=%2Fslots",
            ),
        ] {
            let response = app
                .clone()
                .oneshot(plain_post(uri, cookie, site, body))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{uri} {site:?}");
            assert!(
                !response.headers().contains_key(header::SET_COOKIE),
                "{uri} {site:?}"
            );
        }
    }
    assert_eq!(booking_state(&pool).await, before);
    let users_after: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(users_after, users_before);
    let sessions: i64 = sqlx::query_scalar("SELECT count(*) FROM admin_sessions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(sessions, 1);
    // The cross-site login attempts did not count toward the member lockout.
    let failures: i64 = sqlx::query_scalar("SELECT count(*) FROM admin_login_failures")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(failures, 0);
}

#[tokio::test]
async fn cancel_without_javascript_asks_first_then_cancels() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    let get = |uri: &str, cookie: &str| {
        Request::builder()
            .uri(uri)
            .header(header::COOKIE, cookie)
            .body(Body::empty())
            .unwrap()
    };
    let card = response_body_string(
        app.clone()
            .oneshot(get(
                "/slots",
                "user_id=00000000-0000-0000-0000-000000000002",
            ))
            .await
            .unwrap(),
    )
    .await;
    assert!(
        card.contains(r#"action="/slots/1/cancel" method="get" hx-post="/slots/1/cancel""#),
        "{card}"
    );
    assert!(card.contains(r#"action="/slots/3/signup"#) || card.contains("/slots/3/cancel"));

    let response = app
        .clone()
        .oneshot(get(
            "/slots/1/cancel",
            "user_id=00000000-0000-0000-0000-000000000002",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let page = response_body_string(response).await;
    assert!(page.contains("Cancel your booking for "), "{page}");
    assert!(page.contains(" at Luisenschule?"), "{page}");
    assert!(
        page.contains(
            r#"action="/slots/1/cancel?as=00000000-0000-0000-0000-000000000002" method="post""#
        ),
        "{page}"
    );
    assert!(
        page.contains(r#"href="/slots#slot-1">Keep booking"#),
        "{page}"
    );
    // Viewing the page changes nothing.
    assert!(
        db::find_slot(&pool, 1)
            .await
            .unwrap()
            .unwrap()
            .player_ids()
            .contains(&player(2))
    );

    // A member who is not on the game goes back to the card.
    let response = app
        .clone()
        .oneshot(get(
            "/slots/1/cancel",
            "user_id=00000000-0000-0000-0000-000000000007",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(response.headers()[header::LOCATION], "/slots#slot-1");

    let response = app
        .oneshot(plain_post(
            "/slots/1/cancel?as=00000000-0000-0000-0000-000000000002",
            "user_id=00000000-0000-0000-0000-000000000002",
            Some("same-origin"),
            "",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(response.headers()[header::LOCATION], "/slots#slot-1");
    assert!(
        !db::find_slot(&pool, 1)
            .await
            .unwrap()
            .unwrap()
            .player_ids()
            .contains(&player(2))
    );
}

#[tokio::test]
async fn sign_in_without_javascript_needs_an_exact_name() {
    let pool = test_pool().await;
    let legacy: Uuid =
        sqlx::query_scalar("INSERT INTO users (id, name) VALUES (x'0000000000000000000000000000000b', 'chris') RETURNING id")
            .fetch_one(&pool)
            .await
            .unwrap();
    let app = app_with_pool(pool);
    let signed_in = |response: &axum::response::Response| {
        response.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned()
    };
    for (form, expected) in [
        // Case does not matter when only one member has the name.
        (
            "member_name=ben",
            "user_id=00000000-0000-0000-0000-000000000002".to_owned(),
        ),
        (
            "member_name=++Jamali++",
            "user_id=00000000-0000-0000-0000-00000000000a".to_owned(),
        ),
        // Names that differ only in case need the exact spelling.
        (
            "member_name=Chris",
            "user_id=00000000-0000-0000-0000-000000000003".to_owned(),
        ),
        ("member_name=chris", format!("user_id={legacy}")),
        // The selected ID wins over the typed name.
        (
            "selected_user_id=00000000-0000-0000-0000-000000000004&member_name=Ben",
            "user_id=00000000-0000-0000-0000-000000000004".to_owned(),
        ),
    ] {
        let response = app
            .clone()
            .oneshot(plain_post("/users/select", "", Some("same-origin"), form))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SEE_OTHER, "{form}");
        assert_eq!(signed_in(&response), expected, "{form}");
    }
    for form in ["member_name=CHRIS", "member_name=Be", "member_name=Jmali"] {
        let response = app
            .clone()
            .oneshot(plain_post("/users/select", "", Some("same-origin"), form))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{form}");
        assert!(!response.headers().contains_key(header::SET_COOKIE));
        let body = response_body_string(response).await;
        assert!(body.contains("Type your name exactly"), "{body}");
    }
    let response = app
        .oneshot(plain_post(
            "/users/select",
            "",
            Some("same-origin"),
            "member_name=++",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn generation_report_in_the_url_shows_only_typed_values() {
    let pool = test_pool().await;
    let schedule: i64 = sqlx::query_scalar("SELECT id FROM slot_schedules ORDER BY id LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let venue: String = sqlx::query_scalar("SELECT venue FROM slot_schedules WHERE id = ?")
        .bind(schedule)
        .fetch_one(&pool)
        .await
        .unwrap();
    let app = app_with_pool(pool);
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("created", "2");
    query.append_pair("skipped", "duplicate,2026-12-10,999999");
    query.append_pair("skipped", "duplicate,2026-12-10,Fake venue");
    query.append_pair("skipped", "Call this number now");
    for _ in 0..30 {
        query.append_pair("skipped", &format!("duplicate,2026-12-10,{schedule}"));
    }
    let page = schedule_after_redirect(&app, &format!("/admin/schedule?{}", query.finish())).await;
    assert!(page.contains("Created 2 games."), "{page}");
    assert!(!page.contains("Fake venue"), "{page}");
    assert!(!page.contains("Call this number"), "{page}");
    let skipped = format!("Skipped {venue} on 2026-12-10");
    assert_eq!(page.matches(&skipped).count(), 20, "{page}");
    // A count that is not a small number shows no report.
    let page = schedule_after_redirect(&app, "/admin/schedule?created=99999999999").await;
    assert!(!page.contains("generation-result"), "{page}");
}

const RENAME_ADMIN: &str =
    "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session";

/// Builds an HTMX rename request from the member in `cookie`.
fn rename_request(cookie: &str, displayed: Uuid, member: Uuid, name: &str) -> Request<Body> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("name", name)
        .finish();
    Request::post(format!("/admin/members/{member}/rename"))
        .header(header::COOKIE, cookie)
        .header("hx-request", "true")
        .header("x-hoopline-user", displayed.to_string())
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(body))
        .unwrap()
}

/// Builds the plain delete post that the confirmation page sends.
fn delete_request(cookie: &str, displayed: Uuid, member: Uuid) -> Request<Body> {
    Request::post(format!("/admin/members/{member}/delete?as={displayed}"))
        .header(header::COOKIE, cookie)
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::empty())
        .unwrap()
}

fn admin_get(uri: &str) -> Request<Body> {
    Request::get(uri)
        .header(header::COOKIE, RENAME_ADMIN)
        .body(Body::empty())
        .unwrap()
}

async fn member_name(pool: &sqlx::SqlitePool, id: Uuid) -> String {
    sqlx::query_scalar("SELECT name FROM users WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn count(pool: &sqlx::SqlitePool, sql: &str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

#[tokio::test]
async fn admin_member_pages_link_list_member_and_confirmation() {
    let app = app_with_pool(test_pool().await);
    let slots = response_body_string(app.clone().oneshot(admin_get("/slots")).await.unwrap()).await;
    assert!(slots.contains(r#"href="/admin/members">Manage members</a>"#));

    let list = app
        .clone()
        .oneshot(admin_get("/admin/members"))
        .await
        .unwrap();
    assert_eq!(list.status(), StatusCode::OK);
    let list = response_body_string(list).await;
    assert!(list.contains(r#"href="/admin/members/00000000-0000-0000-0000-000000000002">Ben</a>"#));
    assert!(list.contains("Alex</a> (you)"));

    let member = response_body_string(
        app.clone()
            .oneshot(admin_get(
                "/admin/members/00000000-0000-0000-0000-000000000002",
            ))
            .await
            .unwrap(),
    )
    .await;
    assert!(member.contains(r#"<h1 id="member-title" class="member-name">Ben</h1>"#));
    assert!(member.contains("Bookings for upcoming games: 3"));
    assert!(member.contains(r#"value="Ben""#));
    assert!(member.contains(
        r#"href="/admin/members/00000000-0000-0000-0000-000000000002/delete">Delete Ben</a>"#
    ));

    let own = response_body_string(
        app.clone()
            .oneshot(admin_get(
                "/admin/members/00000000-0000-0000-0000-000000000001",
            ))
            .await
            .unwrap(),
    )
    .await;
    assert!(own.contains("You cannot delete yourself."));
    assert!(!own.contains("/delete\""));

    let confirm = app
        .clone()
        .oneshot(admin_get(
            "/admin/members/00000000-0000-0000-0000-000000000002/delete",
        ))
        .await
        .unwrap();
    assert_eq!(confirm.status(), StatusCode::OK);
    let confirm = response_body_string(confirm).await;
    assert!(confirm.contains("Delete Ben?"));
    assert!(confirm.contains(
        r#"action="/admin/members/00000000-0000-0000-0000-000000000002/delete?as=00000000-0000-0000-0000-000000000001""#
    ));
    assert!(confirm.contains("Keep member"));

    let own_confirm = app
        .clone()
        .oneshot(admin_get(
            "/admin/members/00000000-0000-0000-0000-000000000001/delete",
        ))
        .await
        .unwrap();
    assert_eq!(own_confirm.status(), StatusCode::BAD_REQUEST);

    // The pages need an admin session.
    for uri in [
        "/admin/members",
        "/admin/members/00000000-0000-0000-0000-000000000002",
        "/admin/members/00000000-0000-0000-0000-000000000002/delete",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::get(uri)
                    .header(
                        header::COOKIE,
                        "user_id=00000000-0000-0000-0000-000000000002",
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{uri}");
    }
}

#[tokio::test]
async fn admin_renames_member_and_keeps_bookings() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    let response = app
        .clone()
        .oneshot(rename_request(
            RENAME_ADMIN,
            player(1),
            player(2),
            "  Ben W  ",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["hx-redirect"],
        "/admin/members/00000000-0000-0000-0000-000000000002?renamed=1"
    );
    assert_eq!(member_name(&pool, player(2)).await, "Ben W");
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM bookings WHERE user_id = x'00000000000000000000000000000002'"
        )
        .await,
        3
    );
    let log = sqlx::query(
        "SELECT actor_user_id, subject_user_id, subject_name, slot_id, details FROM activity_log
         WHERE kind = 'admin.member_renamed'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(log.get::<Uuid, _>("actor_user_id"), player(1));
    assert_eq!(log.get::<Uuid, _>("subject_user_id"), player(2));
    assert_eq!(log.get::<String, _>("subject_name"), "Ben W");
    assert_eq!(log.get::<Option<i64>, _>("slot_id"), None);
    let details: serde_json::Value =
        serde_json::from_str(&log.get::<String, _>("details")).unwrap();
    assert_eq!(
        details,
        serde_json::json!({"old_name": "Ben", "new_name": "Ben W"})
    );

    // The roster reads the name through the member ID.
    let page = app.clone().oneshot(admin_get("/slots")).await.unwrap();
    assert!(response_body_string(page).await.contains("Ben W"));

    // A change of case only is allowed for the same member.
    let response = app
        .clone()
        .oneshot(rename_request(RENAME_ADMIN, player(1), player(2), "ben w"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(member_name(&pool, player(2)).await, "ben w");

    // The same name again changes and logs nothing.
    let response = app
        .clone()
        .oneshot(rename_request(RENAME_ADMIN, player(1), player(2), "ben w"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM activity_log WHERE kind = 'admin.member_renamed'"
        )
        .await,
        2
    );

    let page = app
        .oneshot(admin_get(
            "/admin/members/00000000-0000-0000-0000-000000000002?renamed=1",
        ))
        .await
        .unwrap();
    assert_eq!(page.status(), StatusCode::OK);
    let page = response_body_string(page).await;
    assert!(page.contains("The name is saved."));
    assert!(page.contains(">ben w</h1>"));
}

#[tokio::test]
async fn admin_rename_rejects_bad_names_and_members() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    for (name, message) in [
        ("CHRIS", "Another member already has this name."),
        ("   ", "Enter a name with 1 to 64 characters."),
        ("Ben\u{200B}", "Enter a name with 1 to 64 characters."),
    ] {
        let response = app
            .clone()
            .oneshot(rename_request(RENAME_ADMIN, player(1), player(2), name))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{name}");
        assert!(
            response_body_string(response).await.contains(message),
            "{name}"
        );
    }
    let response = app
        .clone()
        .oneshot(rename_request(
            RENAME_ADMIN,
            player(1),
            player(99),
            "Nobody",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // A member without an admin session cannot rename.
    let response = app
        .oneshot(rename_request(
            "user_id=00000000-0000-0000-0000-000000000003",
            player(3),
            player(3),
            "Chris W",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(member_name(&pool, player(2)).await, "Ben");
    assert_eq!(member_name(&pool, player(3)).await, "Chris");
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM activity_log WHERE kind = 'admin.member_renamed'"
        )
        .await,
        0
    );
}

#[tokio::test]
async fn plain_rename_post_changes_sign_in_name() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    let response = app
        .clone()
        .oneshot(
            Request::post(
                "/admin/members/00000000-0000-0000-0000-000000000001/rename?as=00000000-0000-0000-0000-000000000001",
            )
            .header(header::COOKIE, RENAME_ADMIN)
            .header("sec-fetch-site", "same-origin")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("name=Alex+W"))
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers()[header::LOCATION],
        "/admin/members/00000000-0000-0000-0000-000000000001?renamed=1"
    );
    assert_eq!(member_name(&pool, player(1)).await, "Alex W");

    let select = |name: &str| {
        Request::post("/users/select")
            .header("sec-fetch-site", "same-origin")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(format!("member_name={name}")))
            .unwrap()
    };
    let response = app.clone().oneshot(select("Alex")).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let response = app.oneshot(select("alex+w")).await.unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert!(
        response.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .starts_with("user_id=00000000-0000-0000-0000-000000000001;")
    );
}

#[tokio::test]
async fn delete_member_promotes_waiters_and_keeps_history() {
    let pool = test_pool().await;
    // Game 1 is full with Gio waiting, and Gio has a push device. Game 4 has
    // started, and its theme progress is not saved.
    sqlx::raw_sql(
        "UPDATE slots SET max_players = 6 WHERE id = 1;
         INSERT INTO bookings (slot_id, user_id, position, is_waitlist)
             VALUES (1, x'00000000000000000000000000000007', 1, 1);
         INSERT INTO slots (id, datetime, venue, max_players, max_waitlist)
             VALUES (4, '2000-01-03T19:00:00Z', 'Ceci', 15, 5);
         INSERT INTO bookings (slot_id, user_id, position, is_waitlist, created_at) VALUES
             (4, x'00000000000000000000000000000002', 1, 0, '1999-12-01 00:00:00'),
             (4, x'00000000000000000000000000000003', 2, 0, '1999-12-01 00:00:00');
         INSERT INTO push_devices (token_hash, user_id, endpoint, p256dh, auth, created_at, updated_at) VALUES
             (x'01', x'00000000000000000000000000000002', 'https://push.example/ben', 'k', 'a', 0, 0),
             (x'02', x'00000000000000000000000000000007', 'https://push.example/gio', 'k', 'a', 0, 0);
         INSERT INTO push_jobs (kind, device_id, generation, user_id, created_at, next_attempt_at, expires_at)
             SELECT 'test', id, 0, user_id, 0, 0, unixepoch() + 3600 FROM push_devices WHERE token_hash = x'01';
         INSERT INTO admin_sessions (token, user_id, expires_at)
             VALUES ('ben-session', x'00000000000000000000000000000002', unixepoch() + 3600);",
    )
    .execute(&pool)
    .await
    .unwrap();
    let revision_before = count(&pool, "SELECT revision FROM slots WHERE id = 4").await;
    let app = app_with_pool(pool.clone());

    let response = app
        .oneshot(delete_request(RENAME_ADMIN, player(1), player(2)))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers()[header::LOCATION],
        "/admin/members?deleted=1"
    );

    let ben = "x'00000000000000000000000000000002'";
    for table in [
        "users WHERE id",
        "bookings WHERE user_id",
        "admin_sessions WHERE user_id",
        "push_devices WHERE user_id",
        "push_jobs WHERE user_id",
    ] {
        assert_eq!(
            count(&pool, &format!("SELECT count(*) FROM {table} = {ben}")).await,
            0,
            "{table}"
        );
    }
    assert_eq!(count(&pool, "SELECT count(*) FROM push_devices").await, 1);
    // Gio moved up to the players on game 1 and gets a push message.
    let gio: (i64, i64) = sqlx::query_as(
        "SELECT is_waitlist, position FROM bookings
         WHERE slot_id = 1 AND user_id = x'00000000000000000000000000000007'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(gio, (0, 6));
    assert_eq!(
        count(&pool, "SELECT count(*) FROM push_jobs WHERE kind = 'waitlist_promoted' AND user_id = x'00000000000000000000000000000007'").await,
        1
    );
    // The started game closes up, and its theme progress was saved first.
    assert_eq!(
        count(&pool, "SELECT position FROM bookings WHERE slot_id = 4 AND user_id = x'00000000000000000000000000000003'").await,
        1
    );
    assert!(count(&pool, "SELECT revision FROM slots WHERE id = 4").await > revision_before);
    assert_eq!(
        count(
            &pool,
            "SELECT theme_progress_processed FROM slots WHERE id = 4"
        )
        .await,
        1
    );
    assert_eq!(
        count(&pool, "SELECT qualifying_games FROM theme_progress WHERE user_id = x'00000000000000000000000000000003'").await,
        1
    );

    // History keeps the name, but not the link to the deleted member.
    let log = sqlx::query(
        "SELECT actor_user_id, subject_user_id, subject_name, details FROM activity_log
         WHERE kind = 'admin.member_deleted'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(log.get::<Option<Uuid>, _>("actor_user_id"), Some(player(1)));
    assert_eq!(log.get::<Option<Uuid>, _>("subject_user_id"), None);
    assert_eq!(log.get::<String, _>("subject_name"), "Ben");
    let details: serde_json::Value =
        serde_json::from_str(&log.get::<String, _>("details")).unwrap();
    assert_eq!(
        details,
        serde_json::json!({"upcoming_bookings_removed": 3, "past_bookings_deleted": 1})
    );
    assert_eq!(
        count(&pool, "SELECT count(*) FROM activity_log WHERE kind = 'admin.removed' AND subject_name = 'Ben' AND subject_user_id IS NULL").await,
        3
    );
    assert_eq!(
        count(&pool, "SELECT count(*) FROM activity_log WHERE kind = 'admin.auto_promoted' AND subject_user_id = x'00000000000000000000000000000007'").await,
        1
    );
}

#[tokio::test]
async fn delete_member_closes_lists_of_started_games() {
    let pool = test_pool().await;
    // The game started an hour ago. Ben plays and waits; Dani waits behind Ben.
    sqlx::raw_sql(
        "INSERT INTO slots (id, datetime, venue, max_players, max_waitlist)
             VALUES (4, strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-1 hour'), 'Ceci', 2, 5);
         INSERT INTO bookings (slot_id, user_id, position, is_waitlist) VALUES
             (4, x'00000000000000000000000000000002', 1, 0),
             (4, x'00000000000000000000000000000003', 2, 0),
             (4, x'00000000000000000000000000000005', 1, 1),
             (4, x'00000000000000000000000000000006', 2, 1);
         INSERT INTO slots (id, datetime, venue, max_players, max_waitlist)
             VALUES (5, strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-1 hour'), 'Ceci 2', 2, 5);
         INSERT INTO bookings (slot_id, user_id, position, is_waitlist) VALUES
             (5, x'00000000000000000000000000000003', 1, 0),
             (5, x'00000000000000000000000000000002', 1, 1),
             (5, x'00000000000000000000000000000004', 2, 1);",
    )
    .execute(&pool)
    .await
    .unwrap();
    let app = app_with_pool(pool.clone());
    for member in [2, 5] {
        let response = app
            .clone()
            .oneshot(delete_request(RENAME_ADMIN, player(1), player(member)))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
    }
    let roster = |slot: i64| {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (Uuid, i64, bool)>(
                "SELECT user_id, position, is_waitlist FROM bookings WHERE slot_id = ?
                 ORDER BY is_waitlist, position",
            )
            .bind(slot)
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };
    // No waiter moves up in a started game, and no position has a gap.
    assert_eq!(
        roster(4).await,
        vec![(player(3), 1, false), (player(6), 1, true)]
    );
    assert_eq!(
        roster(5).await,
        vec![(player(3), 1, false), (player(4), 1, true)]
    );
}

#[tokio::test]
async fn delete_member_rejects_unsafe_requests() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    for (member, message) in [
        (player(1), "You cannot delete yourself."),
        (player(99), "Member does not exist."),
    ] {
        let response = app
            .clone()
            .oneshot(delete_request(RENAME_ADMIN, player(1), member))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{member}");
        assert!(
            response_body_string(response).await.contains(message),
            "{member}"
        );
    }
    let response = app
        .clone()
        .oneshot(delete_request(
            "user_id=00000000-0000-0000-0000-000000000003",
            player(3),
            player(2),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    // A cross-site plain post is refused.
    let response = app
        .oneshot(
            Request::post(
                "/admin/members/00000000-0000-0000-0000-000000000002/delete?as=00000000-0000-0000-0000-000000000001",
            )
            .header(header::COOKIE, RENAME_ADMIN)
            .header("sec-fetch-site", "cross-site")
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(count(&pool, "SELECT count(*) FROM users").await, 10);
    assert_eq!(count(&pool, "SELECT count(*) FROM bookings").await, 19);
    assert_eq!(count(&pool, "SELECT count(*) FROM activity_log").await, 0);
}

#[tokio::test]
async fn failed_member_delete_changes_nothing() {
    let pool = test_pool().await;
    sqlx::raw_sql(
        "UPDATE slots SET max_players = 6 WHERE id = 1;
         INSERT INTO bookings (slot_id, user_id, position, is_waitlist)
             VALUES (1, x'00000000000000000000000000000007', 1, 1);
         CREATE TRIGGER block_user_delete BEFORE DELETE ON users
         BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
    )
    .execute(&pool)
    .await
    .unwrap();
    let snapshot = |pool: sqlx::SqlitePool| async move {
        sqlx::query_as::<_, (i64, Uuid, i64, bool)>(
            "SELECT slot_id, user_id, position, is_waitlist FROM bookings ORDER BY slot_id, is_waitlist, position",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let before = snapshot(pool.clone()).await;
    let revisions = count(&pool, "SELECT sum(revision) FROM slots").await;
    let response = app_with_pool(pool.clone())
        .oneshot(delete_request(RENAME_ADMIN, player(1), player(2)))
        .await
        .unwrap();
    assert!(response.status().is_server_error());
    assert_eq!(snapshot(pool.clone()).await, before);
    assert_eq!(
        count(&pool, "SELECT sum(revision) FROM slots").await,
        revisions
    );
    assert_eq!(count(&pool, "SELECT count(*) FROM activity_log").await, 0);
    assert_eq!(count(&pool, "SELECT count(*) FROM push_jobs").await, 0);
}

#[tokio::test]
async fn deleted_admin_cannot_finish_a_member_change() {
    let pool = test_pool().await;
    // The cookie of a deleted admin no longer counts as an admin.
    sqlx::raw_sql(
        "PRAGMA foreign_keys = OFF;
         DELETE FROM bookings WHERE user_id = x'00000000000000000000000000000001';
         DELETE FROM users WHERE id = x'00000000000000000000000000000001';",
    )
    .execute(&pool)
    .await
    .unwrap();
    let app = app_with_pool(pool.clone());
    let response = app
        .clone()
        .oneshot(rename_request(RENAME_ADMIN, player(1), player(2), "Ben W"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(member_name(&pool, player(2)).await, "Ben");
}

#[tokio::test]
async fn deleted_member_is_signed_out_and_name_is_free() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    let response = app
        .clone()
        .oneshot(delete_request(RENAME_ADMIN, player(1), player(2)))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    // The old cookie now shows name selection.
    let page = app
        .clone()
        .oneshot(
            Request::get("/")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000002",
                )
                .header(header::ACCEPT_LANGUAGE, "en")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let page = response_body_string(page).await;
    assert!(page.contains("Your name"));
    assert!(!page.contains(">Ben<"));

    let response = app
        .clone()
        .oneshot(
            Request::post("/users/select")
                .header("sec-fetch-site", "same-origin")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("new_user_name=Ben"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        count(&pool, "SELECT count(*) FROM users WHERE name = 'Ben'").await,
        1
    );

    let page = app
        .oneshot(admin_get("/admin/members?deleted=1"))
        .await
        .unwrap();
    let page = response_body_string(page).await;
    assert!(page.contains("The member is deleted."));
}

/// Returns the first cancellation row of a page, without the rest of the page.
///
/// A plain split would return every later card too, so a wrong name in the row
/// could still match a roster further down.
fn cancellation_row(html: &str) -> &str {
    html.split("data-testid=\"cancellation-row\"")
        .nth(1)
        .and_then(|rest| rest.split_once("</li>"))
        .map_or("", |(row, _)| row)
}

/// Builds an HTMX request that identifies the member, as the card does.
fn htmx_post(uri: &str, user: &str) -> Request<Body> {
    static CLIENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let client = CLIENT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::COOKIE, format!("user_id={user}"))
        .header("X-Hoopline-User", user)
        .header("HX-Request", "true")
        .header(
            "x-forwarded-for",
            format!("10.7.{}.{}", client / 250, client % 250 + 1),
        )
        .body(Body::empty())
        .unwrap()
}

#[tokio::test]
async fn a_cancellation_appears_in_the_public_list_on_the_card() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    let ben = "00000000-0000-0000-0000-000000000002";
    // Game 3 has no cancellation, so no card shows the section yet.
    let page = response_body_string(
        app.clone()
            .oneshot(
                Request::builder()
                    .uri("/slots")
                    .header(header::COOKIE, format!("user_id={ben}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    assert!(!page.contains("data-testid=\"cancellations\""), "{page}");

    // Ben cancels game 1. The returned card names him with a date and a time.
    let card = response_body_string(
        app.clone()
            .oneshot(htmx_post("/slots/1/cancel", ben))
            .await
            .unwrap(),
    )
    .await;
    assert!(card.contains("data-testid=\"cancellations\""), "{card}");
    assert!(
        card.contains(">Cancellations <span>1 cancellation<"),
        "{card}"
    );
    let row = cancellation_row(&card);
    assert!(row.contains("Ben"), "{card}");
    assert!(!row.contains("removed by admin"), "{card}");
    // The card renders Berlin time, which can already be in the next year.
    let year = chrono::Utc::now()
        .with_timezone(&chrono_tz::Europe::Berlin)
        .format("%Y")
        .to_string();
    assert!(row.contains(&year), "{card}");

    // Another member sees the same entry. The list is public, not personal.
    let page = response_body_string(
        app.clone()
            .oneshot(
                Request::builder()
                    .uri("/slots")
                    .header(
                        header::COOKIE,
                        "user_id=00000000-0000-0000-0000-000000000007",
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    assert!(page.contains("data-testid=\"cancellations\""), "{page}");
    assert!(
        page.contains(">Cancellations <span>1 cancellation<"),
        "{page}"
    );
    assert!(page.contains("Ben"), "{page}");

    // The German page uses the German copy.
    let page = response_body_string(
        app.clone()
            .oneshot(
                Request::builder()
                    .uri("/slots")
                    .header(
                        header::COOKIE,
                        "user_id=00000000-0000-0000-0000-000000000007; hoopline_lang=de",
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    assert!(page.contains(">Absagen <span>1 Absage<"), "{page}");
    // The German timestamp reads "Do., 31.12.2026 · 13:00 Uhr".
    assert!(cancellation_row(&page).contains(" Uhr<"), "{page}");

    // A new signup for the same game removes the entry again.
    let card = response_body_string(
        app.oneshot(htmx_post("/slots/1/signup", ben))
            .await
            .unwrap(),
    )
    .await;
    assert!(!card.contains("data-testid=\"cancellations\""), "{card}");
}

#[tokio::test]
async fn an_admin_removal_is_public_and_marked_on_the_card() {
    let pool = test_pool().await;
    let app = app_with_pool(pool.clone());
    let admin = "user_id=00000000-0000-0000-0000-000000000001; admin_session=test-session";
    let response = app
        .clone()
        .oneshot(plain_post(
            "/admin/slots/1/remove/00000000-0000-0000-0000-000000000002?as=00000000-0000-0000-0000-000000000001",
            admin,
            Some("same-origin"),
            "revision=0",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    // A member who had nothing to do with the removal sees it.
    let page = response_body_string(
        app.oneshot(
            Request::builder()
                .uri("/slots")
                .header(
                    header::COOKIE,
                    "user_id=00000000-0000-0000-0000-000000000007",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap(),
    )
    .await;
    let row = cancellation_row(&page);
    assert!(row.contains("Ben"), "{page}");
    assert!(row.contains("removed by admin"), "{page}");
}
