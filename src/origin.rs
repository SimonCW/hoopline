//! Cross-site request checks for state-changing form posts.
//!
//! `SameSite=Lax` cookies do not stop other apps on the same site, and
//! `*.hostim.app` is not a public suffix. So a page on another Hostim app can
//! submit a plain form to this app with the member's cookies.
//!
//! HTMX requests carry the custom headers `HX-Request` and `X-Hoopline-User`.
//! A cross-origin page can send custom headers only after a CORS preflight,
//! and this app never allows one. A plain form post (without JavaScript) has
//! no custom header, so it must pass [`check_same_origin`].

use axum::http::{HeaderMap, Uri, header};

use crate::error::{AppError, Problem};

/// Accepts only a request that the browser marks as same-origin.
///
/// Browsers send `Sec-Fetch-Site`; only `same-origin` passes. Without that
/// header, the `Origin` header must match the request host or `app_origin`.
/// The request host is the `Host` header, or the URI authority when there is
/// no `Host` header (HTTP/2). The app origin is set only when push is enabled
/// (`push::Config::origin`). A request with neither header is rejected.
///
/// # Errors
///
/// Returns `403 Forbidden` with [`Problem::BadOrigin`] when the check fails.
pub(crate) fn check_same_origin(
    headers: &HeaderMap,
    uri: &Uri,
    app_origin: Option<&str>,
) -> Result<(), AppError> {
    let rejected = || AppError::Forbidden(Problem::BadOrigin);
    if let Some(site) = headers.get("sec-fetch-site") {
        return if site == "same-origin" {
            Ok(())
        } else {
            Err(rejected())
        };
    }
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let (Some(origin), None) = (origins.next(), origins.next()) else {
        return Err(rejected());
    };
    let origin = origin.to_str().map_err(|_| rejected())?;
    if app_origin == Some(origin) {
        return Ok(());
    }
    let authority = url::Url::parse(origin).ok().and_then(|url| {
        let host = url.host_str()?.to_owned();
        Some(match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host,
        })
    });
    let host = match headers.get(header::HOST) {
        Some(value) => value.to_str().ok(),
        None => uri.authority().map(axum::http::uri::Authority::as_str),
    };
    match (authority, host) {
        (Some(authority), Some(host)) if authority.eq_ignore_ascii_case(host) => Ok(()),
        _ => Err(rejected()),
    }
}

/// Returns true when the request carries a header that only the app's own scripts send.
pub(crate) fn has_script_header(headers: &HeaderMap) -> bool {
    headers.contains_key("hx-request") || headers.contains_key("x-hoopline-user")
}

/// Accepts an HTMX request, or a plain form post that passes [`check_same_origin`].
///
/// # Errors
///
/// Returns `403 Forbidden` with [`Problem::BadOrigin`] for a plain post that is
/// not same-origin.
pub(crate) fn check_form_post(
    headers: &HeaderMap,
    uri: &Uri,
    app_origin: Option<&str>,
) -> Result<(), AppError> {
    if has_script_header(headers) {
        Ok(())
    } else {
        check_same_origin(headers, uri, app_origin)
    }
}

#[cfg(test)]
mod tests {
    use axum::http::{HeaderMap, HeaderValue, Uri, header};

    use super::check_same_origin;

    fn origin_only(origin: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::ORIGIN, HeaderValue::from_str(origin).unwrap());
        headers
    }

    #[test]
    fn without_a_host_header_the_uri_authority_is_the_host() {
        // HTTP/2 sends the authority in the URI, not in a Host header.
        let uri: Uri =
            "https://hoopline.test/slots/1/signup?as=00000000-0000-0000-0000-000000000002"
                .parse()
                .unwrap();
        assert!(check_same_origin(&origin_only("https://hoopline.test"), &uri, None).is_ok());
        assert!(check_same_origin(&origin_only("https://other.hostim.app"), &uri, None).is_err());
        let relative: Uri = "/slots/1/signup".parse().unwrap();
        assert!(check_same_origin(&origin_only("https://hoopline.test"), &relative, None).is_err());
    }

    #[test]
    fn the_app_origin_counts_only_when_configured() {
        let uri: Uri = "/slots".parse().unwrap();
        let headers = origin_only("https://hoopline.example");
        assert!(check_same_origin(&headers, &uri, Some("https://hoopline.example")).is_ok());
        assert!(check_same_origin(&headers, &uri, None).is_err());
    }
}
