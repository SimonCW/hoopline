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

use axum::http::{HeaderMap, header};

use crate::{
    error::{AppError, Problem},
    push,
};

/// Accepts only a request that the browser marks as same-origin.
///
/// Browsers send `Sec-Fetch-Site`; only `same-origin` passes. Without that
/// header, the `Origin` header must match the request host or the configured
/// app origin. The app origin is set only when push is enabled. A request
/// with neither header is rejected.
///
/// # Errors
///
/// Returns `403 Forbidden` with [`Problem::BadOrigin`] when the check fails.
pub(crate) fn check_same_origin(
    headers: &HeaderMap,
    config: &push::Config,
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
    if config.origin.as_deref() == Some(origin) {
        return Ok(());
    }
    let authority = url::Url::parse(origin).ok().and_then(|url| {
        let host = url.host_str()?.to_owned();
        Some(match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host,
        })
    });
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok());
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
pub(crate) fn check_form_post(headers: &HeaderMap, config: &push::Config) -> Result<(), AppError> {
    if has_script_header(headers) {
        Ok(())
    } else {
        check_same_origin(headers, config)
    }
}
