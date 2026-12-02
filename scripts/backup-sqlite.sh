#!/bin/sh
set -eu

DB_PATH="${1:-/data/hoopline.db}"
BACKUP_DIR="${2:-/data/backups}"
RETENTION_DAYS="${RETENTION_DAYS:-14}"

if ! command -v sqlite3 >/dev/null 2>&1; then
    echo "error: sqlite3 not found; it is required for a consistent backup" >&2
    exit 1
fi

if [ ! -f "$DB_PATH" ]; then
    echo "error: database file not found: $DB_PATH" >&2
    exit 1
fi

mkdir -p "$BACKUP_DIR"
timestamp="$(date -u +%Y%m%dT%H%M%SZ)"
backup_path="$BACKUP_DIR/hoopline-$timestamp.db"

# The online backup API takes a consistent copy while the app runs.
sqlite3 "$DB_PATH" ".backup '$backup_path'"

find "$BACKUP_DIR" -type f -name "hoopline-*.db" -mtime +"$RETENTION_DAYS" -delete
echo "backup written: $backup_path"
