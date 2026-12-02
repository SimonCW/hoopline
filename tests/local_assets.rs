use axum::{
    body::Body,
    http::{Request, header},
};
use hoopline::{app_with_pool, db};
use http_body_util::BodyExt;
use tower::ServiceExt;

fn versioned_url<'a>(html: &'a str, path: &str) -> &'a str {
    let start = html
        .find(&format!("\"{path}?v="))
        .unwrap_or_else(|| panic!("{path} has no version query"))
        + 1;
    let end = start + html[start..].find('"').unwrap();
    &html[start..end]
}

#[tokio::test]
async fn page_and_script_use_pinned_local_htmx() {
    let pool = db::init_pool("sqlite::memory:").await.unwrap();
    let app = app_with_pool(pool);
    let page = app
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let body = page.into_body().collect().await.unwrap().to_bytes();
    let html = std::str::from_utf8(&body).unwrap();
    let htmx_url = versioned_url(html, "/assets/htmx.min.js");
    let version = htmx_url.rsplit_once("?v=").unwrap().1;
    assert_eq!(version.len(), 10);
    assert!(version.chars().all(|c| c.is_ascii_hexdigit()));
    assert!(html.contains(&format!("src=\"{htmx_url}\"")));
    assert!(!html.contains("cdn.jsdelivr.net"));
    let script = app
        .oneshot(
            Request::builder()
                .uri(htmx_url)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(script.status(), 200);
    assert_eq!(
        script.headers()["content-type"],
        "text/javascript; charset=utf-8"
    );
    let bytes = script.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(bytes.as_ref(), include_bytes!("../assets/htmx.min.js"));
}

#[tokio::test]
async fn page_versions_every_stylesheet_and_script() {
    let pool = db::init_pool("sqlite::memory:").await.unwrap();
    let page = app_with_pool(pool)
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let body = page.into_body().collect().await.unwrap().to_bytes();
    let html = std::str::from_utf8(&body).unwrap();
    let urls = [
        "/assets/app.css",
        "/assets/htmx.min.js",
        "/assets/app.js",
        "/assets/name-search.js",
        "/assets/pwa.js",
    ]
    .map(|path| versioned_url(html, path));
    let version = urls[0].rsplit_once("?v=").unwrap().1;
    assert!(
        urls.iter()
            .all(|url| url.ends_with(&format!("?v={version}")))
    );
}

#[tokio::test]
async fn cache_headers_match_the_resource_kind() {
    let pool = db::init_pool("sqlite::memory:").await.unwrap();
    let app = app_with_pool(pool);
    for (path, expected) in [
        ("/assets/app.js", "public, max-age=31536000, immutable"),
        ("/assets/app.css?v=1", "public, max-age=31536000, immutable"),
        ("/assets/wallpaper/bulls.webp", "public, max-age=86400"),
        ("/assets/icon-192.png", "public, max-age=86400"),
        ("/favicon.ico", "public, max-age=86400"),
        ("/", "no-store"),
        ("/slots/fragment", "no-store"),
        ("/sw.js", "no-store"),
        ("/manifest.webmanifest", "no-store"),
        ("/healthz", "no-store"),
        ("/assets/missing.js", "no-store"),
    ] {
        let response = app
            .clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            expected,
            "{path}"
        );
    }
}
