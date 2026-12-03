#!/bin/sh
set -eu

if [ "$(id -u)" -eq 0 ]; then
    mkdir -p /data

    if ! chown appuser:appuser /data; then
        echo "warning: could not chown /data to appuser; checking write access" >&2
    fi

    if ! gosu appuser test -w /data; then
        echo "error: /data is not writable by appuser (uid 10001)" >&2
        exit 1
    fi

    # The app writes database copies here. A problem only disables the
    # copies, so it does not stop the app. Do not follow a symlink as root:
    # appuser owns /data and could point /data/backups at a system path.
    if [ -L /data/backups ]; then
        echo "warning: /data/backups is a symlink; not changing its owner" >&2
    elif ! { mkdir -p /data/backups && chown appuser:appuser /data/backups; }; then
        echo "warning: could not prepare /data/backups for appuser; checking write access" >&2
    fi
    if ! gosu appuser test -w /data/backups; then
        echo "warning: /data/backups is not writable by appuser (uid 10001); database backups will fail" >&2
    fi

    exec gosu appuser "$@"
fi

exec "$@"
