use hoopline::{app, error::with_causes};

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    // HTTP responses keep their generic messages. Server and database errors
    // go to standard error with their causes.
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
    use hoopline::error::{AppError, with_causes};
    use sqlx::migrate::MigrateError;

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
