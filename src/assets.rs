//! Static asset versioning and HTTP cache rules.

use axum::{
    extract::Request,
    http::{HeaderValue, header},
    middleware::Next,
    response::Response,
};
use std::sync::LazyLock;

/// Cache rule for versioned CSS and JavaScript under `/assets/`.
pub(crate) const IMMUTABLE: &str = "public, max-age=31536000, immutable";
/// Cache rule for images that the app refers to without a version.
pub(crate) const ONE_DAY: &str = "public, max-age=86400";
/// Cache rule for pages, fragments, redirects, and API responses.
pub(crate) const NO_STORE: &str = "no-store";

/// Versioned CSS and JavaScript files. Their bytes define [`version`].
const VERSIONED_FILES: [&str; 5] = [
    include_str!("../assets/app.css"),
    include_str!("../assets/app.js"),
    include_str!("../assets/htmx.min.js"),
    include_str!("../assets/name-search.js"),
    include_str!("../assets/pwa.js"),
];

static VERSION: LazyLock<String> = LazyLock::new(|| {
    // FNV-1a, 64 bit. The hash only has to change when a file changes.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for file in VERSIONED_FILES {
        for byte in file.bytes().chain([0]) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{hash:016x}")[..10].to_string()
});

/// Returns the version of the CSS and JavaScript bundle for `?v=` URLs.
pub(crate) fn version() -> &'static str {
    &VERSION
}

/// Returns the `Cache-Control` value for a successful response to `path`.
pub(crate) fn cache_policy(path: &str) -> &'static str {
    if let Some(file) = path.strip_prefix("/assets/") {
        if matches!(file.rsplit_once('.'), Some((_, "css" | "js"))) {
            IMMUTABLE
        } else {
            ONE_DAY
        }
    } else if path == "/favicon.ico" {
        ONE_DAY
    } else {
        NO_STORE
    }
}

/// Sets `Cache-Control` on every response. Only successful asset responses are cached.
pub(crate) async fn set_cache_control(request: Request, next: Next) -> Response {
    let policy = cache_policy(request.uri().path());
    let mut response = next.run(request).await;
    let policy = if response.status().is_success() {
        policy
    } else {
        NO_STORE
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(policy));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_ten_hex_characters() {
        assert_eq!(version().len(), 10);
        assert!(version().chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn only_static_files_are_cached() {
        assert_eq!(cache_policy("/assets/app.css"), IMMUTABLE);
        assert_eq!(cache_policy("/assets/pwa.js"), IMMUTABLE);
        assert_eq!(cache_policy("/assets/wallpaper/bulls.webp"), ONE_DAY);
        assert_eq!(cache_policy("/assets/icon-192.png"), ONE_DAY);
        assert_eq!(cache_policy("/favicon.ico"), ONE_DAY);
        for path in [
            "/",
            "/slots",
            "/slots/fragment",
            "/sw.js",
            "/manifest.webmanifest",
            "/healthz",
            "/push/status",
        ] {
            assert_eq!(cache_policy(path), NO_STORE, "{path}");
        }
    }
}
