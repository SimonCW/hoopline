//! Consistent copies of a file database, written inside the app.
//!
//! Hostim archives the volume as plain files. A plain file copy of a live
//! `SQLite` database can be torn. This module writes one `VACUUM INTO` copy per
//! two-hour UTC period, so each archive has a recent consistent copy.

use crate::clock;
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Timelike, Utc};
use sqlx::{Connection, SqliteConnection, SqlitePool, sqlite::SqliteConnectOptions};
use std::{
    path::{Path, PathBuf},
    str::FromStr,
    time::Duration,
};

/// The length of one backup period in hours. Periods start at even UTC hours.
const BUCKET_HOURS: u32 = 2;
/// The directory next to the database file that holds the copies.
const BACKUP_DIRECTORY: &str = "backups";
/// How often the background task checks if a copy is missing.
const CHECK_INTERVAL: Duration = Duration::from_secs(60);
/// How long the background task waits after a failure.
///
/// This is shorter than a period, so a failure at 18:00 UTC gets a retry
/// before the Hostim archive at 18:27 UTC.
const RETRY_DELAY: TimeDelta = TimeDelta::minutes(10);
/// The number of copies to keep. Eight copies cover 16 hours.
const RETAINED_COPIES: usize = 8;
/// The age after which a temporary file is left over from a failed process.
const STALE_TEMPORARY_AGE: Duration = Duration::from_hours(24);

/// The start of a two-hour UTC period. Each period has one copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Bucket(NaiveDateTime);

impl Bucket {
    /// Returns the period that contains `now`.
    fn containing(now: DateTime<Utc>) -> Self {
        let hour = now.hour() - now.hour() % BUCKET_HOURS;
        Self(now.date_naive().and_time(NaiveTime::MIN) + TimeDelta::hours(i64::from(hour)))
    }

    /// Returns the copy file name, for example `hoopline-2026-12-03T18.db`.
    fn file_name(self) -> String {
        format!("hoopline-{}.db", self.0.format("%Y-%m-%dT%H"))
    }

    /// Returns the period of a copy file name, or `None` for any other name.
    fn from_file_name(name: &str) -> Option<Self> {
        let text = name.strip_prefix("hoopline-")?.strip_suffix(".db")?;
        let (date, hour) = text.split_once('T')?;
        let date = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
        let hour: u32 = hour.parse().ok()?;
        if hour >= 24 || !hour.is_multiple_of(BUCKET_HOURS) {
            return None;
        }
        let bucket = Self(date.and_time(NaiveTime::MIN) + TimeDelta::hours(i64::from(hour)));
        (bucket.file_name() == name).then_some(bucket)
    }
}

/// Decides when the background task runs a backup check.
#[derive(Debug, Default)]
struct Schedule {
    /// The last period with a copy.
    done_for: Option<Bucket>,
    /// The earliest time for the next attempt after a failure.
    retry_after: Option<DateTime<Utc>>,
}

impl Schedule {
    /// Returns true when the period of `now` has no copy and no retry delay applies.
    fn due(&self, now: DateTime<Utc>) -> bool {
        self.done_for != Some(Bucket::containing(now))
            && self.retry_after.is_none_or(|time| now >= time)
    }

    /// Records that the period of `now` has a copy.
    fn succeeded(&mut self, now: DateTime<Utc>) {
        self.done_for = Some(Bucket::containing(now));
        self.retry_after = None;
    }

    /// Records a failed attempt. The next attempt waits for [`RETRY_DELAY`],
    /// also when a new period starts.
    fn failed(&mut self, now: DateTime<Utc>) {
        self.retry_after = Some(now + RETRY_DELAY);
    }
}

/// The state of the copy for the current period after a backup check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CopyStatus {
    /// This check wrote the copy.
    Written,
    /// The copy was already present. This check did not change it.
    AlreadyPresent,
}

/// The result of the retention step. Retention is best effort.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Retention {
    /// The number of removed files.
    removed: usize,
    /// Names of copies for a period after the current period. Retention
    /// keeps them and does not count them.
    future: Vec<String>,
    /// One message for each failed file operation.
    errors: Vec<String>,
}

impl Retention {
    fn remove(&mut self, remove: fn(&Path) -> std::io::Result<()>, path: &Path) {
        match remove(path) {
            Ok(()) => self.removed += 1,
            // Another process removed the same file first.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => self.error(path, &error),
        }
    }

    fn error(&mut self, path: &Path, error: &dyn std::fmt::Display) {
        self.errors.push(format!("{}: {error}", path.display()));
    }
}

/// The result of one successful backup check.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Outcome {
    path: PathBuf,
    copy: CopyStatus,
    retention: Retention,
}

impl Outcome {
    /// Writes one log line, and one more line for each kind of retention problem.
    fn log(&self) {
        let status = match self.copy {
            CopyStatus::Written => "written",
            CopyStatus::AlreadyPresent => "already present",
        };
        eprintln!(
            "database backup {status}: {}; removed {} old files",
            self.path.display(),
            self.retention.removed
        );
        if !self.retention.errors.is_empty() {
            eprintln!(
                "database backup retention could not remove {} files: {}",
                self.retention.errors.len(),
                self.retention.errors.join("; ")
            );
        }
        if !self.retention.future.is_empty() {
            eprintln!(
                "warning: database backups are dated after the current period; check the clock; retention keeps them: {}",
                self.retention.future.join(", ")
            );
        }
    }
}

/// Replaceable file steps. Tests use them to make a step fail.
#[derive(Clone, Copy)]
struct Hooks {
    /// Runs after `VACUUM INTO` and before the integrity check.
    before_check: fn(&Path) -> std::io::Result<()>,
    /// Removes one file during retention.
    remove: fn(&Path) -> std::io::Result<()>,
}

impl Hooks {
    const PRODUCTION: Self = Self {
        before_check: |_| Ok(()),
        remove: |path| std::fs::remove_file(path),
    };
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum BackupError {
    #[error("file operation failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("VACUUM INTO failed: {0}")]
    Vacuum(sqlx::Error),
    #[error("integrity check of the copy failed: {0}")]
    IntegrityCheck(String),
}

/// The reason why the app writes no copies.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
enum Disabled {
    #[error("the database is in memory")]
    Memory,
    #[error("`file:` URI filenames are not supported")]
    UriFilename,
    #[error("the database URL cannot be parsed: {0}")]
    Unparsable(String),
}

/// Returns the database file for a `SQLite` URL.
///
/// # Errors
///
/// Returns the reason when the URL has no plain database file.
fn database_file(database_url: &str) -> Result<PathBuf, Disabled> {
    if database_url.contains(":memory:") || database_url.contains("mode=memory") {
        return Err(Disabled::Memory);
    }
    let options = SqliteConnectOptions::from_str(database_url)
        .map_err(|error| Disabled::Unparsable(error.to_string()))?;
    let file = options.get_filename();
    // SQLite reads a `file:` name as a URI, not as a path.
    if file.as_os_str().as_encoded_bytes().starts_with(b"file:") {
        return Err(Disabled::UriFilename);
    }
    Ok(file.to_path_buf())
}

/// Returns the backup directory next to the database file.
fn backup_directory(database: &Path) -> PathBuf {
    database
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .join(BACKUP_DIRECTORY)
}

/// Returns true for a name that [`temporary_path`] makes.
fn is_temporary_name(name: &str) -> bool {
    let Some((copy, unique)) = name
        .strip_suffix(".tmp")
        .and_then(|rest| rest.rsplit_once('.'))
    else {
        return false;
    };
    let Some((process, random)) = unique.split_once('-') else {
        return false;
    };
    Bucket::from_file_name(copy).is_some()
        && !process.is_empty()
        && process.bytes().all(|byte| byte.is_ascii_digit())
        && random.len() == 16
        && random.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Starts the backup task for a file database.
///
/// Writes one log line and starts no task when the URL has no plain database
/// file. The task stops when the pool closes. A failure writes one log line
/// and does not stop the task.
pub(crate) fn spawn(pool: SqlitePool, database_url: &str) {
    let database = match database_file(database_url) {
        Ok(database) => database,
        Err(reason) => {
            eprintln!("database backups disabled: {reason}");
            return;
        }
    };
    let directory = backup_directory(&database);
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(CHECK_INTERVAL);
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut schedule = Schedule::default();
        loop {
            timer.tick().await;
            if pool.is_closed() {
                break;
            }
            let now = clock::now();
            if !schedule.due(now) {
                continue;
            }
            match run(&pool, &directory, now).await {
                Ok(outcome) => {
                    outcome.log();
                    schedule.succeeded(now);
                }
                Err(error) => {
                    eprintln!("database backup failed; will retry in ten minutes: {error}");
                    schedule.failed(now);
                }
            }
        }
    });
}

/// Writes the copy for the period of `now` if it is missing, then removes old
/// files.
///
/// Retention problems do not cause an error. [`Outcome`] reports them.
///
/// # Errors
///
/// Returns an error when a file operation, `VACUUM INTO`, or the integrity
/// check fails. No partial file remains under the final name.
pub(crate) async fn run(
    pool: &SqlitePool,
    directory: &Path,
    now: DateTime<Utc>,
) -> Result<Outcome, BackupError> {
    run_with(pool, directory, now, Hooks::PRODUCTION).await
}

async fn run_with(
    pool: &SqlitePool,
    directory: &Path,
    now: DateTime<Utc>,
    hooks: Hooks,
) -> Result<Outcome, BackupError> {
    let current = Bucket::containing(now);
    let path = directory.join(current.file_name());
    tokio::fs::create_dir_all(directory).await?;
    let copy = if tokio::fs::try_exists(&path).await? {
        CopyStatus::AlreadyPresent
    } else {
        write_copy(pool, &path, hooks.before_check).await?;
        CopyStatus::Written
    };
    let owned_directory = directory.to_path_buf();
    let retention = tokio::task::spawn_blocking(move || {
        prune(
            &owned_directory,
            current,
            std::time::SystemTime::now(),
            hooks.remove,
        )
    })
    .await
    .unwrap_or_else(|error| {
        let mut retention = Retention::default();
        retention.error(directory, &error);
        retention
    });
    Ok(Outcome {
        path,
        copy,
        retention,
    })
}

/// Keeps the newest copies up to `current` and removes stale temporary files.
///
/// Leaves all other files unchanged. Continues after a failed file operation
/// and reports it in [`Retention::errors`].
fn prune(
    directory: &Path,
    current: Bucket,
    now: std::time::SystemTime,
    remove: fn(&Path) -> std::io::Result<()>,
) -> Retention {
    let mut retention = Retention::default();
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => {
            retention.error(directory, &error);
            return retention;
        }
    };
    let mut copies = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                retention.error(directory, &error);
                continue;
            }
        };
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let bucket = Bucket::from_file_name(&name);
        if bucket.is_none() && !is_temporary_name(&name) {
            continue;
        }
        match entry.file_type() {
            Ok(kind) if kind.is_file() => {}
            Ok(_) => continue,
            Err(error) => {
                retention.error(&entry.path(), &error);
                continue;
            }
        }
        if let Some(bucket) = bucket {
            if bucket > current {
                retention.future.push(name);
            } else {
                copies.push((bucket, entry.path()));
            }
            continue;
        }
        match entry.metadata().and_then(|metadata| metadata.modified()) {
            Ok(modified)
                if now
                    .duration_since(modified)
                    .is_ok_and(|age| age > STALE_TEMPORARY_AGE) =>
            {
                retention.remove(remove, &entry.path());
            }
            Ok(_) => {}
            // Another process removed or renamed the file.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => retention.error(&entry.path(), &error),
        }
    }
    copies.sort_unstable_by_key(|(bucket, _)| std::cmp::Reverse(*bucket));
    for (_, path) in copies.iter().skip(RETAINED_COPIES) {
        retention.remove(remove, path);
    }
    retention.future.sort();
    retention
}

/// Writes a verified copy to a unique temporary file, then renames it.
///
/// `before_check` runs after `VACUUM INTO` and before the integrity check.
/// Tests use it to damage the copy.
async fn write_copy(
    pool: &SqlitePool,
    path: &Path,
    before_check: fn(&Path) -> std::io::Result<()>,
) -> Result<(), BackupError> {
    let temporary = temporary_path(path)?;
    let result = async {
        vacuum_into(pool, &temporary).await?;
        before_check(&temporary)?;
        tokio::fs::File::open(&temporary).await?.sync_all().await?;
        verify(&temporary).await?;
        // Another process can write the same copy at the same time. Both
        // copies are consistent, so a replacement is safe.
        tokio::fs::rename(&temporary, path).await?;
        sync_directory(path).await?;
        Ok(())
    }
    .await;
    if result.is_err() {
        match tokio::fs::remove_file(&temporary).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => eprintln!(
                "database backup could not remove {}: {error}",
                temporary.display()
            ),
        }
    }
    result
}

/// Returns a temporary path that is unique across processes.
fn temporary_path(path: &Path) -> std::io::Result<PathBuf> {
    let random = getrandom::u64().map_err(|error| std::io::Error::other(error.to_string()))?;
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}-{random:016x}.tmp", std::process::id()));
    Ok(path.with_file_name(name))
}

async fn vacuum_into(pool: &SqlitePool, path: &Path) -> Result<(), BackupError> {
    let path = path.to_str().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "backup path is not valid UTF-8",
        )
    })?;
    // VACUUM INTO reads in one read transaction and takes no write lock.
    sqlx::query("VACUUM INTO ?")
        .bind(path)
        .persistent(false)
        .execute(pool)
        .await
        .map_err(BackupError::Vacuum)?;
    Ok(())
}

/// Runs `PRAGMA integrity_check` on a separate read-only connection.
async fn verify(path: &Path) -> Result<(), BackupError> {
    let check = |error: sqlx::Error| BackupError::IntegrityCheck(error.to_string());
    let options = SqliteConnectOptions::new().filename(path).read_only(true);
    let mut connection = SqliteConnection::connect_with(&options)
        .await
        .map_err(check)?;
    let rows: Result<Vec<String>, _> = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_all(&mut connection)
        .await;
    connection.close().await.map_err(check)?;
    let rows = rows.map_err(check)?;
    if rows == ["ok"] {
        Ok(())
    } else {
        Err(BackupError::IntegrityCheck(rows.join("; ")))
    }
}

/// Makes the rename durable.
async fn sync_directory(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    if let Some(directory) = path.parent() {
        tokio::fs::File::open(directory).await?.sync_all().await?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use sqlx::sqlite::SqlitePoolOptions;

    fn at(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value).unwrap().to_utc()
    }

    async fn file_pool(dir: &Path) -> SqlitePool {
        let url = format!("sqlite://{}", dir.join("hoopline.db").display());
        db::init_pool(&url).await.unwrap()
    }

    async fn user_count(path: &Path) -> i64 {
        let options = SqliteConnectOptions::new().filename(path).read_only(true);
        let mut connection = SqliteConnection::connect_with(&options).await.unwrap();
        let count = sqlx::query_scalar("SELECT count(*) FROM users")
            .fetch_one(&mut connection)
            .await
            .unwrap();
        connection.close().await.unwrap();
        count
    }

    fn entries(directory: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn memory_database_has_no_backup() {
        for url in [
            "sqlite::memory:",
            "sqlite://:memory:",
            "sqlite://file.db?mode=memory",
        ] {
            assert_eq!(database_file(url), Err(Disabled::Memory), "{url}");
        }
    }

    #[test]
    fn uri_filename_and_unparsable_url_have_no_backup() {
        assert_eq!(
            database_file("sqlite:file:hoopline.db"),
            Err(Disabled::UriFilename)
        );
        assert_eq!(
            database_file("file:/data/hoopline.db"),
            Err(Disabled::UriFilename)
        );
        assert!(matches!(
            database_file("sqlite://hoopline.db?mode=sideways"),
            Err(Disabled::Unparsable(_))
        ));
    }

    #[test]
    fn backups_live_next_to_the_database_file() {
        let database = database_file("sqlite:///data/hoopline.db").unwrap();
        assert_eq!(database, Path::new("/data/hoopline.db"));
        assert_eq!(backup_directory(&database), Path::new("/data/backups"));
        let relative = database_file("sqlite://tmp/hoopline.db").unwrap();
        assert_eq!(backup_directory(&relative), Path::new("tmp/backups"));
    }

    #[test]
    fn each_time_maps_to_the_even_utc_hour_bucket() {
        for (now, name) in [
            ("2026-12-03T00:00:00Z", "hoopline-2026-12-03T00.db"),
            ("2026-12-03T01:59:59Z", "hoopline-2026-12-03T00.db"),
            ("2026-12-03T17:00:00Z", "hoopline-2026-12-03T16.db"),
            ("2026-12-03T18:27:00Z", "hoopline-2026-12-03T18.db"),
            ("2026-12-03T19:59:59Z", "hoopline-2026-12-03T18.db"),
            // 23:30 UTC is already the next day in Berlin.
            ("2026-12-03T23:30:00Z", "hoopline-2026-12-03T22.db"),
            ("2026-12-04T00:30:00+01:00", "hoopline-2026-12-03T22.db"),
        ] {
            let bucket = Bucket::containing(at(now));
            assert_eq!(bucket.file_name(), name, "{now}");
            assert_eq!(Bucket::from_file_name(name), Some(bucket), "{name}");
        }
    }

    #[test]
    fn first_check_is_due() {
        assert!(Schedule::default().due(at("2026-12-03T05:12:00Z")));
    }

    #[test]
    fn success_skips_the_rest_of_the_bucket() {
        let mut schedule = Schedule::default();
        schedule.succeeded(at("2026-12-03T18:00:00Z"));

        assert!(!schedule.due(at("2026-12-03T18:01:00Z")));
        assert!(!schedule.due(at("2026-12-03T19:59:59Z")));
        assert!(schedule.due(at("2026-12-03T20:00:00Z")));
    }

    #[test]
    fn failure_waits_for_the_retry_delay() {
        let mut schedule = Schedule::default();
        schedule.failed(at("2026-12-03T18:00:00Z"));

        assert!(!schedule.due(at("2026-12-03T18:09:59Z")));
        assert!(schedule.due(at("2026-12-03T18:10:00Z")));
    }

    #[test]
    fn failure_late_in_a_bucket_delays_the_next_bucket() {
        let mut schedule = Schedule::default();
        schedule.succeeded(at("2026-12-03T18:00:00Z"));
        schedule.failed(at("2026-12-03T19:55:00Z"));

        assert!(!schedule.due(at("2026-12-03T20:00:00Z")));
        assert!(!schedule.due(at("2026-12-03T20:04:59Z")));
        assert!(schedule.due(at("2026-12-03T20:05:00Z")));
    }

    #[test]
    fn success_after_a_retry_clears_the_delay() {
        let mut schedule = Schedule::default();
        schedule.failed(at("2026-12-03T19:55:00Z"));
        schedule.succeeded(at("2026-12-03T20:05:00Z"));

        assert!(!schedule.due(at("2026-12-03T21:59:00Z")));
        assert!(schedule.due(at("2026-12-03T22:00:00Z")));
    }

    #[test]
    fn names_match_only_the_exact_patterns() {
        for name in [
            "hoopline-2026-12-03T17.db",
            "hoopline-2026-12-03T24.db",
            "hoopline-2026-12-03T8.db",
            "hoopline-2026-12-03T+8.db",
            "hoopline-2026-12-3T08.db",
            "hoopline-2026-12-03T08.db.bak",
            "hoopline-2026-12-03.db",
            "hoopline-20261203T120000Z.db",
            "hoopline-latest.db",
            "xhoopline-2026-12-03T08.db",
            "hoopline.db",
        ] {
            assert_eq!(Bucket::from_file_name(name), None, "{name}");
        }
        let temporary = temporary_path(Path::new("/b/hoopline-2026-12-03T08.db")).unwrap();
        let temporary = temporary.file_name().unwrap().to_str().unwrap();
        assert!(is_temporary_name(temporary), "{temporary}");
        assert!(!is_temporary_name("hoopline-2026-12-03T08.db"));
        assert!(!is_temporary_name("hoopline-2026-12-03T08.db.12-abc.tmp"));
        assert!(!is_temporary_name("notes.12-0123456789abcdef.tmp"));
    }

    #[test]
    fn retention_keeps_the_newest_copies_and_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let first = Bucket::containing(at("2026-12-02T08:00:00Z"));
        let name = |index: i64| Bucket(first.0 + TimeDelta::hours(2 * index)).file_name();
        // Ten copies across midnight: 08:00 on Dec 2 to 02:00 on Dec 3.
        for index in 0..10 {
            std::fs::write(dir.path().join(name(index)), b"copy").unwrap();
        }
        let unrelated = [
            "notes.txt",
            "hoopline-20261203T120000Z.db",
            "hoopline-2026-11-01.db",
            "hoopline-latest.db",
            "other-2026-01-01T00.db",
        ];
        for file in unrelated {
            std::fs::write(dir.path().join(file), b"keep").unwrap();
        }
        std::fs::create_dir(dir.path().join("hoopline-2020-01-01T00.db")).unwrap();
        let now = std::time::SystemTime::now();
        let fresh = "hoopline-2026-12-03T00.db.42-0123456789abcdef.tmp";
        let stale = "hoopline-2026-12-02T22.db.42-fedcba9876543210.tmp";
        std::fs::write(dir.path().join(fresh), b"").unwrap();
        std::fs::File::create(dir.path().join(stale))
            .unwrap()
            .set_modified(now - Duration::from_hours(25))
            .unwrap();

        let current = Bucket(first.0 + TimeDelta::hours(2 * 9));

        let retention = prune(dir.path(), current, now, Hooks::PRODUCTION.remove);

        assert_eq!(
            retention,
            Retention {
                removed: 3,
                ..Retention::default()
            }
        );
        let mut expected: Vec<String> = (2..10)
            .map(name)
            .chain(unrelated.map(str::to_owned))
            .chain([fresh.to_owned(), "hoopline-2020-01-01T00.db".to_owned()])
            .collect();
        expected.sort();
        assert_eq!(entries(dir.path()), expected);
    }

    #[test]
    fn retention_keeps_and_reports_copies_after_the_current_bucket() {
        let dir = tempfile::tempdir().unwrap();
        let first = Bucket::containing(at("2026-12-03T00:00:00Z"));
        let name = |index: i64| Bucket(first.0 + TimeDelta::hours(2 * index)).file_name();
        for index in 0..10 {
            std::fs::write(dir.path().join(name(index)), b"copy").unwrap();
        }
        // The clock went back to 14:00, so the 16:00 and 18:00 copies are in the future.
        let current = Bucket(first.0 + TimeDelta::hours(14));

        let retention = prune(
            dir.path(),
            current,
            std::time::SystemTime::now(),
            Hooks::PRODUCTION.remove,
        );

        assert_eq!(
            retention,
            Retention {
                removed: 0,
                future: vec![name(8), name(9)],
                errors: Vec::new(),
            }
        );
        assert_eq!(entries(dir.path()).len(), 10);
    }

    fn refuse_two_o_clock(path: &Path) -> std::io::Result<()> {
        if path.to_string_lossy().ends_with("T02.db") {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        std::fs::remove_file(path)
    }

    #[tokio::test]
    async fn retention_error_does_not_fail_the_backup() {
        let dir = tempfile::tempdir().unwrap();
        let pool = file_pool(dir.path()).await;
        let backups = dir.path().join("backups");
        std::fs::create_dir(&backups).unwrap();
        // Nine copies from 00:00 to 16:00. The 18:00 copy makes ten.
        for hour in (0..=16).step_by(2) {
            let name = format!("hoopline-2026-12-03T{hour:02}.db");
            std::fs::write(backups.join(name), b"copy").unwrap();
        }
        let hooks = Hooks {
            remove: refuse_two_o_clock,
            ..Hooks::PRODUCTION
        };

        let outcome = run_with(&pool, &backups, at("2026-12-03T18:00:00Z"), hooks)
            .await
            .unwrap();

        assert_eq!(outcome.copy, CopyStatus::Written);
        assert_eq!(outcome.path, backups.join("hoopline-2026-12-03T18.db"));
        assert_eq!(outcome.retention.removed, 1);
        assert_eq!(outcome.retention.errors.len(), 1);
        assert!(
            outcome.retention.errors[0].contains("hoopline-2026-12-03T02.db"),
            "{:?}",
            outcome.retention.errors
        );
        let names = entries(&backups);
        assert!(!names.contains(&"hoopline-2026-12-03T00.db".to_owned()));
        assert!(names.contains(&"hoopline-2026-12-03T02.db".to_owned()));
        assert_eq!(names.len(), 9);
    }

    #[tokio::test]
    async fn writes_a_valid_copy_with_the_data() {
        let dir = tempfile::tempdir().unwrap();
        let pool = file_pool(dir.path()).await;
        db::create_user(&pool, "Alex").await.unwrap();
        let backups = dir.path().join("backups");

        let outcome = run(&pool, &backups, at("2026-12-03T05:12:00Z"))
            .await
            .unwrap();

        let expected = backups.join("hoopline-2026-12-03T04.db");
        assert_eq!(
            outcome,
            Outcome {
                path: expected.clone(),
                copy: CopyStatus::Written,
                retention: Retention::default(),
            }
        );
        assert_eq!(entries(&backups), ["hoopline-2026-12-03T04.db"]);
        verify(&expected).await.unwrap();
        assert_eq!(user_count(&expected).await, 1);
    }

    #[tokio::test]
    async fn keeps_the_first_copy_of_a_bucket_and_writes_the_next_bucket() {
        let dir = tempfile::tempdir().unwrap();
        let pool = file_pool(dir.path()).await;
        db::create_user(&pool, "Alex").await.unwrap();
        let backups = dir.path().join("backups");
        run(&pool, &backups, at("2026-12-03T16:00:00Z"))
            .await
            .unwrap();
        db::create_user(&pool, "Sam").await.unwrap();

        let same = run(&pool, &backups, at("2026-12-03T17:59:59Z"))
            .await
            .unwrap();
        let next = run(&pool, &backups, at("2026-12-03T18:00:00Z"))
            .await
            .unwrap();

        let first = backups.join("hoopline-2026-12-03T16.db");
        let second = backups.join("hoopline-2026-12-03T18.db");
        assert_eq!(
            same,
            Outcome {
                path: first.clone(),
                copy: CopyStatus::AlreadyPresent,
                retention: Retention::default(),
            }
        );
        assert_eq!(
            next,
            Outcome {
                path: second.clone(),
                copy: CopyStatus::Written,
                retention: Retention::default(),
            }
        );
        assert_eq!(
            entries(&backups),
            ["hoopline-2026-12-03T16.db", "hoopline-2026-12-03T18.db"]
        );
        assert_eq!(user_count(&first).await, 1);
        assert_eq!(user_count(&second).await, 2);
    }

    fn damage_second_page(path: &Path) -> std::io::Result<()> {
        use std::io::{Seek, SeekFrom, Write};
        let mut file = std::fs::OpenOptions::new().write(true).open(path)?;
        let header = std::fs::read(path)?;
        let page_size = u64::from(u16::from_be_bytes([header[16], header[17]]));
        file.seek(SeekFrom::Start(page_size))?;
        file.write_all(&[0xFF; 64])?;
        file.sync_all()
    }

    #[tokio::test]
    async fn failed_integrity_check_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let pool = file_pool(dir.path()).await;
        db::create_user(&pool, "Alex").await.unwrap();
        let backups = dir.path().join("backups");
        std::fs::create_dir(&backups).unwrap();

        let result = write_copy(
            &pool,
            &backups.join("hoopline-2026-12-03T18.db"),
            damage_second_page,
        )
        .await;

        assert!(
            matches!(result, Err(BackupError::IntegrityCheck(_))),
            "{result:?}"
        );
        assert_eq!(entries(&backups), [] as [&str; 0]);
    }

    #[tokio::test]
    async fn failed_vacuum_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let options = SqliteConnectOptions::new()
            .filename(dir.path().join("hoopline.db"))
            .create_if_missing(true)
            .busy_timeout(Duration::ZERO);
        let pool = SqlitePoolOptions::new()
            .connect_with(options.clone())
            .await
            .unwrap();
        sqlx::query("CREATE TABLE users (name TEXT)")
            .execute(&pool)
            .await
            .unwrap();
        let mut writer = SqliteConnection::connect_with(&options).await.unwrap();
        sqlx::query("BEGIN EXCLUSIVE")
            .execute(&mut writer)
            .await
            .unwrap();
        let backups = dir.path().join("backups");

        let result = run(&pool, &backups, at("2026-12-03T18:00:00Z")).await;

        assert!(matches!(result, Err(BackupError::Vacuum(_))), "{result:?}");
        assert_eq!(entries(&backups), [] as [&str; 0]);
        writer.close().await.unwrap();
    }
}
