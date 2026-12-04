//! Static assets, their version, and their HTTP cache rules.

use axum::{
    Router,
    extract::Request,
    http::{HeaderValue, StatusCode, header},
    middleware::Next,
    response::Response,
    routing::get,
};
use sqlx::SqlitePool;
use std::sync::LazyLock;

use crate::Brand;

/// Cache rule for versioned CSS and JavaScript under `/assets/`.
const IMMUTABLE: &str = "public, max-age=31536000, immutable";
/// Cache rule for images that the app refers to without a version.
const ONE_DAY: &str = "public, max-age=86400";
/// Cache rule for pages, fragments, redirects, and API responses.
const NO_STORE: &str = "no-store";

const JS: &str = "text/javascript; charset=utf-8";
const PNG: &str = "image/png";
const SVG: &str = "image/svg+xml";
const WEBP: &str = "image/webp";

const APP_CSS: &[u8] = include_bytes!("../assets/app.css");
const APP_JS: &[u8] = include_bytes!("../assets/app.js");
const HTMX_JS: &[u8] = include_bytes!("../assets/htmx.min.js");
const NAME_SEARCH_JS: &[u8] = include_bytes!("../assets/name-search.js");
const PWA_JS: &[u8] = include_bytes!("../assets/pwa.js");

/// One static file. A brand without bytes does not serve the path.
struct Asset {
    path: &'static str,
    content_type: &'static str,
    cache_control: &'static str,
    hoopline: Option<&'static [u8]>,
    slomos: Option<&'static [u8]>,
}

impl Asset {
    /// Builds a versioned CSS or JavaScript file that all brands share.
    const fn code(path: &'static str, content_type: &'static str, bytes: &'static [u8]) -> Self {
        Self {
            path,
            content_type,
            cache_control: IMMUTABLE,
            hoopline: Some(bytes),
            slomos: Some(bytes),
        }
    }

    /// Builds an unversioned image. Pass `None` for a brand without this path.
    const fn image(
        path: &'static str,
        content_type: &'static str,
        hoopline: Option<&'static [u8]>,
        slomos: Option<&'static [u8]>,
    ) -> Self {
        Self {
            path,
            content_type,
            cache_control: ONE_DAY,
            hoopline,
            slomos,
        }
    }

    const fn bytes(&self, brand: Brand) -> Option<&'static [u8]> {
        match brand {
            Brand::Hoopline => self.hoopline,
            Brand::Slomos => self.slomos,
        }
    }
}

const ICON_192: &[u8] = include_bytes!("../assets/icon-192.png");
const ICON_512: &[u8] = include_bytes!("../assets/icon-512.png");
const APPLE_TOUCH_ICON: &[u8] = include_bytes!("../assets/apple-touch-icon.png");
const SLOMOS_ICON_192: &[u8] =
    include_bytes!("../assets/img/favicons/manifest-icon-192.maskable.png");
const SLOMOS_ICON_512: &[u8] =
    include_bytes!("../assets/img/favicons/manifest-icon-512.maskable.png");
const SLOMOS_APPLE_TOUCH_ICON: &[u8] =
    include_bytes!("../assets/img/favicons/apple-touch-icon.png");

const fn wallpaper(path: &'static str, bytes: &'static [u8]) -> Asset {
    Asset::image(path, WEBP, Some(bytes), Some(bytes))
}

const fn slomos_only(
    path: &'static str,
    content_type: &'static str,
    bytes: &'static [u8],
) -> Asset {
    Asset::image(path, content_type, None, Some(bytes))
}

const ASSETS: [Asset; 22] = [
    Asset::code("/assets/app.css", "text/css; charset=utf-8", APP_CSS),
    Asset::code("/assets/app.js", JS, APP_JS),
    Asset::code("/assets/htmx.min.js", JS, HTMX_JS),
    Asset::code("/assets/name-search.js", JS, NAME_SEARCH_JS),
    Asset::code("/assets/pwa.js", JS, PWA_JS),
    wallpaper(
        "/assets/wallpaper/rockets.webp",
        include_bytes!("../assets/wallpaper/rockets.webp"),
    ),
    wallpaper(
        "/assets/wallpaper/bulls.webp",
        include_bytes!("../assets/wallpaper/bulls.webp"),
    ),
    wallpaper(
        "/assets/wallpaper/germany.webp",
        include_bytes!("../assets/wallpaper/germany.webp"),
    ),
    wallpaper(
        "/assets/wallpaper/dirk_nowitzki_2011_retro.webp",
        include_bytes!("../assets/wallpaper/dirk_nowitzki_2011_retro.webp"),
    ),
    wallpaper(
        "/assets/wallpaper/larry_bird_dark_graphic_novel.webp",
        include_bytes!("../assets/wallpaper/larry_bird_dark_graphic_novel.webp"),
    ),
    wallpaper(
        "/assets/wallpaper/alba_berlin_2026_yellow_blue.webp",
        include_bytes!("../assets/wallpaper/alba_berlin_2026_yellow_blue.webp"),
    ),
    wallpaper(
        "/assets/wallpaper/knicks_2026_champions.webp",
        include_bytes!("../assets/wallpaper/knicks_2026_champions.webp"),
    ),
    Asset::image(
        "/assets/icon-192.png",
        PNG,
        Some(ICON_192),
        Some(SLOMOS_ICON_192),
    ),
    Asset::image(
        "/assets/icon-512.png",
        PNG,
        Some(ICON_512),
        Some(SLOMOS_ICON_512),
    ),
    Asset::image(
        "/assets/apple-touch-icon.png",
        PNG,
        Some(APPLE_TOUCH_ICON),
        Some(SLOMOS_APPLE_TOUCH_ICON),
    ),
    slomos_only(
        "/favicon.ico",
        "image/vnd.microsoft.icon",
        include_bytes!("../assets/img/favicons/favicon.ico"),
    ),
    slomos_only(
        "/assets/img/slomos-logo.svg",
        SVG,
        include_bytes!("../assets/img/slomos-logo.svg"),
    ),
    slomos_only(
        "/assets/img/favicons/favicon.svg",
        SVG,
        include_bytes!("../assets/img/favicons/favicon.svg"),
    ),
    slomos_only(
        "/assets/img/favicons/apple-touch-icon.png",
        PNG,
        SLOMOS_APPLE_TOUCH_ICON,
    ),
    slomos_only(
        "/assets/img/favicons/manifest-icon-192.maskable.png",
        PNG,
        SLOMOS_ICON_192,
    ),
    slomos_only(
        "/assets/img/favicons/manifest-icon-512.maskable.png",
        PNG,
        SLOMOS_ICON_512,
    ),
    slomos_only(
        "/assets/img/favicons/manifest-icon-maskable.png",
        PNG,
        include_bytes!("../assets/img/favicons/manifest-icon-maskable.png"),
    ),
];

/// Routes every static asset that `brand` serves.
pub(crate) fn routes(brand: Brand) -> Router<SqlitePool> {
    let mut router = Router::new();
    for asset in &ASSETS {
        let Some(body) = asset.bytes(brand) else {
            continue;
        };
        let headers = [
            (header::CONTENT_TYPE, asset.content_type),
            (header::CACHE_CONTROL, asset.cache_control),
        ];
        router = router.route(asset.path, get(move || async move { (headers, body) }));
    }
    if asset_for("/favicon.ico", brand).is_none() {
        router = router.route(
            "/favicon.ico",
            get(|| async { (StatusCode::NO_CONTENT, [(header::CACHE_CONTROL, ONE_DAY)]) }),
        );
    }
    router
}

fn asset_for(path: &str, brand: Brand) -> Option<&'static [u8]> {
    ASSETS
        .iter()
        .find(|asset| asset.path == path)
        .and_then(|asset| asset.bytes(brand))
}

static VERSION: LazyLock<String> = LazyLock::new(|| {
    // FNV-1a, 64 bit. The hash only has to change when a file changes.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for file in [APP_CSS, APP_JS, HTMX_JS, NAME_SEARCH_JS, PWA_JS] {
        for &byte in file.iter().chain(&[0]) {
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

/// Sets `no-store` unless a successful response already has a cache rule.
///
/// Also forbids other sites to show any response in a frame.
pub(crate) async fn set_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("frame-ancestors 'none'"),
    );
    if !response.status().is_success() || !response.headers().contains_key(header::CACHE_CONTROL) {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static(NO_STORE));
    }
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
    fn code_is_immutable_and_images_are_cached_for_a_day() {
        for asset in &ASSETS {
            let expected = if matches!(asset.path.rsplit_once('.'), Some((_, "css" | "js"))) {
                IMMUTABLE
            } else {
                ONE_DAY
            };
            assert_eq!(asset.cache_control, expected, "{}", asset.path);
        }
    }

    #[test]
    fn each_path_is_listed_once() {
        for (index, asset) in ASSETS.iter().enumerate() {
            assert!(
                ASSETS[index + 1..]
                    .iter()
                    .all(|other| other.path != asset.path),
                "{}",
                asset.path
            );
        }
    }

    #[test]
    fn brands_keep_their_own_icons() {
        assert_eq!(
            asset_for("/assets/icon-192.png", Brand::Hoopline),
            Some(ICON_192)
        );
        assert_eq!(
            asset_for("/assets/icon-192.png", Brand::Slomos),
            Some(SLOMOS_ICON_192)
        );
        assert_eq!(
            asset_for("/assets/img/slomos-logo.svg", Brand::Hoopline),
            None
        );
        assert!(asset_for("/favicon.ico", Brand::Slomos).is_some());
    }
}
