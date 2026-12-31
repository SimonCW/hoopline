//! Language selection and copy for pages, fragments, and notifications.

use std::{convert::Infallible, future::ready};

use axum::{
    Extension, Form,
    extract::{FromRequestParts, OriginalUri, State},
    http::{HeaderMap, HeaderValue, Uri, header, request::Parts},
    response::Response,
};
use serde::Deserialize;
use sqlx::SqlitePool;
use uuid::Uuid;

use chrono::{DateTime, Datelike, NaiveDate, Utc};

use crate::{
    Brand,
    error::AppError,
    identity, identity_redirect,
    models::{BookingStatus, Slot},
    push,
};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Locale {
    #[default]
    En,
    De,
}

impl Locale {
    pub(crate) const fn code(self) -> &'static str {
        self.pick("en", "de")
    }

    pub(crate) const fn pick<'a>(self, en: &'a str, de: &'a str) -> &'a str {
        match self {
            Self::En => en,
            Self::De => de,
        }
    }

    pub(crate) const fn text(self) -> &'static Copybook {
        match self {
            Self::En => &EN,
            Self::De => &DE,
        }
    }

    pub(crate) fn from_code(value: &str) -> Option<Self> {
        match value {
            "en" => Some(Self::En),
            "de" => Some(Self::De),
            _ => None,
        }
    }

    pub(crate) fn from_headers(headers: &HeaderMap) -> Self {
        if let Some(locale) =
            identity::cookie_value(headers, "hoopline_lang").and_then(Self::from_code)
        {
            return locale;
        }
        let mut best = (0.0, Self::En);
        for item in headers
            .get_all(header::ACCEPT_LANGUAGE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(','))
        {
            let (tag, params) = item.trim().split_once(';').unwrap_or((item.trim(), ""));
            let primary = tag.trim().split('-').next().unwrap_or_default();
            let locale = if primary.eq_ignore_ascii_case("de") {
                Self::De
            } else if primary.eq_ignore_ascii_case("en") {
                Self::En
            } else {
                continue;
            };
            let quality = if params.is_empty() {
                1.0
            } else {
                params
                    .trim()
                    .strip_prefix("q=")
                    .and_then(|value| value.trim().parse::<f32>().ok())
                    .unwrap_or_default()
            };
            if quality <= 1.0 && quality > best.0 {
                best = (quality, locale);
            }
        }
        best.1
    }

    /// Formats the start and end of a game relative to the application clock.
    pub(crate) fn game_time(self, slot: &Slot) -> String {
        slot.local_start().map_or_else(
            || slot.datetime.clone(),
            |time| self.relative_time(time, slot.local_end(), crate::clock::now()),
        )
    }

    /// Formats a Berlin time as "Today", "Tomorrow" or a short date, relative to `now`.
    ///
    /// With an `end`, the clock part is a range such as "20:00–22:00". The year
    /// appears only when the date is not in the current Berlin year.
    pub(crate) fn relative_time(
        self,
        time: DateTime<chrono_tz::Tz>,
        end: Option<DateTime<chrono_tz::Tz>>,
        now: DateTime<Utc>,
    ) -> String {
        self.format_game_time(time, end, now, true)
    }

    /// Formats a Berlin time as a short date, never as "Today" or "Tomorrow".
    ///
    /// Use it inside a sentence. The year rule is the same as in [`Self::relative_time`].
    pub(crate) fn absolute_time(
        self,
        time: DateTime<chrono_tz::Tz>,
        end: Option<DateTime<chrono_tz::Tz>>,
        now: DateTime<Utc>,
    ) -> String {
        self.format_game_time(time, end, now, false)
    }

    fn format_game_time(
        self,
        time: DateTime<chrono_tz::Tz>,
        end: Option<DateTime<chrono_tz::Tz>>,
        now: DateTime<Utc>,
        relative: bool,
    ) -> String {
        let today = now.with_timezone(&chrono_tz::Europe::Berlin).date_naive();
        let date = time.date_naive();
        let clock = match end {
            Some(end) => format!("{}–{}", time.format("%H:%M"), end.format("%H:%M")),
            None => time.format("%H:%M").to_string(),
        };
        let day = if !relative {
            None
        } else if date == today {
            Some(self.pick("Today", "Heute"))
        } else if today.succ_opt() == Some(date) {
            Some(self.pick("Tomorrow", "Morgen"))
        } else {
            None
        };
        let same_year = date.year() == today.year();
        match (self, day) {
            (_, Some(day)) => format!("{day} · {clock}"),
            // English days have no leading zero, for example "Mon, 7 Dec".
            (Self::En, None) if same_year => format!("{} · {clock}", time.format("%a, %-d %b")),
            (Self::En, None) => format!("{} · {clock}", time.format("%a, %-d %b %Y")),
            // German numeric dates keep two digits, for example "Mo., 07.12.".
            (Self::De, None) => {
                let date = if same_year {
                    time.format("%d.%m.")
                } else {
                    time.format("%d.%m.%Y")
                };
                format!("{}, {date} · {clock}", Self::german_weekday(time))
            }
        }
    }

    fn german_weekday(time: DateTime<chrono_tz::Tz>) -> &'static str {
        ["Mo.", "Di.", "Mi.", "Do.", "Fr.", "Sa.", "So."]
            [time.weekday().num_days_from_monday() as usize]
    }

    pub(crate) fn theme_awarded(self, award: &crate::themes::Award) -> String {
        let games = award.milestone;
        let name = award.name;
        match self {
            Self::En => format!(
                "Congrats on {games} games without a game-day cancellation! You earned the {name} theme."
            ),
            Self::De => format!(
                "Glückwunsch zu {games} Spielen ohne Absage am Spieltag! Du hast das Design {name} freigeschaltet."
            ),
        }
    }

    pub(crate) fn local_time(self, time: DateTime<chrono_tz::Tz>) -> String {
        match self {
            Self::En => time.format("%a, %d %b %Y · %H:%M").to_string(),
            Self::De => format!(
                "{}, {} Uhr",
                Self::german_weekday(time),
                time.format("%d.%m.%Y · %H:%M")
            ),
        }
    }

    pub(crate) fn week_label(self, monday: Option<&NaiveDate>) -> String {
        let Some(monday) = monday else {
            return String::new();
        };
        match self {
            Self::En => format!("Week of {}", monday.format("%-d %b %Y")),
            Self::De => format!("Woche ab {}", monday.format("%d.%m.%Y")),
        }
    }

    pub(crate) fn booking_status(self, slot: &Slot, user: Option<&Uuid>) -> String {
        let text = self.text();
        match slot.booking_status(user.copied()) {
            BookingStatus::Waiting(place) => match self {
                Self::En => format!("Waitlist #{place}"),
                Self::De => format!("Warteliste: Platz {place}"),
            },
            BookingStatus::Confirmed => text.confirmed.into(),
            BookingStatus::Started => text.started.into(),
            BookingStatus::Open { spots_left } => match (self, spots_left) {
                (Self::En, 1) => "1 spot left".into(),
                (Self::En, _) => format!("{spots_left} spots left"),
                (Self::De, 1) => "Noch 1 Platz frei".into(),
                (Self::De, _) => format!("Noch {spots_left} Plätze frei"),
            },
            BookingStatus::WaitlistOpen {
                waiting,
                max_waitlist,
            } => match self {
                Self::En => format!("Full · waitlist {waiting}/{max_waitlist}"),
                Self::De => format!("Voll · Warteliste {waiting}/{max_waitlist}"),
            },
            BookingStatus::Full => text.lists_full.into(),
        }
    }

    pub(crate) fn roster_summary(self, slot: &Slot) -> String {
        let players = slot.players.len();
        let waiting = slot.waitlist.len();
        match self {
            Self::En => {
                let player = if players == 1 { "player" } else { "players" };
                format!("{players} {player} · {waiting} waiting")
            }
            Self::De => format!("{players} auf der Spielerliste · {waiting} auf der Warteliste"),
        }
    }

    /// Counts the members who left the player list of a game.
    pub(crate) fn cancellation_summary(self, slot: &Slot) -> String {
        let count = slot.departures.len();
        match (self, count) {
            (Self::En, 1) => "1 cancellation".into(),
            (Self::En, _) => format!("{count} cancellations"),
            (Self::De, 1) => "1 Absage".into(),
            (Self::De, _) => format!("{count} Absagen"),
        }
    }

    /// The question on the cancel confirmation page for members without JavaScript.
    pub(crate) fn cancel_question(self, slot: &Slot) -> String {
        // Inside a sentence, "Today" would need a lower-case letter. Use the date.
        let game = slot.local_start().map_or_else(
            || slot.datetime.clone(),
            |time| self.absolute_time(time, slot.local_end(), crate::clock::now()),
        );
        let venue = &slot.venue;
        match self {
            Self::En => format!("Cancel your booking for {game} at {venue}?"),
            Self::De => format!("Anmeldung für {game} ({venue}) zurückziehen?"),
        }
    }

    pub(crate) fn map_label(self, venue: &str) -> String {
        match self {
            Self::En => format!("{venue} (opens map in a new tab)"),
            Self::De => format!("{venue} (öffnet die Karte in einem neuen Tab)"),
        }
    }

    pub(crate) fn move_up(self, name: &str) -> String {
        match self {
            Self::En => format!("Move {name} up"),
            Self::De => format!("{name} nach oben verschieben"),
        }
    }

    pub(crate) fn move_down(self, name: &str) -> String {
        match self {
            Self::En => format!("Move {name} down"),
            Self::De => format!("{name} nach unten verschieben"),
        }
    }

    pub(crate) fn remove_member(self, name: &str) -> String {
        match self {
            Self::En => format!("Remove {name}"),
            Self::De => format!("{name} entfernen"),
        }
    }

    pub(crate) fn admin_login_help(self, name: &str) -> String {
        match self {
            Self::En => format!("Enter the admin password to open the admin UI as {name}."),
            Self::De => {
                format!("Gib das Admin-Passwort ein, um den Admin-Bereich als {name} zu öffnen.")
            }
        }
    }

    pub(crate) fn delete_member_named(self, name: &str) -> String {
        match self {
            Self::En => format!("Delete {name}"),
            Self::De => format!("{name} löschen"),
        }
    }

    pub(crate) fn delete_member_question(self, name: &str) -> String {
        match self {
            Self::En => format!("Delete {name}?"),
            Self::De => format!("{name} löschen?"),
        }
    }

    pub(crate) fn save_schedule(self, venue: &str) -> String {
        match self {
            Self::En => format!("Save {venue}"),
            Self::De => format!("{venue} speichern"),
        }
    }

    pub(crate) fn weekdays(self) -> [(i64, &'static str); 7] {
        let t = self.text();
        [
            (1, t.monday),
            (2, t.tuesday),
            (3, t.wednesday),
            (4, t.thursday),
            (5, t.friday),
            (6, t.saturday),
            (7, t.sunday),
        ]
    }

    pub(crate) fn release_summary(self, next: DateTime<Utc>, monday: NaiveDate) -> String {
        let next = next.with_timezone(&chrono_tz::Europe::Berlin);
        let sunday = monday + chrono::Days::new(6);
        match self {
            Self::En => format!(
                "{} Berlin time opens games for {} to {}",
                next.format("%d.%m.%Y %H:%M"),
                monday.format("%d.%m.%Y"),
                sunday.format("%d.%m.%Y")
            ),
            Self::De => format!(
                "Am {} um {} Uhr (Berliner Zeit) werden die Spiele vom {} bis {} freigegeben.",
                next.format("%d.%m.%Y"),
                next.format("%H:%M"),
                monday.format("%d.%m.%Y"),
                sunday.format("%d.%m.%Y")
            ),
        }
    }

    pub(crate) fn booking_saved(self, status: &str, alerts: &str) -> String {
        let message = match self {
            Self::En => format!("Booking saved. {status}."),
            Self::De => format!("Anmeldung gespeichert. {status}."),
        };
        if alerts.is_empty() {
            message
        } else {
            format!("{message} {alerts}")
        }
    }

    pub(crate) fn games_created(self, count: i64) -> String {
        match (self, count) {
            (Self::En, 1) => "Created 1 game.".into(),
            (Self::En, _) => format!("Created {count} games."),
            (Self::De, 1) => "1 Spiel erstellt.".into(),
            (Self::De, _) => format!("{count} Spiele erstellt."),
        }
    }

    pub(crate) fn promotion_message(
        self,
        time: DateTime<chrono_tz::Tz>,
        venue: &str,
        brand: Brand,
    ) -> String {
        let time = self.local_time(time);
        let app = brand.name();
        match self {
            Self::En => format!(
                "You moved off the waitlist for {time} at {venue}. Open {app} to check your booking."
            ),
            Self::De => format!(
                "Du bist für das Spiel nachgerückt: {time}, {venue}. Öffne {app}, um deine Anmeldung zu prüfen."
            ),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Language {
    pub(crate) brand: Brand,
    pub(crate) locale: Locale,
    pub(crate) text: &'static Copybook,
    pub(crate) return_to: String,
}

impl Language {
    pub(crate) fn branded(&self, copy: &str) -> String {
        copy.replace("{app}", self.brand.name())
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Language {
    type Rejection = Infallible;

    fn from_request_parts(
        parts: &mut Parts,
        _: &S,
    ) -> impl Future<Output = Result<Self, Self::Rejection>> {
        let locale = parts
            .extensions
            .get::<Locale>()
            .copied()
            .unwrap_or_else(|| Locale::from_headers(&parts.headers));
        let uri = parts
            .extensions
            .get::<OriginalUri>()
            .map_or(&parts.uri, |uri| &uri.0);
        let return_to = uri.path_and_query().map_or("/", |value| value.as_str());
        ready(Ok(Self {
            brand: parts.extensions.get::<Brand>().copied().unwrap_or_default(),
            locale,
            text: locale.text(),
            return_to: page_path(return_to).unwrap_or("/").to_owned(),
        }))
    }
}

fn page_path(value: &str) -> Option<&str> {
    let (target, fragment) = value
        .split_once('#')
        .map_or((value, None), |(target, fragment)| (target, Some(fragment)));
    let uri: Uri = target.parse().ok()?;
    if uri.scheme().is_some() || uri.authority().is_some() {
        return None;
    }
    let path = uri.path();
    if let Some(fragment) = fragment
        && !(path == "/slots"
            && fragment
                .strip_prefix("slot-")
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())))
    {
        return None;
    }
    let is_game_editor = path
        .strip_prefix("/admin/slots/")
        .and_then(|id| id.strip_suffix("/edit"))
        .is_some_and(|id| id.parse::<i64>().is_ok());
    let is_cancel_page = path
        .strip_prefix("/slots/")
        .and_then(|id| id.strip_suffix("/cancel"))
        .is_some_and(|id| id.parse::<i64>().is_ok());
    let is_member_page = path
        .strip_prefix("/admin/members/")
        .map(|rest| rest.strip_suffix("/delete").unwrap_or(rest))
        .is_some_and(|id| id.parse::<uuid::Uuid>().is_ok());
    (matches!(
        path,
        "/" | "/slots" | "/admin/login" | "/admin/schedule" | "/admin/members"
    ) || is_game_editor
        || is_cancel_page
        || is_member_page)
        .then_some(value)
}

#[derive(Deserialize)]
pub(crate) struct LanguageForm {
    locale: Locale,
    return_to: String,
}

pub(crate) async fn change_language(
    State(pool): State<SqlitePool>,
    Extension(push_config): Extension<push::Config>,
    uri: Uri,
    headers: HeaderMap,
    Form(form): Form<LanguageForm>,
) -> Result<Response, AppError> {
    crate::origin::check_form_post(&headers, &uri, push_config.origin.as_deref())?;
    push::update_language(&pool, &headers, form.locale).await?;
    let mut response = identity_redirect(&headers, page_path(&form.return_to).unwrap_or("/"));
    let secure = if crate::secure_cookies() {
        "; Secure"
    } else {
        ""
    };
    let cookie = HeaderValue::from_str(&format!(
        "hoopline_lang={}; Max-Age=31536000; Path=/; HttpOnly; SameSite=Lax{secure}",
        form.locale.code()
    ))?;
    response.headers_mut().append(header::SET_COOKIE, cookie);
    Ok(response)
}

macro_rules! copybook {
    ($($key:ident: $en:literal, $de:literal;)*) => {
        pub(crate) struct Copybook {
            $(pub(crate) $key: &'static str,)*
        }
        const EN: Copybook = Copybook { $($key: $en,)* };
        const DE: Copybook = Copybook { $($key: $de,)* };
    };
}

copybook! {
    language: "Language (reloads page)", "Sprache (Seite lädt neu)";
    apply_language: "Apply language", "Sprache übernehmen";
    skip_to_content: "Skip to content", "Zum Inhalt";
    enable_javascript: "Booking works without JavaScript. To sign in, type your name exactly as it is saved. Name suggestions, the refresh button, waitlist alerts, themes, and the admin editors need JavaScript.", "Die Anmeldung zu Spielen funktioniert ohne JavaScript. Gib deinen Namen genau so ein, wie er gespeichert ist. Namensvorschläge, die Schaltfläche zum Aktualisieren, Wartelisten-Benachrichtigungen, Designs und die Admin-Bearbeitung brauchen JavaScript.";
    install: "Install {app}", "{app} installieren";
    install_button: "Install", "Installieren";
    dismiss_install: "Dismiss install banner", "Installationshinweis ausblenden";
    install_ios_notifications: "On iPhone and iPad, you need the Home Screen app to get waitlist notifications.", "Auf dem iPhone und iPad brauchst du die App auf dem Home-Bildschirm, um Wartelisten-Benachrichtigungen zu erhalten.";
    install_phone: "Open your browser menu and choose Install app or Add to Home screen.", "Öffne das Browsermenü und wähle „App installieren“ oder „Zum Startbildschirm hinzufügen“.";
    install_ios: "On iPhone or iPad, choose Share → Add to Home Screen. Look in the browser menu if you do not see Share. Turn on Open as Web App if shown, then tap Add. Open {app} from your Home Screen.", "Wähle auf dem iPhone oder iPad „Teilen“ → „Zum Home-Bildschirm“. Wenn du „Teilen“ nicht siehst, öffne das Browsermenü. Aktiviere falls verfügbar „Als Web-App öffnen“ und tippe auf „Hinzufügen“. Öffne {app} vom Home-Bildschirm.";
    install_other: "On other devices, use your browser's install or add to home screen option. {app} needs an internet connection. Select your name again in the installed app.", "Nutze auf anderen Geräten die Installationsfunktion deines Browsers oder füge {app} zum Startbildschirm hinzu. {app} braucht eine Internetverbindung. Wähle deinen Namen in der installierten App erneut aus.";
    theme: "Choose a theme", "Design auswählen";
    dismiss_theme_award: "Dismiss", "Ausblenden";
    light: "Simple light", "Schlicht und hell";
    dark: "Simple dark", "Schlicht und dunkel";
    tagline: "{app} · Fair queues. More basketball.", "{app} · Faire Wartelisten. Mehr Basketball.";
    photo_credits: "Photo credits", "Fotonachweise";
    image_credits: "Image credits", "Bildnachweise";
    credits_rockets: "The Houston wallpaper is AI-generated. Previously shared reference photos:", "Das Houston-Hintergrundbild wurde mit KI erstellt. Zuvor veröffentlichte Referenzfotos:";
    credits_bulls: "The Chicago wallpaper is AI-generated. Previously shared reference photos:", "Das Chicago-Hintergrundbild wurde mit KI erstellt. Zuvor veröffentlichte Referenzfotos:";
    credits_germany: "This AI-generated wallpaper is an artistic interpretation, not a photograph of the 2025 final. It is faded and tinted for this theme.", "Dieses KI-generierte Hintergrundbild ist eine künstlerische Darstellung, kein Foto des Finales 2025. Es wurde aufgehellt und eingefärbt.";
    credits_references: "Reference photos identified by the creator:", "Vom Ersteller genannte Referenzfotos:";
    credits_illustration: "AI-generated illustration, faded and tinted. No Creative Commons license has been established. Team branding and player likenesses may have separate rights.", "KI-generierte Illustration, aufgehellt und eingefärbt. Es ist keine Creative-Commons-Lizenz bekannt. Für Teamlogos und Spielerabbildungen können eigene Rechte gelten.";
    credits_alba: "AI-generated illustration, faded and tinted; it is not a documentary photograph. No Creative Commons license has been established. Team branding and player likenesses may have separate rights.", "KI-generierte Illustration, aufgehellt und eingefärbt. Sie ist kein dokumentarisches Foto. Es ist keine Creative-Commons-Lizenz bekannt. Für Teamlogos und Spielerabbildungen können eigene Rechte gelten.";
    choose_name: "Choose your name", "Wähle deinen Namen";
    next_up: "You're up next", "Du bist dran";
    welcome_intro: "Choose your name to see the next games.", "Wähle deinen Namen, um die nächsten Spiele zu sehen.";
    your_name: "Your name", "Dein Name";
    type_name: "Start typing your name", "Gib deinen Namen ein";
    matching_members: "Matching members", "Passende Namen";
    continue_label: "Continue", "Weiter";
    identity_help: "Use your own name. We will remember it on this device.", "Verwende deinen eigenen Namen. Wir merken ihn uns auf diesem Gerät.";
    new_here: "New here? Add a new member", "Neu hier? Neuen Namen hinzufügen";
    new_member_name: "New member name", "Name des neuen Mitglieds";
    avoid_duplicates: "Check the matching names first to avoid duplicates.", "Prüfe zuerst die Namensvorschläge, um doppelte Einträge zu vermeiden.";
    create_continue: "Create and continue", "Hinzufügen und weiter";
    logout: "Log out", "Abmelden";
    refresh_slots: "Refresh slots", "Spiele aktualisieren";
    next_games: "Upcoming slots", "Nächste Spiele";
    leave_admin: "Leave Admin", "Admin-Bereich verlassen";
    admin_ui: "Admin UI", "Admin-Bereich";
    admin_mode: "Admin mode", "Admin-Modus";
    edit_schedule: "Edit recurring schedule", "Spielplan bearbeiten";
    generate_games: "Generate open games", "Freigegebene Spiele erstellen";
    generate_games_help: "Hoopline creates released games every minute. Use this button to create them now and to see which games were skipped.", "Hoopline erstellt freigegebene Spiele jede Minute. Mit dieser Schaltfläche erstellst du sie sofort und siehst, welche Spiele übersprungen wurden.";
    no_games: "No upcoming slots", "Keine anstehenden Spiele";
    no_games_help: "Please check again soon. New games open on Sunday evening.", "Schau bald wieder vorbei. Neue Spiele werden am Sonntagabend freigegeben.";
    enable_alerts: "Notify me if I move up", "Benachrichtige mich, wenn ich nachrücke";
    alert_off: "Promotion alerts are off on this device", "Benachrichtigungen zum Nachrücken sind auf diesem Gerät aus";
    alert_hint: "Allow notifications to get an alert if you move up.", "Erlaube Benachrichtigungen, um vom Nachrücken zu erfahren.";
    changed_game: "Changed game", "Geändertes Spiel";
    player_list: "Players", "Spielerliste";
    waitlist: "Waitlist", "Warteliste";
    edit_game: "Edit this game", "Spiel bearbeiten";
    game_started_help: "This game has started. Signups are closed.", "Das Spiel hat begonnen. Die Anmeldung ist geschlossen.";
    select_to_join: "Select your name to join", "Wähle deinen Namen, um dich anzumelden";
    confirm_cancel: "Cancel your booking? If you join again, you will go to the end of the current list.", "Anmeldung zurückziehen? Wenn du dich erneut anmeldest, kommst du ans Ende der aktuellen Liste.";
    cancel_booking: "Cancel booking", "Anmeldung zurückziehen";
    keep_booking: "Keep booking", "Anmeldung behalten";
    cancel_requeue_help: "If you join again, you will go to the end of the current list.", "Wenn du dich erneut anmeldest, kommst du ans Ende der aktuellen Liste.";
    signup: "Sign Up", "Anmelden";
    join_waitlist: "Join Waitlist", "Auf die Warteliste";
    lists_full: "Player list and waitlist are full.", "Spielerliste und Warteliste sind voll.";
    add_a_member: "Add a member", "Mitglied hinzufügen";
    member: "Member", "Mitglied";
    select_member: "Select a member", "Mitglied auswählen";
    admin_search_placeholder: "Type a member name", "Namen eingeben";
    admin_search_none: "No matching members.", "Keine passenden Mitglieder.";
    admin_search_one: "1 matching member.", "1 passendes Mitglied.";
    admin_search_many: "{count} matching members.", "{count} passende Mitglieder.";
    admin_search_selected: "{name} selected. Choose the list, then Add member.", "{name} ausgewählt. Wähle die Liste und dann „Mitglied hinzufügen“.";
    admin_search_required: "Select a member from the suggestions.", "Wähle ein Mitglied aus den Vorschlägen.";
    admin_add_placement: "The member gets a free player place. When the player list is full, the member goes on the waitlist.", "Das Mitglied bekommt einen freien Platz auf der Spielerliste. Wenn die Spielerliste voll ist, kommt es auf die Warteliste.";
    auto_promote_admin: "A waitlisted member moves up automatically when a player is removed.", "Wenn du jemanden von der Spielerliste entfernst, rückt automatisch ein Mitglied von der Warteliste nach.";
    add_member: "Add member", "Mitglied hinzufügen";
    who_plays: "Who's playing?", "Wer spielt mit?";
    no_players: "No players yet. Be the first to join.", "Noch keine Anmeldungen. Melde dich als Erste oder Erster an.";
    confirm_remove_player: "Remove this player?", "Diese Person von der Spielerliste entfernen?";
    remove: "Remove", "Entfernen";
    no_waiters: "No one waiting.", "Niemand auf der Warteliste.";
    up: "Up", "Nach oben";
    down: "Down", "Nach unten";
    confirm_remove_waiter: "Remove this waitlist member?", "Dieses Mitglied von der Warteliste entfernen?";
    cancellations: "Cancellations", "Absagen";
    cancellations_help: "Members who left the player list of this game. The list shows the name, the date and the time. A cancellation can have many reasons.", "Mitglieder, die nicht mehr auf der Spielerliste dieses Spiels stehen. Die Liste zeigt den Namen, das Datum und die Uhrzeit. Eine Absage kann viele Gründe haben.";
    removed_by_admin: "removed by admin", "vom Admin entfernt";
    waitlist_help: "First in line moves up automatically when a player cancels. Check your booking here. Promotion alerts depend on this device and may not arrive.", "Wird ein Platz frei, rückt die erste Person auf der Warteliste automatisch nach. Prüfe deine Anmeldung hier. Ob Benachrichtigungen ankommen, hängt von diesem Gerät ab.";
    admin_login: "Admin login", "Admin-Anmeldung";
    password: "Password", "Passwort";
    enter_admin: "Enter admin UI", "Admin-Bereich öffnen";
    back_to_games: "Back to games", "Zurück zu den Spielen";
    recurring_schedule: "Recurring schedule", "Regelmäßiger Spielplan";
    schedule_help: "Changes apply only to newly created games. Existing games and bookings stay unchanged. Pausing stops new games only. A different weekday can create another game in the current window.", "Änderungen gelten nur für neu erstellte Spiele. Bestehende Spiele und Anmeldungen bleiben unverändert. Eine Pause verhindert nur neue Spiele. Ein anderer Wochentag kann im aktuellen Zeitraum ein zusätzliches Spiel erzeugen.";
    weekday: "Weekday", "Wochentag";
    monday: "Monday", "Montag";
    tuesday: "Tuesday", "Dienstag";
    wednesday: "Wednesday", "Mittwoch";
    thursday: "Thursday", "Donnerstag";
    friday: "Friday", "Freitag";
    saturday: "Saturday", "Samstag";
    sunday: "Sunday", "Sonntag";
    berlin_time: "Berlin time", "Berliner Zeit";
    duration_minutes: "Length in minutes", "Dauer in Minuten";
    location: "Location", "Spielort";
    map_link: "Maps link (optional)", "Kartenlink (optional)";
    player_capacity: "Player capacity", "Plätze auf der Spielerliste";
    waitlist_capacity: "Waitlist capacity", "Plätze auf der Warteliste";
    active: "Active", "Aktiv";
    add_a_recurring_game: "Add a recurring game", "Ein regelmäßiges Spiel hinzufügen";
    add_recurring_game: "Add recurring game", "Regelmäßiges Spiel hinzufügen";
    sunday_release: "Sunday release", "Freigabe am Sonntag";
    release_help: "Games open on Sunday for the week starting eight days later. Already open games remain available.", "Am Sonntag werden die Spiele für die Woche freigegeben, die acht Tage später beginnt. Bereits freigegebene Spiele bleiben verfügbar.";
    sunday_release_time: "Sunday release time in Berlin", "Freigabezeit am Sonntag (Berliner Zeit)";
    save_release_time: "Save release time", "Freigabezeit speichern";
    manage_members: "Manage members", "Mitglieder verwalten";
    members_title: "Members", "Mitglieder";
    members_help: "Choose a member to change the name or to delete the member.", "Wähle ein Mitglied, um den Namen zu ändern oder das Mitglied zu löschen.";
    you_marker: "(you)", "(du)";
    back_to_members: "Back to members", "Zurück zu den Mitgliedern";
    change_name: "Change name", "Namen ändern";
    change_name_help: "Bookings stay with the member. Tell the member the new name. They need it to sign in on a new device.", "Die Anmeldungen bleiben beim Mitglied. Sag dem Mitglied den neuen Namen. Es braucht ihn für die Anmeldung auf einem neuen Gerät.";
    new_name: "New name", "Neuer Name";
    save_member_name: "Save name", "Namen speichern";
    member_renamed: "The name is saved.", "Der Name ist gespeichert.";
    upcoming_bookings: "Bookings for upcoming games:", "Anmeldungen für kommende Spiele:";
    delete_member: "Delete member", "Mitglied löschen";
    delete_member_help: "Use this when someone no longer plays.", "Verwende das, wenn jemand nicht mehr spielt.";
    delete_self_blocked: "You cannot delete yourself.", "Du kannst dich nicht selbst löschen.";
    delete_member_consequences: "This deletes the member and all of their bookings. The first person on each waitlist moves up. You cannot undo this.", "Das löscht das Mitglied und alle seine Anmeldungen. Die erste Person auf jeder Warteliste rückt nach. Du kannst das nicht rückgängig machen.";
    keep_member: "Keep member", "Mitglied behalten";
    member_deleted: "The member is deleted.", "Das Mitglied ist gelöscht.";
    back_to_admin: "Back to admin games", "Zurück zu den Spielen im Admin-Bereich";
    reload_values: "Reload latest values", "Aktuelle Werte laden";
    edit_game_help: "Times use Europe/Berlin. This changes one game only.", "Alle Uhrzeiten sind Berliner Zeit. Du änderst nur dieses Spiel.";
    date: "Date", "Datum";
    time: "Time", "Uhrzeit";
    bookings_question: "What should happen to the bookings?", "Was soll mit den Anmeldungen passieren?";
    keep_bookings: "Keep all bookings", "Alle Anmeldungen behalten";
    clear_bookings: "Clear all bookings", "Alle Anmeldungen löschen";
    clear_help: "Clearing removes players and waitlist members. No notifications are sent.", "Beim Löschen werden die Spielerliste und die Warteliste geleert. Es werden keine Benachrichtigungen verschickt.";
    save_game: "Save game", "Spiel speichern";
    request_failed: "Request failed", "Anfrage fehlgeschlagen";
    back_to_slots: "Back to slots", "Zurück zu den Spielen";
    confirmed: "Confirmed 🏀", "Dabei 🏀";
    started: "Slot has started", "Spiel hat begonnen";
    booking_cancelled: "Booking cancelled. You are no longer on this list.", "Anmeldung zurückgezogen. Du stehst nicht mehr auf der Liste.";
    player_removed: "Player removed. The waitlist has been updated.", "Person entfernt. Die Warteliste wurde aktualisiert.";
    member_added_to_players: "Member added to the player list.", "Mitglied zur Spielerliste hinzugefügt.";
    member_added_to_waitlist: "Member added to the waitlist.", "Mitglied zur Warteliste hinzugefügt.";
    waitlist_updated: "Waitlist updated.", "Warteliste aktualisiert.";
    alert_failed_booking: "Alerts could not be enabled. Check your booking here.", "Benachrichtigungen konnten nicht aktiviert werden. Prüfe deine Anmeldung hier.";
    alert_on: "Promotion alerts are on for this device.", "Benachrichtigungen zum Nachrücken sind auf diesem Gerät aktiv.";
    wrong_password: "Incorrect password.", "Falsches Passwort.";
    too_many_attempts: "Too many attempts for this member. Try again in 15 minutes.", "Zu viele Versuche für dieses Mitglied. Versuche es in 15 Minuten erneut.";
    push_promotion: "You're playing! 🏀", "Du spielst mit! 🏀";
    push_test: "{app} test alert", "{app}-Testnachricht";
    push_test_body: "Promotion alerts are enabled on this device.", "Benachrichtigungen zum Nachrücken sind auf diesem Gerät aktiv.";
    controls_failed: "Booking controls could not load. Check your connection and reload this page.", "Die Anmeldefunktionen konnten nicht geladen werden. Prüfe deine Verbindung und lade diese Seite neu.";
    preparing_booking: "Preparing booking. Booking controls are temporarily unavailable.", "Die Anmeldung wird vorbereitet. Die Bedienelemente sind vorübergehend nicht verfügbar.";
    opening_games: "Opening your games.", "Deine Spiele werden geöffnet.";
    refreshing_games: "Updating slots. Booking controls are temporarily unavailable.", "Die Spiele werden aktualisiert. Die Bedienelemente sind vorübergehend nicht verfügbar.";
    saving_changes: "Saving changes. Booking controls are temporarily unavailable.", "Die Änderungen werden gespeichert. Die Bedienelemente sind vorübergehend nicht verfügbar.";
    request_fallback: "Request failed. Refresh and check your booking before trying again.", "Die Anfrage ist fehlgeschlagen. Aktualisiere die Spiele und prüfe deine Anmeldung, bevor du es erneut versuchst.";
    connection_failed: "Connection failed. We could not confirm your booking. Refresh and check your status before trying again.", "Die Verbindung ist fehlgeschlagen. Deine Anmeldung konnte nicht bestätigt werden. Aktualisiere die Spiele und prüfe deine Anmeldung, bevor du es erneut versuchst.";
    refreshed: "Upcoming slots refreshed.", "Die nächsten Spiele wurden aktualisiert.";
    clear_confirm: "Clear all player and waitlist bookings? No notifications will be sent.", "Alle Anmeldungen auf der Spielerliste und der Warteliste löschen? Es werden keine Benachrichtigungen verschickt.";
    search_none: "No matching names. Add a new member below.", "Keine passenden Namen. Füge unten einen neuen Namen hinzu.";
    search_one: "1 matching name. Select yours, then continue.", "1 passender Name. Wähle deinen Namen und fahre fort.";
    search_many: "{count} matching names. Select yours, then continue.", "{count} passende Namen. Wähle deinen Namen und fahre fort.";
    search_selected: "{name} selected. Choose Continue.", "{name} ausgewählt. Wähle „Weiter“.";
    alerts_stale: "Log out and select your name again to set up alerts on this device.", "Melde dich ab und wähle deinen Namen erneut, um Benachrichtigungen auf diesem Gerät einzurichten.";
    alerts_unavailable: "Alerts are unavailable. Check your booking here.", "Benachrichtigungen sind nicht verfügbar. Prüfe deine Anmeldung hier.";
    alerts_install: "On iPhone or iPad, choose Share → Add to Home Screen. Select Open as Web App if offered, then open {app} there and select your name.", "Wähle auf dem iPhone oder iPad „Teilen“ → „Zum Home-Bildschirm“. Aktiviere falls verfügbar „Als Web-App öffnen“. Öffne {app} dann vom Home-Bildschirm und wähle deinen Namen.";
    alerts_unsupported: "This browser cannot receive alerts. Check your booking here.", "Dieser Browser kann keine Benachrichtigungen empfangen. Prüfe deine Anmeldung hier.";
    alerts_blocked: "Allow notifications in your browser or device settings.", "Erlaube Benachrichtigungen in den Einstellungen deines Browsers oder Geräts.";
    alerts_help: "Get an alert if you move up. Check your booking here if no alert arrives.", "Lass dich benachrichtigen, wenn du nachrückst. Prüfe deine Anmeldung hier, wenn keine Benachrichtigung ankommt.";
    setting_up_alerts: "Setting up alerts…", "Benachrichtigungen werden eingerichtet …";
    alerts_setup_failed: "Alerts could not be enabled. Try again.", "Benachrichtigungen konnten nicht aktiviert werden. Versuche es erneut.";
}

#[cfg(test)]
mod tests {
    use super::Locale;
    use crate::models::{RosterEntry, Slot};
    use uuid::Uuid;

    fn player(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn game(starts_at: &str, players: u128, waiting: u128) -> Slot {
        let entry = |user_id| RosterEntry {
            user_id: player(user_id),
            name: format!("Member {user_id}"),
        };
        Slot {
            id: 1,
            revision: 0,
            is_override: false,
            datetime: starts_at.into(),
            starts_at: chrono::DateTime::parse_from_rfc3339(starts_at)
                .ok()
                .map(|time| time.with_timezone(&chrono::Utc)),
            venue: "Court".into(),
            map_url: String::new(),
            max_players: 10,
            max_waitlist: 5,
            duration_minutes: 120,
            players: (1..=players).map(entry).collect(),
            waitlist: (101..101 + waiting).map(entry).collect(),
            departures: Vec::new(),
        }
    }

    #[test]
    fn cancellation_summary_counts_departures_in_both_languages() {
        use crate::models::Departure;
        let departure = Departure {
            name: "Member 1".into(),
            occurred_at: chrono::Utc::now(),
            by_admin: false,
        };
        let mut slot = game("2099-01-05T19:00:00Z", 1, 0);
        assert_eq!(Locale::En.cancellation_summary(&slot), "0 cancellations");
        assert_eq!(Locale::De.cancellation_summary(&slot), "0 Absagen");
        slot.departures = vec![departure.clone()];
        assert_eq!(Locale::En.cancellation_summary(&slot), "1 cancellation");
        assert_eq!(Locale::De.cancellation_summary(&slot), "1 Absage");
        slot.departures = vec![departure.clone(), departure];
        assert_eq!(Locale::En.cancellation_summary(&slot), "2 cancellations");
        assert_eq!(Locale::De.cancellation_summary(&slot), "2 Absagen");
    }

    #[test]
    fn booking_status_names_one_clear_state_in_both_languages() {
        let future = "2099-01-05T19:00:00Z";
        let cases = [
            (
                game(future, 0, 0),
                None,
                "10 spots left",
                "Noch 10 Plätze frei",
            ),
            (
                game(future, 9, 0),
                Some(500),
                "1 spot left",
                "Noch 1 Platz frei",
            ),
            (
                game(future, 10, 2),
                Some(500),
                "Full · waitlist 2/5",
                "Voll · Warteliste 2/5",
            ),
            (
                game(future, 10, 5),
                Some(500),
                "Player list and waitlist are full.",
                "Spielerliste und Warteliste sind voll.",
            ),
            (game(future, 10, 5), Some(3), "Confirmed 🏀", "Dabei 🏀"),
            (
                game(future, 10, 5),
                Some(102),
                "Waitlist #2",
                "Warteliste: Platz 2",
            ),
            (
                game("2000-01-05T19:00:00Z", 3, 0),
                Some(500),
                "Slot has started",
                "Spiel hat begonnen",
            ),
        ];
        for (slot, user, english, german) in cases {
            let user = user.map(player);
            assert_eq!(Locale::En.booking_status(&slot, user.as_ref()), english);
            assert_eq!(Locale::De.booking_status(&slot, user.as_ref()), german);
        }
    }

    #[test]
    fn game_dates_are_relative_and_omit_the_current_year() {
        use chrono::TimeZone;
        let berlin = |y, m, d, h| {
            chrono_tz::Europe::Berlin
                .with_ymd_and_hms(y, m, d, h, 0, 0)
                .single()
                .unwrap()
        };
        // 23:30 Berlin time on 9 December.
        let now = chrono::Utc
            .with_ymd_and_hms(2026, 12, 9, 22, 30, 0)
            .unwrap();
        let cases = [
            (berlin(2026, 12, 9, 20), "Today · 20:00", "Heute · 20:00"),
            (
                berlin(2026, 12, 10, 20),
                "Tomorrow · 20:00",
                "Morgen · 20:00",
            ),
            (
                berlin(2026, 12, 17, 20),
                "Thu, 17 Dec · 20:00",
                "Do., 17.12. · 20:00",
            ),
            (
                berlin(2027, 1, 4, 20),
                "Mon, 4 Jan 2027 · 20:00",
                "Mo., 04.01.2027 · 20:00",
            ),
        ];
        for (time, english, german) in cases {
            assert_eq!(Locale::En.relative_time(time, None, now), english);
            assert_eq!(Locale::De.relative_time(time, None, now), german);
        }
        let end = Some(berlin(2026, 12, 17, 21) + chrono::TimeDelta::minutes(45));
        assert_eq!(
            Locale::En.relative_time(berlin(2026, 12, 17, 20), end, now),
            "Thu, 17 Dec · 20:00–21:45"
        );
        assert_eq!(
            Locale::De.relative_time(berlin(2026, 12, 9, 20), end, now),
            "Heute · 20:00–21:45"
        );
        // 00:30 Berlin time on 10 December: Berlin midnight decides "today", not UTC midnight.
        let late = chrono::Utc
            .with_ymd_and_hms(2026, 12, 9, 23, 30, 0)
            .unwrap();
        assert_eq!(
            Locale::En.relative_time(berlin(2026, 12, 10, 20), None, late),
            "Today · 20:00"
        );
        let new_year = chrono::Utc
            .with_ymd_and_hms(2026, 12, 31, 12, 0, 0)
            .unwrap();
        assert_eq!(
            Locale::En.relative_time(berlin(2027, 1, 1, 20), None, new_year),
            "Tomorrow · 20:00"
        );
        // Inside a sentence, the date replaces "Today".
        assert_eq!(
            Locale::En.absolute_time(berlin(2026, 12, 9, 20), None, now),
            "Wed, 9 Dec · 20:00"
        );
        assert_eq!(
            Locale::De.absolute_time(berlin(2026, 12, 9, 20), None, now),
            "Mi., 09.12. · 20:00"
        );
        // German game times have no "Uhr", also with an end time.
        let end = berlin(2026, 12, 8, 21) + chrono::Duration::minutes(45);
        assert_eq!(
            Locale::De.absolute_time(berlin(2026, 12, 8, 20), Some(end), now),
            "Di., 08.12. · 20:00–21:45"
        );
    }

    #[test]
    fn today_follows_berlin_dates_across_daylight_saving_changes() {
        use chrono::TimeZone;
        let berlin = |y, m, d, h| {
            chrono_tz::Europe::Berlin
                .with_ymd_and_hms(y, m, d, h, 0, 0)
                .single()
                .unwrap()
        };
        // 00:30 Berlin time (CET) on 28 March 2027; clocks go forward at 02:00.
        let spring = chrono::Utc
            .with_ymd_and_hms(2027, 3, 27, 23, 30, 0)
            .unwrap();
        assert_eq!(
            Locale::En.relative_time(berlin(2027, 3, 28, 20), None, spring),
            "Today · 20:00"
        );
        assert_eq!(
            Locale::De.relative_time(berlin(2027, 3, 29, 20), None, spring),
            "Morgen · 20:00"
        );
        // 00:30 Berlin time (CEST) on 31 October 2027; clocks go back at 03:00.
        let autumn = chrono::Utc
            .with_ymd_and_hms(2027, 10, 30, 22, 30, 0)
            .unwrap();
        let start = berlin(2027, 10, 31, 20);
        assert_eq!(
            Locale::En.relative_time(start, Some(start + chrono::TimeDelta::minutes(105)), autumn),
            "Today · 20:00–21:45"
        );
    }

    #[test]
    fn capacity_bar_marks_a_full_player_list() {
        let open = game("2099-01-05T19:00:00Z", 4, 0);
        assert_eq!(open.player_fill_percent(), 40);
        assert!(!open.players_full());
        assert_eq!(open.status_kind(None), "open");
        let full = game("2099-01-05T19:00:00Z", 10, 1);
        assert_eq!(full.player_fill_percent(), 100);
        assert!(full.players_full());
        assert_eq!(full.status_kind(None), "full");
        assert_eq!(full.status_kind(Some(player(101))), "booked");
    }

    #[test]
    fn admin_roster_labels_name_the_member_in_both_languages() {
        assert_eq!(Locale::En.remove_member("Ana"), "Remove Ana");
        assert_eq!(Locale::De.remove_member("Ana"), "Ana entfernen");
    }
}
