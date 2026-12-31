# Public cancellations per game

Status: agreed with the owner and implemented in the same branch. Section 3
records the shipped rules. Two rules changed during the review; see the notes
marked "Review" below.

Source request (admin): "Historie pro Spieltag (wer hat wann zugesagt, abgesagt,
nachgerückt). Muss nicht für alle sichtbar sein. Würde auch reichen im
Admin-Bereich."

The owner decided to make the cancellation part public. A public list
discourages a sign-up on a whim followed by a pull-out a few hours before the
game. Such pull-outs drop the game below 15 players.

## 1. Scope

**In scope:** an expandable **Cancellations** section on each public game card,
below **Who's playing?**. It names each member who left the player list of that
game, and when.

**Out of scope, for a later session:** the admin history page with sign-ups,
promotions, and admin actions for one game. That covers "zugesagt" and
"nachgerückt" from the original request. Do not build it here, and do not add an
admin route in this work.

No new table and no migration.

## 2. The data is already there

`activity_log` records every booking change in the same transaction as the
booking. Each row holds `occurred_at`, `kind`, actor, subject, `slot_id`, and a
`details` JSON with `list`, `position`, `booking_id`, and
`caused_by_activity_id`.

This feature reads two kinds:

| Kind | Use |
| --- | --- |
| `booking.cancelled` | the member cancelled |
| `admin.removed` | an admin removed the member |

So the work is query, template, and copy. Not schema.

Two limits to accept:

- History starts when the activity log shipped. Older games have no rows.
- The list only lives while the game card is on the page. `list_slots_at`
  returns games from the current Berlin day onward, so an entry disappears the
  next day. The later admin page gives longer history.

## 3. Rules

These rules decide what a visitor sees. They matter more than the code.

**Included:** a departure from the **player list** of this game
(`json_extract(details, '$.list') = 'players'`), by `booking.cancelled` or by
`admin.removed`. An admin removal counts, because a member must not dodge the
list by asking an admin to remove them.

**Excluded:**

- Departures from the **waitlist**. A waiter who leaves takes no spot from the
  team. Listing them would be noise and would discourage waitlist sign-ups.
- Removals caused by **Edit this game** (`details.reason = 'game_edit_clear'`).
  The admin cleared the roster. That is not a pull-out.
- Members who hold **any booking for this game now**, on the player list or the
  waitlist. A mis-click plus a new sign-up must not mark a member.
- A departure that a later **Edit this game** clear undid. Review: a member who
  cancelled, signed up again, and then lost that booking to an admin roster
  clear must not get the old mark back. A later player-list departure of their
  own still counts.

**Per member, one row:** the most recent departure. A cancel, re-signup, cancel
sequence shows one entry with the latest time.

**Each row shows:** the member's current name, and the local date and time of
the departure. Nothing else. No time before tip-off, no "late" label, no colour
warning, and no count per member. The list reports facts. The reader draws the
conclusion.

**The "by admin" mark:** show a neutral mark when the actor is not the subject.
It is attribution, not judgement, and it tells the reader that the member may
have cancelled by message instead of in the app. Review: the mark follows the
actor, not the activity kind, so an admin who removes their own booking is not
marked as an admin removal.

**Name:** join `users` on `subject_user_id` and use the current name. Fall back
to the `subject_name` snapshot when the member was deleted. A renamed member
must not appear publicly under an old name.

**Order:** newest first.

**Empty state:** hide the whole section when the game has no departure. An
empty "Cancellations" heading on every card adds noise.

## 4. Risks and limits, to state in the PR and the README

- **Name selection is not authentication.** Anyone can select another name and
  cancel. The roster already carries this risk, but a public cancellation list
  leaves a visible mark against a named person. This is the main new risk.
- **A cancellation is not bad faith.** Illness and injury look the same as a
  whim. This is why the copy stays neutral and carries no score.
- **The social effect can backfire.** A member who fears the list can also stop
  signing up early. Watch this after the release and be ready to remove it.
- **Privacy scope.** The public section exposes a name, a timestamp, and the
  "by admin" flag. It must not expose `details`, booking IDs, actor names, or
  any game that is not on the page.
- The README says the log "has no log UI or public log endpoint". That sentence
  becomes false. Update it in the same PR.

## 5. Implementation

### 5.1 Query layer

New module `src/history.rs`, or an addition to `src/activity.rs`.

```rust
/// A member who left the player list of a game.
pub(crate) struct Departure {
    /// Current name. The snapshot name when the member was deleted.
    pub name: String,
    pub occurred_at: DateTime<Utc>,
    /// True when an admin removed the member.
    pub by_admin: bool,
}
```

`departures_for_slots(pool, slot_ids) -> HashMap<i64, Vec<Departure>>`.
One query with an `IN` list over the displayed game IDs. No N+1. The
`activity_log_slot_time` index covers `slot_id`.

Put the SQL in the README behind a `<!-- readme-query: ... -->` marker. The test
helper in `src/activity/tests.rs:420` extracts README SQL and runs it, so the
documented query and the shipped query stay the same.

### 5.2 Model and loading

- `src/models.rs`: add `pub departures: Vec<Departure>` to `Slot`. Four
  construction sites need the new field (`src/db.rs:1284`, `src/models.rs:227`,
  `src/i18n.rs:703`, and tests).
- Fill the field in `db::list_slots_at` and `db::find_slot`, after
  `slots_from_rows`. All five card renders in `src/lib.rs` go through
  `find_slot`, so the HTMX card fragment after a cancel shows the new entry at
  once, with no handler changes.

### 5.3 Template and copy

- `templates/slot_card.html`: a new `<details class="cancellations">` after the
  roster block, inside the same card. Reuse the roster list markup and styles.
  Put a count in the summary, as the roster summary does. Render nothing when
  `slot.departures` is empty.
- `src/i18n.rs`: EN and DE copy for the section title, the summary count, the
  "by admin" mark, and the accessible name of the section. Add a date and time
  format helper beside the existing `Locale` time helpers.
- `assets/`: small CSS only. No new layout.

### 5.4 No-JavaScript path

The section is a plain `<details>`. It works without JavaScript. After a plain
form cancel, the HTTP 303 reloads `/slots#slot-<id>`, which renders the new
entry.

## 6. Tests

- **Unit** (`src/activity/tests.rs`): own cancellation is listed; waitlist
  departure is not; a `game_edit_clear` removal is not; `admin.removed` is
  listed with `by_admin`; a re-signup to the player list suppresses the entry;
  a re-signup to the waitlist also suppresses it; two departures collapse to
  the latest; a renamed member shows the new name; a deleted member keeps the
  snapshot name; the README query and the shipped query agree.
- **Integration** (`tests/integration.rs`): cancel over HTTP, then the card
  fragment contains the name in the cancellations block; a visitor with no name
  selected also sees it; a game with no departure renders no section.
- **Browser** (`tests/scenarios/`): the section expands and names the member;
  the no-JavaScript cancel path shows the entry after the redirect.
- No race test. The write path does not change.

Run `just verify` first, then `just test-ui` and `just test-e2e`, then
`just test-all` before merge.

## 7. Order of work

1. Query layer plus unit tests against the README query.
2. `Slot.departures` and the loading in `db.rs`.
3. The card section, copy in both languages, integration test.
4. Browser scenario test.
5. README: replace "It has no log UI or public log endpoint", and document the
   public section, its rules, and the query.
