use hoopline::app;

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

/// Formats an error with each of its causes, for example
/// `database error: migration 2 was previously applied but is missing ...`.
fn with_causes(error: &dyn std::error::Error) -> String {
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        // Some errors, such as `sqlx::Error`, already show their source.
        if !message.ends_with(&cause_text) {
            message.push_str(": ");
            message.push_str(&cause_text);
        }
        source = cause.source();
    }
    message
}

async fn run() -> Result<(), String> {
    // Only startup errors are printed with causes. HTTP responses keep their
    // generic messages.
    let app = app()
        .await
        .map_err(|error| format!("failed to initialize app: {}", with_causes(&error)))?;
    let port = std::env::var("PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(5050);

    let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{port}"))
        .await
        .map_err(|error| format!("failed to bind listener: {error}"))?;
    let address = listener
        .local_addr()
        .map_err(|error| format!("failed to read listener address: {error}"))?;
    println!("HOOPLINE_LISTENING={address}");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await
    .map_err(|error| format!("server crashed: {error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use hoopline::error::AppError;
    use sqlx::migrate::MigrateError;

    use super::with_causes;

    #[test]
    fn startup_error_shows_the_migration_cause_once() {
        let error = AppError::from(sqlx::Error::from(MigrateError::VersionMissing(2)));
        assert_eq!(
            with_causes(&error),
            "database error: migration 2 was previously applied but is missing in the resolved migrations"
        );
    }

    #[test]
    fn startup_error_without_cause_is_unchanged() {
        let error = AppError::Configuration("VAPID_SUBJECT is required");
        assert_eq!(
            with_causes(&error),
            "configuration error: VAPID_SUBJECT is required"
        );
    }
}
