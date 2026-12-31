# Hoopline

**Hoopline - You're up next!**

Hoopline is a lightweight booking app for recurring pickup basketball slots.
It focuses on fair waitlist handling, clear accountability, and less weekly admin work.

## Language

Choose **Deutsch** or **English** next to the theme chooser at the bottom of any player or admin page.
Hoopline starts with a supported browser language or uses English if none
matches. Your choice stays on this browser. It does not change your selected
name, your bookings, or the Berlin time zone used for games. If this device has
an active waitlist alert subscription for your selected name, the switch also
changes the language of its alerts.

## Run locally

```sh
cargo run
```

To try admin login locally, run `ADMIN_PASSWORD=admin cargo run`. Admin login
is disabled when `ADMIN_PASSWORD` is unset or empty. Use a strong, unique
password in deployment; do not use `admin` outside a local preview.

Server listens on `0.0.0.0:5050`.

Use a current stable Rust toolchain that supports edition 2024. The member UX changes were checked with Rust 1.99.1.

For a disposable preview with sample data:

```sh
just preview
```

This stops this checkout's dev server on port 5050 before starting the preview.
New databases start with no players or bookings. Recurring schedules still
create games. Set `PREVIEW_SAMPLE=1` to add 15 players and two waitlisted
members to the farthest upcoming game. Other upcoming games get a few random
players. This also works with a file database. On each startup with
`PREVIEW_SAMPLE=1`, the app fills missing places with sample members. It keeps
existing users and bookings. Sample data remains in a file database after a
restart, even if `PREVIEW_SAMPLE` is later removed. Do not enable this setting
for a database that contains real bookings.
Run `just stop-dev` to stop that server without starting a new one.
The `just preview` and `just healthcheck` commands use `admin` as the local
admin password unless `ADMIN_PASSWORD` is already set.

For a development preview that rebuilds and restarts when source, templates,
assets, or migrations change, install Bacon (`brew install bacon`) and run:

```sh
just dev
```

Open <http://localhost:5050>. Refresh the browser after Bacon restarts the
server. This preview uses an in-memory database, so changes reset on restart.
Press `q` in Bacon to stop it.

### Member booking behavior

- Games remain visible through their Berlin calendar day. Member signups and
  cancellations close when a game starts.
- On the first visit, enter your name before seeing the booking overview. Fuzzy suggestions support partial names and small spelling errors. Select your existing name, or explicitly add a new member.
- Select a suggestion before continuing. The app submits the selected member ID, not the search text. Editing the text clears the selection. Existing names cannot sign in through the new-member form.
- Without JavaScript, there are no suggestions. Type your name exactly as it is saved. The case of the letters A–Z does not matter, as in the duplicate check for new members; other letters, such as umlauts, must match exactly. If two names differ only in case, only the exact spelling matches. Otherwise the app asks for the exact name or **Add a new member**. When the form sends both a selected ID and a typed name, the ID wins.
- The app remembers your player UUID for one year in an `HttpOnly`, `SameSite=Lax` cookie. Returning visitors go straight to the overview. Names and booking details are not stored in the cookie.
- Use **Log out** at the top right if you selected the wrong name or use a shared device. This clears the cookie, not your bookings. Name selection is not authentication.
- Each game card shows one status line: free spots ("10 spots left"), a full player list with waitlist room ("Full · waitlist 2/5"), both lists full, your confirmed booking, your waitlist position, or a started game. A thin bar shows how full the player list is; it changes style when the list is full.
- Expand **Who's playing?** to see the player list and ordered waitlist.
- Light and Dark are always available. Members earn Houston at 5 qualifying
  games, ALBA Berlin at 10, Chicago and Deutschland at 15, and Dirk, Larry
  Bird, and New York at 20. Unlocks are permanent.
- A game counts if the member is on the player list at tip-off and did not
  cancel their booking for it on the same Berlin calendar date. Hoopline
  counts bookings, not attendance. Theme credit uses the roster at tip-off.
  Admin activity rows do not change it: before an admin changes the roster of a
  started game, Hoopline saves the credit for that game. For games that started before
  theme awards existed, Hoopline uses the retained roster and activity log. It
  cannot undo admin edits made to those games after tip-off.
- Hoopline records each unlock in the activity log. A notice appears the next
  time the member opens the booking overview. Dismissal applies to that browser.
- A member cancellation automatically promotes the first waitlist member. When
  configured, registered devices can receive a best-effort promotion alert.
  An admin removal of a player also queues this alert for the promoted member.
  Other admin actions (add, reorder, game edit, and cleared bookings) do not
  send alerts. Check the roster for the current
  booking.
- New games open every Sunday at 19:00 Berlin time for the week starting eight days later. For example, Sunday 8 November opens 16–22 November. Renewal runs every minute. Admins can change the shared Sunday release time.
- New schedule times use `Europe/Berlin`, including daylight-saving changes. Dates show local times without a time-zone label. Game cards show "Today" or "Tomorrow" for those Berlin dates and a short date otherwise. The year appears only for games outside the current Berlin year.
- Generation does not create a duplicate for the same venue and local date.
- Returning to the page refreshes slot state and the selected identity. **Refresh slots** updates them manually.
- Booking actions are tied to the member shown on the page. If another tab changes the selected user, stale actions return an error without changing bookings. Refresh before trying again.
- Booking works without JavaScript. Sign Up, Cancel, and the admin roster buttons are normal forms; after the change, the browser returns to the game card. Without JavaScript, Cancel first opens a page that asks for confirmation, with a **Keep booking** link. Name suggestions, the refresh button, waitlist alerts, themes, and the admin game and schedule editors need JavaScript; the page says so.
- Booking and refresh controls stay disabled during shared requests, including page updates. Disabled buttons turn gray. A CSS refresh icon rotates only while the overview updates, without changing the button size. Reduced-motion mode keeps the icon still. Screen readers receive status updates. Errors remain visible.
- Set `COOKIE_SECURE=true` in an HTTPS deployment so the browser sends the identity cookie only over HTTPS. Leave it unset or set it to `false` for local HTTP previews. Any other value stops startup with an error.

### Promotion alerts and installation

Hoopline can be installed as an online-only web app. On iPhone or iPad, use
**Share → Add to Home Screen**, select **Open as Web App** if offered, and open
Hoopline from the Home Screen. Select your name again there; browser storage
may not transfer. Installation is optional and does not grant notification
permission. Android Chrome can also receive alerts in a browser tab. Booking
needs an internet connection.

The Slomos brand uses a square SVG favicon, a 32×32 ICO fallback, and a
180×180 Apple touch icon. Its [web app manifest](assets/img/favicons/manifest.webmanifest)
lists two standard icons and a padded maskable icon for launcher shapes.

When alerts are configured, **Join Waitlist** can ask for notification
permission. Hoopline saves the booking without waiting for your answer. If
you already allowed notifications, Hoopline sets up alerts without another
tap. A crossed-out bell on a saved waitlist booking shows how to set up alerts
or change browser settings. Each device has its own permission. Delivery is best effort:
the push provider may accept an alert without the player seeing it. A push
cannot be recalled after the provider accepts it. Check the roster for changes.

Push is disabled by default. To enable it, set:

- `PUSH_ENABLED=true`
- `APP_ORIGIN` to the canonical HTTPS origin, such as `https://example.com`.
  On Hostim, if this is unset, Hoopline uses the HTTPS origin of Hostim's
  `BUILTIN_DOMAIN`. Set `APP_ORIGIN` explicitly when using a custom domain.
- `VAPID_PRIVATE_KEY` to a stable P-256 private scalar as unpadded base64url.
- `VAPID_PUBLIC_KEY` to the matching uncompressed public key as unpadded base64url.
- `VAPID_SUBJECT` to an operator contact, such as `mailto:admin@example.com`.

The app rejects invalid settings at startup. Keep the private key secret, stable
across restarts, and backed up. Key rotation can require device resubscription.
Set `COOKIE_SECURE=true` for the member cookie as well. The push device cookie is
always secure when push is enabled. The host needs outbound HTTPS access to
Apple, Mozilla, and Google push services and persistent SQLite storage. Failed
delivery is retried until expiry, at most six times. Alerts expire at the earlier
of the game start or 30 minutes after promotion.

The database accepts up to five active devices per member and 5,000 stored
devices in total. It removes device records after 366 days without an update,
in batches. An explicit off choice is retained for at least the one-year device
cookie lifetime. Native builds need OpenSSL development headers and `pkg-config`.

Name selection is not authentication. A visitor can select another member's name
and register their own device for that member. Device ownership prevents changes
to another device, but does not prevent impersonation.

### Admin mode

- Every member can open **Admin UI** from the page footer and enter the shared admin password. A successful login adds `| Admin` to the selected name and opens admin mode. Admin mode shows an **Admin mode** bar above the games. Its **Leave Admin** button returns to member view and ends the admin session without changing bookings. The session also ends on logout or name change and expires after 12 hours.
- Member name selection is still not authenticated. Admin actions require the separate admin session. Five failed password attempts temporarily block admin login for that member for 15 minutes. This limit does not prevent guessing across member names; use a strong password and external rate limiting.
- Admins can add or remove members and reorder the waitlist. **Add member** places the member like a member sign-up: on a free player place first, otherwise at the end of the waitlist. When both lists are full, the app rejects the add and changes nothing. To put someone on a full player list, add them (they join the waitlist), move them to the top of the waitlist, and remove a player. The app then promotes them. If needed, add the removed player again; they join the waitlist. Removing a player promotes the first waiting member. These roster controls also work for games that already started. The activity log records each admin roster change and game edit with the admin as actor.
- **Edit this game** changes one occurrence. When bookings exist and the time or location changes, the admin must choose whether to keep or clear them. Clearing removes players and waitlist members without notifications. A change of only the length or the map link keeps the bookings without a choice.
- Each game has a length in minutes (15 to 600). A recurring schedule sets the length for its new games. The default length is 120 minutes. The seeded Tuesday schedule uses 105 minutes (20:00–21:45). Game cards show the time range, for example "20:00–21:45".
- **Edit recurring schedule** changes defaults for newly generated games only. Existing games and bookings stay unchanged. Pausing a schedule does not remove published games. Previously opened games remain available when the release time changes. The schedule page also has **Generate open games**. It creates released games at once, instead of at the next one-minute renewal, and reports skipped games (invalid local time or a duplicate time and venue). It is a normal form post with the displayed member ID in the `as` query parameter, so the same-origin rule in [Identity checks for booking actions](#identity-checks-for-booking-actions) applies. After the post, the app redirects (HTTP 303) to the schedule page, which shows the report. A reload does not create games again. The redirect URL holds only typed values: the number of created games, and for each skipped game the reason, the date and the schedule ID. The page reads venue names from the schedules and lists at most 20 skipped games, so a crafted link cannot put free text on the page.

### Activity log

The `activity_log` table uses the same SQLite database as bookings. With 75
members and about 30 requests per minute at peak, a second database adds no
useful capacity. One transaction writes the booking change and its history.
If the log write fails, the booking change also fails. Existing backups include
the log.

The app records successful member booking changes:

- `booking.signed_up`: a member joins the player list or waitlist.
- `booking.cancelled`: a member leaves either list.
- `booking.promoted`: a cancellation moves the first waiter to the player list.

The app also records successful admin changes. The actor is the admin:

- `admin.added`: an admin adds a member to a list. The snapshot shows the new
  booking.
- `admin.removed`: an admin removes a member from a list. The snapshot shows
  the booking before the removal. When **Edit this game** clears bookings,
  there is one row per removed member, and `details` also has
  `"reason": "game_edit_clear"`.
- `admin.moved`: an admin moves a waiter up or down. The snapshot shows the
  booking after the swap. `details` also has `from_position` and
  `to_position`. The other waiter in the swap gets no row.
- `admin.auto_promoted`: an admin removal of a player moves the first waiter to
  the player list. The snapshot shows the booking before the promotion.
  `caused_by_activity_id` is the ID of the `admin.removed` row.
- `admin.game_edited`: an admin changes the time, venue, length, or map link of
  one game. A game has no single member subject, so the subject is the admin,
  and the game fields show the new values. `details` has `old_starts_at`,
  `new_starts_at`, `old_venue`, `new_venue`, `old_map_url`, `new_map_url`,
  `old_duration_minutes`, `new_duration_minutes`, and `bookings`. Rows written
  before games had a length do not have the two duration fields. `bookings` is
  `"keep"`, `"clear"`, or `null` when no choice was needed, for example for a
  change of only the map link or the length. An edit that changes nothing
  creates no row.

Theme awards and the late-cancellation query below read only `booking.*`
kinds. Admin removals therefore do not count as member cancellations, and admin
promotions do not count as late promotions.

Selecting a name, logging out, page views, rejected requests, and preview data
do not create entries. Recurring schedule and release-time changes do not
create entries. This is activity history, not a complete record from which
to rebuild the roster.

Each row has an increasing ID, an action kind, an actor, and a subject.
The actor is the member who caused the action. For admin kinds, the actor is
the admin who has the admin session. The subject is the member whose booking
changed. For automatic promotion, these are different members.
Names, game time, and venue are snapshots. Later edits do not change them.
Deleting a member or game clears its foreign-key references, but keeps the
snapshots. This prevents new records with reused IDs from inheriting old history.
Deleted members and games cannot be grouped reliably across historical entries.
Their names, times, and venues are not unique keys. Analysis by member or game
must exclude cleared references. The log does not establish attendance or games
played; a future ranking needs a separate, clearly defined participation measure.
Member selection is not authentication. These entries identify the selected
member, not a verified person.

`occurred_at` and `slot_starts_at` use UTC RFC 3339 timestamps.
`occurred_local_date` and `slot_local_date` use `Europe/Berlin`, including
daylight-saving changes. The game fields are nullable for future actions that
do not concern a game. Indexes support searches by member, game, and action kind.

`details` is a JSON object. The separate `schema_version` column identifies its
format; the current version is 1. For booking and admin roster actions, `details` has:

- `booking_id` and `booked_at`: the source booking ID and its creation time.
  The creation time uses SQLite's UTC `YYYY-MM-DD HH:MM:SS` format.
  Booking IDs use SQLite `AUTOINCREMENT` and are not reused by the app after
  deletion. The same ID links all events for one booking lifecycle, including
  bookings added by admins. A rebooking gets a new ID, even in the same second.
  Activity IDs identify individual events.
- `list`: `players` or `waitlist`.
- `position`: the position when the action was recorded.
- `caused_by_activity_id`: the cancellation or removal event ID for an
  automatic promotion.

Signup snapshots show the new booking. Cancellation and promotion snapshots show
the booking before the change. A promotion always changes `waitlist` to `players`.
New action kinds can add their own JSON fields without a new table. Change
`schema_version` if the meaning or structure of existing details changes.
The app only appends entries. One public read exists: the **Cancellations**
section of a game card, described below. There is no other log UI and no log
endpoint. Keep database access restricted: the log contains member names and
booking history.

### Public cancellations on a game card

Each game card can show a **Cancellations** section below **Who's playing?**.
It names the members who left the player list of that game. The purpose is to
make a late pull-out visible, because a pull-out a few hours before the game
drops the game below 15 players.

The section shows a name and the local date and time of the departure. It shows
`removed by admin` when somebody else removed the member, so an admin who
removes their own booking is not marked. It shows nothing else: no
time before the start, no "late" mark, no colour warning, and no count per
member. A cancellation can have many reasons, including illness and injury, so
the app states the facts and adds no judgement.

The section follows these rules:

- Only departures from the **player list** count
  (`json_extract(details, '$.list') = 'players'`). A waiter who leaves takes no
  place from the team.
- `booking.cancelled` and `admin.removed` both count. Otherwise a member could
  avoid the list by asking an admin to remove them.
- A removal from **Edit this game** does not count
  (`details.reason = 'game_edit_clear'`). The admin cleared the roster.
- A member with a booking for that game now does not appear. A cancellation by
  mistake followed by a new sign-up leaves no mark.
- A departure that a later roster clear undid does not appear. A member who
  cancelled, signed up again, and then lost that booking to **Edit this game**
  does not get the old mark back. A later player-list departure of their own
  still counts.
- One row per member: the last departure.
- The name comes from the `users` table, so a renamed member appears with the
  new name. A deleted member does not appear at all; the activity log keeps the
  history.

The section only exists while the game card is on the page. `/slots` shows games
from the current Berlin calendar day onward, so a row disappears with its game
on the next day.

Member selection is not authentication. Anyone can select another name and
cancel. The roster already carries this risk, but this section leaves a visible
mark against a named member. Keep this in mind before you widen the feature.

This is the query that the game card runs. It binds a JSON array of game IDs, so
one statement serves one game and a whole page. The unary `+` on `kind` keeps
the planner on `activity_log_slot_time`: without it, SQLite prefers
`activity_log_kind_time` and reads every cancellation ever written, so the cost
would grow with the whole log instead of with the number of games on the page.
SQLite takes the bare columns of a `max()` group from the row with the maximum,
so each member shows their last departure:

<!-- readme-query: public-cancellations -->
```sql
SELECT a.slot_id AS slot_id,
       u.name AS name,
       a.occurred_at AS occurred_at,
       a.actor_user_id IS NOT a.subject_user_id AS by_admin,
       max(a.id) AS last_id
FROM activity_log a
JOIN users u ON u.id = a.subject_user_id
WHERE a.slot_id IN (SELECT value FROM json_each(?))
  AND +a.kind IN ('booking.cancelled', 'admin.removed')
  AND json_extract(a.details, '$.list') = 'players'
  AND json_extract(a.details, '$.reason') IS NULL
  AND NOT EXISTS (
      SELECT 1 FROM bookings b
      WHERE b.slot_id = a.slot_id AND b.user_id = a.subject_user_id
  )
  AND NOT EXISTS (
      SELECT 1 FROM activity_log cleared
      WHERE cleared.slot_id = a.slot_id
        AND cleared.subject_user_id = a.subject_user_id
        AND cleared.id > a.id
        AND cleared.kind = 'admin.removed'
        AND json_extract(cleared.details, '$.reason') IS NOT NULL
  )
GROUP BY a.slot_id, a.subject_user_id
ORDER BY a.slot_id, last_id DESC
```

For example, this query counts player cancellations on game day within two hours
before the start. It excludes waitlist departures and cancellations after start:

<!-- readme-query: late-cancellations -->
```sql
SELECT subject_user_id, COUNT(*) AS late_cancellations
FROM activity_log
WHERE kind = 'booking.cancelled'
  AND subject_user_id IS NOT NULL
  AND json_extract(details, '$.list') = 'players'
  AND occurred_local_date = slot_local_date
  AND julianday(occurred_at) BETWEEN julianday(slot_starts_at, '-2 hours')
                               AND julianday(slot_starts_at)
GROUP BY subject_user_id;
```

For a fair ranking, also include members with zero cancellations. Define a
minimum number of games and a reporting period. Admin removals are not member
cancellations. Keep those rules in the future feature, not in the stored events.

This query lists all removals of one member, with the actor. Bind the 16 UUID bytes
to `?`. A row where the actor is the member is their own cancellation:

<!-- readme-query: member-removals -->
```sql
SELECT occurred_at, kind, actor_user_id, actor_name, slot_starts_at, venue,
       json_extract(details, '$.list') AS list,
       json_extract(details, '$.reason') AS reason
FROM activity_log
WHERE subject_user_id = ?
  AND kind IN ('booking.cancelled', 'admin.removed')
ORDER BY id;
```

### Checks

Install Rust, Node.js, Python 3, and Just. Set up the test browsers:

```sh
npm ci
npx playwright install chromium firefox webkit
just test-all
```

`just test-all` runs the same complete suite as CI. See
[local testing](docs/testing.md) for focused commands, isolation, and diagnostics.

### Identity checks for booking actions

`src/identity.rs` provides private-field `BookingIdentity` and `AdminIdentity` extractors. Booking handlers require a validated `BookingIdentity`. Admin handlers also require a valid, member-bound admin session through `AdminIdentity`.

HTMX sends the rendered member ID in `X-Hoopline-User`. A plain form post (without JavaScript) cannot send headers, so the form action carries the same ID as a query parameter, for example `POST /slots/12/signup?as=<player-uuid>`. The extractor checks this UUID against the current cookie and database record before the handler runs. Missing or mismatched IDs return HTTP 409 with a refresh instruction. This prevents stale-page mistakes; it is not authentication and not a CSRF token. Direct API clients must send the header or the query parameter with booking actions. HTMX requests receive the updated card; plain posts receive HTTP 303 to `/slots#slot-<id>`.

`SameSite=Lax` cookies do not stop other apps on the same site (for example, other `*.hostim.app` apps). Requests with the `X-Hoopline-User` or `HX-Request` header are safe from such pages: a cross-origin page can send custom headers only after a CORS preflight, and the app never allows one. Every state-changing plain form post must therefore be same-origin. This covers every plain post without exceptions: booking, cancellation, the admin roster forms, **Generate open games**, name selection, **Log out**, **Leave Admin**, admin login, and the language form (`src/origin.rs`). Admin login needs the check too: otherwise a same-site page could post wrong passwords for each member and start the 15-minute lockout for the real admins. The app accepts such a post only when the browser marks it `Sec-Fetch-Site: same-origin`. Without that header, the `Origin` header must match the request host (the `Host` header, or the URI authority for HTTP/2) or the app origin from `APP_ORIGIN` (or Hostim's `BUILTIN_DOMAIN`). The app reads that origin only when push is enabled; with push disabled, `Origin` must match the request host. Other plain posts receive HTTP 403.

## Public access and abuse limits

`robots.txt` asks search engines not to index the site. It does not prevent access.
Anyone can select a player name; this is not authentication and does not prevent impersonation.

The sign-in page sends all member names to every visitor, so the name search works without a server round trip. This is a deliberate choice for a small group. Anyone with the URL can read the member list.

The app limits POST requests per connection IP: admin login allows 5 per minute and
20 per hour; player selection allows 5 per minute and 10 per hour; sign-up and
cancellation share a limit of 10 per minute and 20 per hour. A rejected request returns HTTP 429. Limits are held in
memory and reset on restart; each app instance has its own limits.

The app uses the rightmost address in `X-Forwarded-For`, falling back to the
direct peer address if it is missing or invalid. Hostim's proxy adds the client
address as the rightmost `X-Forwarded-For` entry; this was confirmed for the
production apps. Do not expose the app directly. Otherwise clients can forge
the header and bypass the limits. Additional proxies may cause users to share a
limit. These limits do not stop distributed attacks.

**Accepted risks:**

- Players behind one shared IP address, such as gym Wi-Fi or carrier NAT, share
  the limits. For example, they share 10 player selections per hour. We accept
  this because the group is small.
- Anyone can lock a member out of admin login for 15 minutes with 5 wrong
  passwords, because the lockout applies per member. We accept this. The
  per-IP limit and a long `ADMIN_PASSWORD` keep admin access protected.

## SQLite in production (Hostim)

### Run Hoopline and Slomos side by side

Deploy the same image as two apps. Set `APP_BRAND` on each app:

| Domain | `APP_BRAND` | Data |
| --- | --- | --- |
| `hoopline.simoncw.com` | `hoopline` (default) | Separate demo database. Set `PREVIEW_SAMPLE=1` for sample bookings. |
| `slomos.simoncw.com` | `slomos` | Separate team database. Leave `PREVIEW_SAMPLE` unset. |

Any other `APP_BRAND` value prevents startup. Give each app its own SQLite
volume and admin password. If you enable push, set `APP_ORIGIN` to the
app's own HTTPS origin and configure its push credentials. To try the Slomos
brand locally with disposable sample data, run `APP_BRAND=slomos just preview`.

### Persistent storage

For production, mount a Hostim volume at `/data` and store SQLite there:

- `DATABASE_URL=sqlite:///data/hoopline.db`
- Set `ADMIN_PASSWORD` to a strong secret and `COOKIE_SECURE=true` for HTTPS. Keep the password out of version control and container images.
- Keep local `.db` files out of git (`*.db` is ignored)

`GET /healthz` runs `SELECT 1` on the database. It returns `ok` when the
database answers and HTTP 503 when it does not. Server errors and database
errors write one `request failed` line to standard error, with the method, the
path without the query string, the status, and the error causes. The line does
not contain cookies, tokens, or form values.

This repository's Docker image now defaults `DATABASE_URL` to `/data/hoopline.db`, so with a mounted volume data persists across deploys/restarts.

If `DATABASE_URL` is not set and `/data` is unavailable, the app falls back to local `sqlite://tmp/hoopline.db` for development.

Container startup uses a root entrypoint only to validate/fix `/data` permissions, then immediately drops to `appuser` before running `hoopline`.

### Database schema

The app applies the SQLx migrations in `migrations/` at startup. On
2026-12-04, the earlier migrations were squashed into one
`migrations/001_initial.sql`. It creates the complete schema and these
recurring schedules, each with 15 places and 5 waitlist places:

| Day | Time | Location | Length |
| --- | --- | --- | --- |
| Monday | 20:00 | Ceci 2 | 120 minutes |
| Tuesday | 20:00 | Ceci | 105 minutes |
| Thursday | 20:00 | Diesterweg | 120 minutes |

Each schedule has a map link. Player IDs are random UUIDs. A new database has no members, games, or bookings. Admins can change
the schedules and map links on the schedule page.

A database created by the old migrations cannot be used with this version.
The app does not start, because SQLx finds applied migrations that no longer
exist. Start with a new, empty database. For local development, stop the app
and delete `tmp/hoopline.db`.

To reset a production database:

1. Stop the app.
2. Move `hoopline.db` and any `hoopline.db-journal`, `hoopline.db-wal`, or
   `hoopline.db-shm` files together to a separate directory. A remaining
   `-wal` or `-journal` file can change the new database.
3. Start the new release. It creates a new, empty `hoopline.db`.

A backup made before the squash has the old schema. This version cannot open
it. To restore it, deploy a release built from a commit before the squash, for
example `e5d144f` for the preceding two-migration schema, and restore the backup there.

Add schema changes as new migrations (`002_...`). Do not change an applied
migration.

## Deploy with Docker

Build and run:

```sh
docker build -t hoopline:latest .
docker run --rm -p 5050:5050 -v "$(pwd)/data:/data" hoopline:latest
```

The included `Dockerfile` is production-ready for persistent SQLite at `/data/hoopline.db`.

## SQLite backup strategy

Hoopline leaves the journal mode unchanged. New file databases use SQLite's default rollback journal (`DELETE`). An existing database set to WAL stays in WAL mode. Do not copy a live database file. A plain copy can be torn when the app writes during the copy.

### In-app copies

Hostim archives the volume once per day at 18:27 UTC. The archive is a file copy, not a snapshot. Thus, the archived `hoopline.db` can be torn. To make sure that each archive contains a consistent database, the app writes its own copies:

- **Where:** in the `backups` directory next to the database file. In production, this is `/data/backups`.
- **When:** one copy for each two-hour UTC period. Periods start at even UTC hours. The name is `hoopline-YYYY-MM-DDTHH.db`, with the UTC date and start hour of the period, for example `hoopline-2026-12-04T18.db`. The app checks every minute. It writes the copy for the current period when the copy is missing, also directly after a start. Thus, the 18:00 copy exists before the 18:27 archive.
- **Retention:** the app keeps the newest 8 copies (16 hours). It deletes only older files with this exact name pattern. It also deletes its own temporary files that are older than one day. It does not delete other files in the directory. Retention is best effort: if it cannot delete a file, it continues with the next file and logs one `database backup retention could not remove` line. The copy is still valid. A copy with a period after the current period stays and does not count toward the 8 copies. The app logs a warning with its name. Check the clock and delete the file by hand.
- **Disabled copies:** the app writes no copies for a memory database (`sqlite::memory:`), for a `file:` URI filename, or for a database URL that it cannot parse. It logs one `database backups disabled` line at start.
- **Permissions:** the container entrypoint creates `/data/backups` and gives it to `appuser`. If `appuser` cannot write to it, the entrypoint prints a warning and the app starts. Only the copies fail.

The app writes each copy with `VACUUM INTO`. This command reads the database in one read transaction and takes no write lock. In rollback-journal mode, a write can start during the copy, but its commit waits until the copy ends. For a small database, this takes milliseconds. The app writes to a unique temporary file first. Then it runs `PRAGMA integrity_check` on the copy and renames the file to its final name. A rename does not expose a partial file. During a deploy, two app processes can write the same copy at the same time. This is safe because both copies are consistent. A failure removes the temporary file and writes one `database backup failed` line to the log. The app then retries after 10 minutes. Thus, while the problem continues, the log gets one failure line every 10 minutes. If the app cannot remove the temporary file, it also writes one `database backup could not remove` line. A failure does not stop the app or game creation.

### Manual backup script

`scripts/backup-sqlite.sh` remains for manual backups. No scheduled job runs it. The script uses `sqlite3 .backup`. This is safe while the app runs. The script requires `sqlite3` and exits with status 1 if it is missing. The Docker image includes `sqlite3` and the script at `/app/scripts/backup-sqlite.sh`.

```sh
./scripts/backup-sqlite.sh /data/hoopline.db /data/backups
```

The script writes `hoopline-<timestamp>.db` files. The in-app retention does not delete these files. The script deletes `hoopline-*.db` files that are older than `RETENTION_DAYS` (default 14 days).

### Restore a backup

1. Stop the app. Make sure that no other app process uses the volume, for example during a deploy.
2. Optional: to keep the current database, move `hoopline.db` and its `-journal`, `-wal`, and `-shm` files together to a separate directory.
3. Copy the backup over `hoopline.db`.
4. Delete `hoopline.db-journal`, `hoopline.db-wal`, and `hoopline.db-shm` if they exist. These files belong to the old database and can damage the restored database.
5. Start the app.

```sh
cp /data/backups/hoopline-YYYY-MM-DDTHH.db /data/hoopline.db
rm -f /data/hoopline.db-journal /data/hoopline.db-wal /data/hoopline.db-shm
```
