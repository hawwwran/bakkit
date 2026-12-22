// SPDX-License-Identifier: AGPL-3.0-or-later
//! Every sentence the window shows, in English and in Czech, and the
//! formatting of sizes and times. Nothing here decides anything: which
//! sentence is true is `facts`' business.
//!
//! The 24 recovery words are not here and are never translated: they come
//! from the pinned English word list.

use chrono::{DateTime, Datelike, FixedOffset, Local, Timelike};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    En,
    Cs,
}

impl Lang {
    /// The language of the session, from the usual environment variables;
    /// English for everything that is not Czech.
    pub fn of_session() -> Self {
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
            .unwrap_or_default();
        if locale.starts_with("cs") {
            Self::Cs
        } else {
            Self::En
        }
    }

    const fn pick(self, english: &'static str, czech: &'static str) -> &'static str {
        match self {
            Self::En => english,
            Self::Cs => czech,
        }
    }

    /// One of the three forms a Czech noun takes after a number, or one
    /// of the two an English one takes.
    fn count(self, n: u64, english: [&str; 2], czech: [&str; 3]) -> String {
        let form = match self {
            Self::En => english[usize::from(n != 1)],
            Self::Cs => match n {
                1 => czech[0],
                2..=4 => czech[1],
                _ => czech[2],
            },
        };
        format!("{n} {form}")
    }
}

/// The time a screen is drawn at, and the zone its times are shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    pub now: i64,
    /// Seconds east of UTC, for tests and screenshots; the system's zone
    /// with its rules otherwise.
    fixed_offset: Option<i32>,
}

impl Clock {
    pub fn system() -> Self {
        Self {
            now: chrono::Utc::now().timestamp(),
            fixed_offset: None,
        }
    }

    pub const fn fixed(now: i64, seconds_east: i32) -> Self {
        Self {
            now,
            fixed_offset: Some(seconds_east),
        }
    }

    fn local(&self, unix_seconds: i64) -> DateTime<FixedOffset> {
        let utc = DateTime::from_timestamp(unix_seconds, 0).unwrap_or_default();
        match self.fixed_offset.and_then(FixedOffset::east_opt) {
            Some(zone) => utc.with_timezone(&zone),
            None => utc.with_timezone(&Local).fixed_offset(),
        }
    }
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// A date and time in the clock's zone: `3 Dec 2026, 14:05`.
pub fn date_time(lang: Lang, clock: &Clock, unix_seconds: i64) -> String {
    let at = clock.local(unix_seconds);
    let (hour, minute) = (at.hour(), at.minute());
    match lang {
        Lang::En => format!(
            "{} {} {}, {hour:02}:{minute:02}",
            at.day(),
            MONTHS[at.month0() as usize],
            at.year()
        ),
        Lang::Cs => format!(
            "{}. {}. {} {hour}:{minute:02}",
            at.day(),
            at.month(),
            at.year()
        ),
    }
}

/// The same moment as the server counts it: `2026-12-03 13:05 UTC`.
pub fn utc(unix_seconds: i64) -> String {
    let at = DateTime::from_timestamp(unix_seconds, 0).unwrap_or_default();
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02} UTC",
        at.year(),
        at.month(),
        at.day(),
        at.hour(),
        at.minute()
    )
}

/// A deadline: local time first, the server's own beside it.
pub fn deadline(lang: Lang, clock: &Clock, unix_seconds: i64) -> String {
    format!(
        "{} ({})",
        date_time(lang, clock, unix_seconds),
        utc(unix_seconds)
    )
}

/// How long ago, or how far ahead, in the largest unit that fits.
fn span(lang: Lang, seconds: i64) -> String {
    let seconds = seconds.unsigned_abs();
    match seconds {
        0..60 => lang
            .pick("less than a minute", "méně než minuta")
            .to_owned(),
        60..3600 => lang.count(
            seconds / 60,
            ["minute", "minutes"],
            ["minuta", "minuty", "minut"],
        ),
        3600..86_400 => lang.count(
            seconds / 3600,
            ["hour", "hours"],
            ["hodina", "hodiny", "hodin"],
        ),
        _ => lang.count(seconds / 86_400, ["day", "days"], ["den", "dny", "dní"]),
    }
}

pub fn ago(lang: Lang, clock: &Clock, unix_seconds: i64) -> String {
    let passed = clock.now - unix_seconds;
    if passed < 60 {
        return lang.pick("just now", "právě teď").to_owned();
    }
    match lang {
        Lang::En => format!("{} ago", span(lang, passed)),
        Lang::Cs => format!("před {}", span_instrumental(passed)),
    }
}

/// Czech "před" takes the instrumental: "před 5 minutami".
fn span_instrumental(seconds: i64) -> String {
    let seconds = seconds.unsigned_abs();
    let (n, one, many) = match seconds {
        0..3600 => (seconds / 60, "minutou", "minutami"),
        3600..86_400 => (seconds / 3600, "hodinou", "hodinami"),
        _ => (seconds / 86_400, "dnem", "dny"),
    };
    format!("{n} {}", if n == 1 { one } else { many })
}

pub fn remaining(lang: Lang, clock: &Clock, unix_seconds: i64) -> String {
    let left = unix_seconds - clock.now;
    if left <= 0 {
        return lang
            .pick("the time has passed", "lhůta uplynula")
            .to_owned();
    }
    match lang {
        Lang::En => format!("{} left", span(lang, left)),
        Lang::Cs => format!("zbývá {}", span(lang, left)),
    }
}

/// Decimal units, as storage is sold and as DESIGN.md's examples read.
pub fn bytes(lang: Lang, bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    let number = if unit == 0 || value >= 100.0 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    };
    let number = match lang {
        Lang::En => number,
        Lang::Cs => number.replace('.', ","),
    };
    format!("{number} {}", UNITS[unit])
}

pub fn files(lang: Lang, n: u64) -> String {
    lang.count(n, ["file", "files"], ["soubor", "soubory", "souborů"])
}

// Headlines

pub const fn not_set_up(lang: Lang) -> &'static str {
    lang.pick("Bakkit is not set up yet", "Bakkit ještě není nastaven")
}

pub const fn not_set_up_detail(lang: Lang) -> &'static str {
    lang.pick(
        "Connect this computer to your backup server to start.",
        "Začněte připojením tohoto počítače k záložnímu serveru.",
    )
}

pub const fn locked(lang: Lang) -> &'static str {
    lang.pick("Bakkit is locked", "Bakkit je zamčen")
}

pub const fn nothing_backed_up_meanwhile(lang: Lang) -> &'static str {
    lang.pick(
        "Nothing is backed up until the keyring is unlocked.",
        "Dokud není klíčenka odemčena, nic se nezálohuje.",
    )
}

pub const fn access_revoked(lang: Lang) -> &'static str {
    lang.pick(
        "This computer no longer has access",
        "Tento počítač už nemá přístup",
    )
}

pub const fn backups_kept(lang: Lang) -> &'static str {
    lang.pick(
        "Existing backups are kept.",
        "Stávající zálohy zůstávají zachovány.",
    )
}

pub const fn closure_pending(lang: Lang) -> &'static str {
    lang.pick("The account is being closed", "Účet se ruší")
}

pub const fn closure_stops_backups(lang: Lang) -> &'static str {
    lang.pick(
        "New backups have stopped. Restoring and cancelling the closure remain possible until removal begins.",
        "Nové zálohy se zastavily. Obnova i zrušení uzavření účtu jsou možné, dokud nezačne mazání.",
    )
}

pub fn closure_not_before(lang: Lang, clock: &Clock, at: i64) -> String {
    let when = deadline(lang, clock, at);
    match lang {
        Lang::En => format!(
            "New backups have stopped. Nothing is removed before {when}; until then you can restore, export and cancel the closure."
        ),
        Lang::Cs => format!(
            "Nové zálohy se zastavily. Nic nebude odstraněno dříve než {when}; do té doby lze obnovovat, exportovat a uzavření zrušit."
        ),
    }
}

pub const fn corruption(lang: Lang) -> &'static str {
    lang.pick(
        "Damaged backup data was found",
        "Byla nalezena poškozená data záloh",
    )
}

pub const fn quota_blocked(lang: Lang) -> &'static str {
    lang.pick("The storage is full", "Úložiště je plné")
}

pub const fn quota_explained(lang: Lang) -> &'static str {
    lang.pick(
        "Nothing old is removed to make room, and versions waiting for removal cannot be removed sooner",
        "Kvůli místu se nic starého neodstraňuje a verze čekající na odstranění nelze odstranit dříve",
    )
}

pub const fn error(lang: Lang) -> &'static str {
    lang.pick("Backing up does not work", "Zálohování nefunguje")
}

pub const fn paused(lang: Lang) -> &'static str {
    lang.pick("Backups are paused", "Zálohování je pozastaveno")
}

pub const fn offline(lang: Lang) -> &'static str {
    lang.pick("The server cannot be reached", "Server není dostupný")
}

pub const fn will_retry(lang: Lang) -> &'static str {
    lang.pick("Bakkit keeps trying.", "Bakkit to zkouší dál.")
}

pub fn kept_on_device(lang: Lang, n: u64) -> String {
    let changes = changes(lang, n);
    match lang {
        Lang::En => format!(
            "{changes} wait on this computer, encrypted. They are not protected until the server has them."
        ),
        Lang::Cs => format!(
            "{changes} čeká zašifrovaně na tomto počítači. Chráněné budou, až je převezme server."
        ),
    }
}

fn changes(lang: Lang, n: u64) -> String {
    lang.count(n, ["change", "changes"], ["změna", "změny", "změn"])
}

pub fn changes_waiting(lang: Lang, n: u64) -> String {
    let changes = changes(lang, n);
    match lang {
        Lang::En => format!("{changes} waiting to be backed up."),
        Lang::Cs => format!("{changes} čeká na zálohování."),
    }
}

pub const fn scanning(lang: Lang) -> &'static str {
    lang.pick("Looking through your folders", "Procházím vaše složky")
}

pub const fn uploading(lang: Lang) -> &'static str {
    lang.pick("Backing up", "Zálohuji")
}

pub const fn not_everything(lang: Lang) -> &'static str {
    lang.pick("Not everything is backed up", "Ne všechno je zálohováno")
}

pub fn problems_count(lang: Lang, n: u64) -> String {
    let problems = lang.count(
        n,
        ["problem", "problems"],
        ["problém", "problémy", "problémů"],
    );
    match lang {
        Lang::En => format!("{problems} to look at."),
        Lang::Cs => format!("{problems} k vyřešení."),
    }
}

pub fn folders_unavailable(lang: Lang, n: u64) -> String {
    match (lang, n) {
        (Lang::En, 1) => "1 folder is not available.".to_owned(),
        (Lang::En, _) => format!("{n} folders are not available."),
        (Lang::Cs, 1) => "1 složka není dostupná.".to_owned(),
        (Lang::Cs, 2..=4) => format!("{n} složky nejsou dostupné."),
        (Lang::Cs, _) => format!("{n} složek není dostupných."),
    }
}

pub const fn no_folder(lang: Lang) -> &'static str {
    lang.pick(
        "No folder is selected yet",
        "Zatím není vybrána žádná složka",
    )
}

pub const fn no_folder_detail(lang: Lang) -> &'static str {
    lang.pick(
        "Choose the folders Bakkit should back up.",
        "Vyberte složky, které má Bakkit zálohovat.",
    )
}

pub const fn nothing_to_back_up(lang: Lang) -> &'static str {
    lang.pick(
        "The selected folders have no files yet",
        "Vybrané složky zatím neobsahují žádné soubory",
    )
}

pub const fn protected(lang: Lang) -> &'static str {
    lang.pick("Your files are backed up", "Vaše soubory jsou zálohovány")
}

pub fn reading(lang: Lang, path: &str, read: u64, size: u64) -> String {
    let (read, size) = (bytes(lang, read), bytes(lang, size));
    match lang {
        Lang::En => format!("Reading {path}: {read} of {size}"),
        Lang::Cs => format!("Čtu {path}: {read} z {size}"),
    }
}

pub fn last_backup(lang: Lang, clock: &Clock, at: i64) -> String {
    let (when, ago) = (date_time(lang, clock, at), ago(lang, clock, at));
    match lang {
        Lang::En => format!("Last backup confirmed by the server: {when} ({ago})."),
        Lang::Cs => format!("Poslední záloha potvrzená serverem: {when} ({ago})."),
    }
}

pub const fn no_backup_yet(lang: Lang) -> &'static str {
    lang.pick(
        "The server has not confirmed a backup from this computer yet.",
        "Server zatím nepotvrdil žádnou zálohu z tohoto počítače.",
    )
}

// Banners

pub fn versions_pending(lang: Lang, n: u64) -> String {
    match (lang, n) {
        (Lang::En, 1) => "1 version is waiting to be removed".to_owned(),
        (Lang::En, _) => format!("{n} versions are waiting to be removed"),
        (Lang::Cs, 1) => "1 verze čeká na odstranění".to_owned(),
        (Lang::Cs, 2..=4) => format!("{n} verze čekají na odstranění"),
        (Lang::Cs, _) => format!("{n} verzí čeká na odstranění"),
    }
}

pub const fn pending_explained(lang: Lang) -> &'static str {
    lang.pick(
        "They can be recalled until the server begins removing them.",
        "Lze je vrátit, dokud je server nezačne odstraňovat.",
    )
}

pub fn first_not_before(lang: Lang, clock: &Clock, at: i64) -> String {
    let when = deadline(lang, clock, at);
    match lang {
        Lang::En => format!(
            "The first may be removed, but not before {when}. Until removal begins they can be recalled."
        ),
        Lang::Cs => format!(
            "První může být odstraněna, ne však dříve než {when}. Dokud mazání nezačne, lze je vrátit."
        ),
    }
}

// Capacity

pub fn capacity_used(lang: Lang, stored: u64, quota: u64) -> String {
    let (stored, quota) = (bytes(lang, stored), bytes(lang, quota));
    match lang {
        Lang::En => format!("{stored} of {quota} used"),
        Lang::Cs => format!("Využito {stored} z {quota}"),
    }
}

pub fn capacity_unlimited(lang: Lang, stored: u64) -> String {
    let stored = bytes(lang, stored);
    match lang {
        Lang::En => format!("{stored} used, no limit"),
        Lang::Cs => format!("Využito {stored}, bez limitu"),
    }
}

pub fn capacity_free(lang: Lang, free: u64) -> String {
    let free = bytes(lang, free);
    match lang {
        Lang::En => format!("{free} free"),
        Lang::Cs => format!("{free} volných"),
    }
}

pub fn capacity_reserved(lang: Lang, reserved: u64) -> String {
    let reserved = bytes(lang, reserved);
    match lang {
        Lang::En => format!("{reserved} reserved for uploads in progress"),
        Lang::Cs => format!("{reserved} vyhrazeno pro probíhající nahrávání"),
    }
}

pub fn capacity_pending(lang: Lang, pending: u64) -> String {
    let pending = bytes(lang, pending);
    match lang {
        Lang::En => format!(
            "Of what is used, {pending} belong to versions waiting to be removed. The space is free only after the server has removed them."
        ),
        Lang::Cs => format!(
            "Z využitého místa připadá {pending} na verze čekající na odstranění. Místo se uvolní, až je server skutečně odstraní."
        ),
    }
}

pub fn capacity_held(lang: Lang, held: u64) -> String {
    let held = bytes(lang, held);
    match lang {
        Lang::En => format!("Of what is used, {held} belong to versions you are holding."),
        Lang::Cs => format!("Z využitého místa připadá {held} na verze, které držíte."),
    }
}

// Folders

pub const fn folder_unavailable(lang: Lang) -> &'static str {
    lang.pick(
        "This folder is unavailable. Existing backups are kept.",
        "Tato složka není dostupná. Stávající zálohy zůstávají zachovány.",
    )
}

pub const fn folder_waiting(lang: Lang) -> &'static str {
    lang.pick("Waiting to be looked through", "Čeká na projití")
}

// Issues

pub fn issue_title(lang: Lang, kind: &str) -> &'static str {
    use bakkit_agent::agent::issue;
    match kind {
        issue::ROOT_UNAVAILABLE => folder_unavailable(lang),
        issue::UNREADABLE => lang.pick(
            "Part of a folder cannot be read",
            "Část složky nelze přečíst",
        ),
        issue::NOT_BACKED_UP => lang.pick(
            "Some names cannot be backed up",
            "Některé názvy nelze zálohovat",
        ),
        issue::FILE_CHANGING => lang.pick(
            "A file keeps changing while it is read",
            "Soubor se při čtení stále mění",
        ),
        issue::FILE_UNREADABLE => lang.pick("A file cannot be read", "Soubor nelze přečíst"),
        issue::FILE_FAILED => lang.pick(
            "A file could not be backed up",
            "Soubor se nepodařilo zálohovat",
        ),
        issue::MISSED_VERSIONS => lang.pick(
            "Some changes were not captured while offline",
            "Některé změny nebyly bez spojení zachyceny",
        ),
        issue::SPOOL_DAMAGED => lang.pick(
            "A change kept on this computer was damaged",
            "Změna uložená na tomto počítači byla poškozena",
        ),
        issue::VERSIONS_LEAVING => lang.pick(
            "Versions are waiting to be removed",
            "Verze čekají na odstranění",
        ),
        issue::SERVER_WENT_BACK => lang.pick(
            "The server went back to an earlier state",
            "Server se vrátil do dřívějšího stavu",
        ),
        issue::QUOTA => quota_blocked(lang),
        issue::WATCH_LIMIT => lang.pick(
            "Not every folder can be watched",
            "Nelze sledovat všechny složky",
        ),
        issue::ERROR => error(lang),
        _ => lang.pick(
            "Something needs your attention",
            "Něco vyžaduje vaši pozornost",
        ),
    }
}

/// Where the source of this program is, as the AGPL asks (gate G11).
pub const SOURCE_URL: &str = "https://github.com/hawwwran/bakkit";

pub fn source_code(lang: Lang) -> String {
    format!(
        "{} {SOURCE_URL}",
        lang.pick("Source code:", "Zdrojový kód:")
    )
}

// Everything below is the wording of the screens.

macro_rules! words {
    ($($name:ident: $english:literal, $czech:literal;)*) => {
        $(pub const fn $name(lang: Lang) -> &'static str {
            lang.pick($english, $czech)
        })*
    };
}

words! {
    // Shell
    footer_not_set_up: "Not connected to a server", "Bez připojení k serveru";
    footer_offline: "Server not reachable", "Server není dostupný";
    footer_locked: "Locked", "Zamčeno";
    footer_no_access: "No access", "Bez přístupu";
    footer_connected: "Connected", "Připojeno";
    footer_default_account: "Default account", "Výchozí účet";
    dismiss: "Dismiss", "Zavřít";
    cancel: "Cancel", "Zrušit";
    back: "Back", "Zpět";
    continue_: "Continue", "Pokračovat";
    working: "Working…", "Pracuji…";
    add: "Add", "Přidat";

    // Overview
    capacity: "Storage", "Úložiště";
    capacity_unknown: "The server has not been asked yet.", "Server zatím nebyl dotázán.";
    manage_folders: "Manage folders", "Spravovat složky";
    recent: "Recent activity", "Nedávná aktivita";
    nothing_recent: "Nothing to report.", "Není co hlásit.";
    all_activity: "All activity", "Veškerá aktivita";
    start_at_login_question: "Start Bakkit when you log in?", "Spouštět Bakkit po přihlášení?";
    start_at_login_detail: "Bakkit backs your folders up only while it runs. Started at login, it runs in the background from then on, without its window. You can change this in Settings.", "Bakkit zálohuje vaše složky, jen když běží. Když se spouští po přihlášení, běží od té chvíle na pozadí, bez okna. Změnit to můžete v Nastavení.";
    start_at_login: "Start at login", "Spouštět po přihlášení";
    not_now: "Not now", "Teď ne";

    // Folders
    folders_selected: "Backed-up folders", "Zálohované složky";
    folder_is_empty: "The folder really is empty", "Složka je opravdu prázdná";
    stop_backing_up: "Stop backing up", "Přestat zálohovat";
    add_folder: "Add a folder", "Přidat složku";
    add_folder_detail: "Everything in the folder is backed up, and every change after that.", "Zálohuje se celý obsah složky a poté každá změna.";
    choose_folder: "Choose a folder…", "Vybrat složku…";
    or_type_path: "Or type its path:", "Nebo zadejte její cestu:";
    path_placeholder: "/home/you/Documents", "/home/vy/Dokumenty";
    overlap_rule: "A folder inside another selected folder, or one that contains one, cannot be added: its files would be backed up twice.", "Složku uvnitř jiné vybrané složky, ani složku, která nějakou vybranou obsahuje, přidat nelze: soubory by se zálohovaly dvakrát.";
    remove_folder_title: "Stop backing up this folder?", "Přestat tuto složku zálohovat?";
    remove_folder_detail: "Existing versions will remain available. Nothing is removed from the backups, and nothing in the folder is touched.", "Stávající verze zůstanou dostupné. Ze záloh se nic neodstraní a obsahu složky se nic nedotkne.";
    confirm_empty_title: "Record this folder's files as deleted?", "Zaznamenat soubory této složky jako smazané?";
    confirm_empty_detail: "An empty or missing folder usually means a drive that is not connected, so Bakkit records nothing until you say so. If you confirm, every file of this folder is recorded as deleted. The versions backed up so far stay in the history and follow the server's retention rules.", "Prázdná nebo chybějící složka obvykle znamená nepřipojený disk, proto Bakkit nic nezaznamená, dokud to nepotvrdíte. Po potvrzení se všechny soubory této složky zaznamenají jako smazané. Dosud zálohované verze zůstanou v historii a řídí se pravidly uchovávání na serveru.";
    confirm_empty_button: "Record as deleted", "Zaznamenat jako smazané";

    // Activity
    filter_problems: "Problems", "Problémy";
    filter_all: "Everything", "Vše";
    no_problems: "No problems.", "Žádné problémy.";
    server_events: "Removals and account changes on the server", "Odstraňování a změny účtu na serveru";
    no_server_events: "The server has recorded none.", "Server žádné nezaznamenal.";

    // Settings
    connection: "Connection", "Připojení";
    server: "Server", "Server";
    account: "Account", "Účet";
    reconnect_detail: "To move to another server or account, or after this computer lost its access, connect again with the recovery words.", "Pro přechod na jiný server či účet, nebo když tento počítač ztratil přístup, se připojte znovu pomocí obnovovacích slov.";
    backup: "Backup", "Zálohování";
    backup_detail: "Changes are backed up as they happen, and every folder is looked through once an hour.", "Změny se zálohují průběžně a každá složka se jednou za hodinu celá projde.";
    pause: "Pause backups", "Pozastavit zálohování";
    policy: "History and protection", "Historie a ochrana";
    policy_read_only: "These rules are set on the server and cannot be changed here.", "Tato pravidla se nastavují na serveru a zde je změnit nelze.";
    policy_unknown: "The server has not been asked yet.", "Server zatím nebyl dotázán.";
    deletion_protection: "Deletion protection", "Ochrana před smazáním";
    history: "History", "Historie";
    removal_suspended: "The server's clock jumped and its administrator has not confirmed it yet. Until then the server removes nothing.", "Hodiny serveru poskočily a správce to zatím nepotvrdil. Do té doby server nic neodstraňuje.";
    security: "Security", "Zabezpečení";
    words_explained: "These words recover access to your backups. The server does not know them.", "Tato slova obnoví přístup k vašim zálohám. Server je nezná.";
    lost_device: "If this computer is lost, set Bakkit up on another one with the recovery words. Without the words the backups cannot be read by anyone.", "Když o tento počítač přijdete, nastavte Bakkit na jiném pomocí obnovovacích slov. Bez nich zálohy nepřečte nikdo.";
    close_account: "Close the account", "Uzavřít účet";
    close_account_detail: "Closing stops new backups and, after the server's protection period, removes all backups. Restore what you need first.", "Uzavření zastaví nové zálohy a po ochranné lhůtě serveru odstraní všechny zálohy. Nejprve si obnovte, co potřebujete.";
    close_account_button: "Close the account…", "Uzavřít účet…";
    closing_detail: "The account is being closed. Until removal begins you can cancel it.", "Účet se ruší. Dokud nezačne mazání, lze to zrušit.";
    cancel_closure: "Cancel account closure", "Zrušit uzavření účtu";
    cancel_closure_detail: "The account becomes active again with its history as it was. This computer has to be connected again with the recovery words before it can back up.", "Účet bude znovu aktivní s historií, jaká byla. Než bude tento počítač moci zálohovat, je třeba jej znovu připojit pomocí obnovovacích slov.";
    appearance: "Appearance", "Vzhled";
    theme_label: "Colours", "Barvy";
    language_label: "Language", "Jazyk";
    follow_system: "As the system", "Podle systému";
    light: "Light", "Světlé";
    dark: "Dark", "Tmavé";
    about: "About", "O aplikaci";
    about_detail: "Encrypted backup of your folders to a server you choose. Free software under the GNU AGPL, version 3 or later.", "Šifrovaná záloha vašich složek na server, který si zvolíte. Svobodný software pod licencí GNU AGPL verze 3 nebo novější.";
    quit: "Quit Bakkit", "Ukončit Bakkit";
    tray_open: "Open Bakkit", "Otevřít Bakkit";
    tray_review_pending: "Review pending deletion", "Zkontrolovat čekající odstranění";
    tray_review_closure: "Review account closure", "Zkontrolovat uzavření účtu";
    quit_title: "Quit Bakkit?", "Ukončit Bakkit?";
    starts_at_login: "Bakkit starts when you log in and backs up in the background.", "Bakkit se spouští po přihlášení a zálohuje na pozadí.";
    starts_when_opened: "Bakkit backs up while it runs: from when you open it until you quit it.", "Bakkit zálohuje, dokud běží: od chvíle, kdy ho otevřete, do jeho ukončení.";
    stop_starting_at_login: "Don't start at login", "Nespouštět po přihlášení";
    start_at_login_reason: "Bakkit backs your folders up in the background from the moment you log in.", "Bakkit zálohuje vaše složky na pozadí od chvíle, kdy se přihlásíte.";
    start_at_login_refused: "Bakkit may not start at login. It backs up while it runs; you can ask again in Settings.", "Spouštění po přihlášení nebylo povoleno. Bakkit zálohuje, dokud běží; požádat znovu můžete v Nastavení.";
    start_at_login_failed: "Starting at login could not be changed.", "Spouštění po přihlášení se nepodařilo změnit.";
    quit_detail: "Closing the window keeps Bakkit backing up in the background. Quitting stops it: nothing is backed up until Bakkit is started again.", "Po zavření okna Bakkit zálohuje dál na pozadí. Ukončením se zastaví: dokud Bakkit znovu nespustíte, nic se nezálohuje.";
    first_close_title: "Bakkit keeps backing up in the background", "Bakkit zálohuje dál na pozadí";
    first_close_detail: "Closing this window does not stop the backup. Open Bakkit again from your applications at any time. To stop it, choose Quit Bakkit, here or in Settings.", "Zavřením tohoto okna se zálohování nezastaví. Bakkit kdykoli znovu otevřete z nabídky aplikací. Chcete-li jej zastavit, zvolte Ukončit Bakkit, zde nebo v Nastavení.";
    keep_running: "Keep running", "Nechat běžet";

    // Setup
    setup_title: "Set up Bakkit", "Nastavení Bakkitu";
    setup_server: "Where is your backup server?", "Kde je váš záložní server?";
    setup_server_detail: "Bakkit asks the server what it supports. The recovery words are not needed yet.", "Bakkit se serveru zeptá, co podporuje. Obnovovací slova zatím nejsou potřeba.";
    server_address: "Server address", "Adresa serveru";
    alias: "Account name", "Název účtu";
    alias_placeholder: "leave empty for the default account", "pro výchozí účet nechte prázdné";
    alias_detail: "The name the server's administrator gave your account, if any.", "Název, který vašemu účtu dal správce serveru, pokud nějaký.";
    words_title: "Write these 24 words down", "Zapište si těchto 24 slov";
    words_keep: "Keep them on paper or in a password manager, away from this computer. They are shown only now, and nobody can show them to you again.", "Uložte je na papír nebo do správce hesel, mimo tento počítač. Zobrazí se pouze nyní a nikdo vám je už znovu ukázat nemůže.";
    words_copy: "Copy to clipboard", "Zkopírovat do schránky";
    words_copied: "Copied. Paste the words into a password manager now. Bakkit clears them from the clipboard after a minute, once this window is in front. A clipboard history may keep them: delete them there.", "Zkopírováno. Vložte slova hned do správce hesel. Bakkit je ze schránky smaže po minutě, jakmile bude toto okno v popředí. Historie schránky si je může ponechat: smažte je i tam.";
    words_written: "I have written the 24 words down", "Všech 24 slov mám zapsaných";
    confirm_title: "Check what you wrote down", "Zkontrolujte, co jste si zapsali";
    confirm_detail: "Type the words with these numbers. The storage is created only when they match.", "Zadejte slova s těmito čísly. Úložiště se vytvoří, až když budou souhlasit.";
    create_storage: "Create protected storage", "Vytvořit chráněné úložiště";
    recover_title: "Recover access", "Obnovit přístup";
    recover_detail: "This account already has backups. Enter its 24 recovery words to connect this computer.", "Tento účet už zálohy má. Zadejte jeho 24 obnovovacích slov a tento počítač se připojí.";
    recover_local: "The words are used on this computer only and are not sent to the server. Folders backed up from other computers appear under Restore; none is watched here until you add it.", "Slova se použijí jen na tomto počítači a na server se neposílají. Složky zálohované z jiných počítačů najdete v Obnově; žádná se zde nesleduje, dokud ji nepřidáte.";
    recover_button: "Recover access", "Obnovit přístup";
    connect_button: "Connect this computer", "Připojit tento počítač";
    words_placeholder: "the 24 words, separated by spaces", "24 slov oddělených mezerami";
    occupied_title: "Somebody else has just claimed this account", "Tento účet si právě zabral někdo jiný";
    occupied_detail: "The words you wrote down open nothing and can be thrown away. If the account is yours, recover access with its own words; otherwise ask the server's administrator for another account.", "Slova, která jste si zapsali, nic neotevírají a můžete je zahodit. Je-li účet váš, obnovte přístup jeho vlastními slovy; jinak požádejte správce serveru o jiný účet.";

    // Recovery words for one operation
    words_for_this: "Enter the recovery words. They are used for this one request and are not kept.", "Zadejte obnovovací slova. Použijí se pro tento jediný požadavek a neukládají se.";
    remove_version_title: "Remove this version?", "Odstranit tuto verzi?";
    remove_version_button: "Remove this version…", "Odstranit tuto verzi…";
    recall_title: "Keep this version?", "Ponechat tuto verzi?";
    recall_detail: "The version is taken off the list of removals and kept until you release the hold. It goes on using space.", "Verze se vyřadí ze seznamu k odstranění a zůstane, dokud držení neuvolníte. Dál zabírá místo.";
    recall_button: "Recall", "Vrátit";
    release_title: "Release the hold?", "Uvolnit držení?";
    release_detail: "If the retention rules no longer keep this version, it goes back on the list of removals and a new full protection period starts.", "Pokud pravidla uchovávání tuto verzi už nezachovávají, vrátí se na seznam k odstranění a začne nová plná ochranná lhůta.";
    release_button: "Release hold…", "Uvolnit držení…";
    unlock_title: "Read the backups with the recovery words", "Číst zálohy pomocí obnovovacích slov";
    unlock_detail: "This computer's own key is not accepted by the server at the moment. With the recovery words the backups can still be read and restored.", "Vlastní klíč tohoto počítače server nyní nepřijímá. Pomocí obnovovacích slov lze zálohy stále číst a obnovovat.";
    unlock_button: "Enter the recovery words…", "Zadat obnovovací slova…";

    // Restore
    reading_server: "Reading what the server has…", "Načítám, co má server…";
    cannot_read_server: "The backups could not be read", "Zálohy se nepodařilo načíst";
    not_read_yet: "The backups have not been read yet.", "Zálohy zatím nebyly načteny.";
    keys_shut: "Bakkit does not have its keys yet, so it cannot read the backups. The Overview says why.", "Bakkit zatím nemá své klíče, a proto zálohy nemůže načíst. Důvod najdete na Přehledu.";
    restore_unprotected: "The server gave no read lease for the whole restore: a version whose removal came due meanwhile may be among the files that were not restored.", "Server neposkytl zámek pro čtení na celou obnovu: mezi neobnovenými soubory může být verze, jejíž odstranění mezitím nastalo.";
    destination_not_whole: "Give the whole path of the folder to restore to, beginning with a slash (/home/…).", "Zadejte celou cestu ke složce, do které se má obnovit, začínající lomítkem (/home/…).";
    read_again: "Read again", "Načíst znovu";
    tab_files: "Files", "Soubory";
    tab_pending: "Pending deletion", "Čeká na odstranění";
    nothing_backed_up: "Nothing is backed up yet.", "Zatím není nic zálohováno.";
    search_placeholder: "Search in this folder's backup", "Hledat v záloze této složky";
    show_deleted: "Show deleted files", "Zobrazit smazané soubory";
    nothing_found: "No file matches.", "Žádný soubor neodpovídá.";
    folder_empty: "Nothing here.", "Nic tu není.";
    link: "Link", "Odkaz";
    deleted_on_device: "Deleted on the computer", "Smazáno v počítači";
    unreadable: "Cannot be read", "Nelze přečíst";
    kept: "Kept", "Uchováno";
    held: "Held by you: kept until you release the hold", "Držíte ji: zůstane, dokud držení neuvolníte";
    being_removed: "The server has begun removing it. It is too late to recall.", "Server ji začal odstraňovat. Na vrácení je pozdě.";
    restore_this: "Restore this version", "Obnovit tuto verzi";
    versions_of: "Versions", "Verze";
    unknown_time: "time unknown", "čas neznámý";
    restore_to: "Restore to", "Obnovit do";
    restore_rule: "Restored files go to a new place. A file that already exists there is never replaced; it is reported instead.", "Obnovené soubory se uloží na nové místo. Soubor, který tam už existuje, se nikdy nepřepíše; je ohlášen.";
    restoring: "Restoring…", "Obnovuji…";
    pending_rule: "These versions may be removed by the server, but not before the time shown; the server may get to it later. Until it begins, a version can be recalled.", "Tyto verze může server odstranit, ne však dříve než v uvedený čas; může se k tomu dostat i později. Dokud nezačne, lze verzi vrátit.";
    nothing_pending: "No version is waiting to be removed.", "Žádná verze nečeká na odstranění.";
}

pub fn screen(lang: Lang, screen: crate::model::Screen) -> &'static str {
    use crate::model::Screen;
    match screen {
        Screen::Overview => lang.pick("Overview", "Přehled"),
        Screen::Folders => lang.pick("Folders", "Složky"),
        Screen::Restore => lang.pick("Restore", "Obnova"),
        Screen::Activity => lang.pick("Activity", "Aktivita"),
        Screen::Settings => lang.pick("Settings", "Nastavení"),
    }
}

pub fn action(lang: Lang, action: crate::facts::Action) -> &'static str {
    use crate::facts::Action;
    match action {
        Action::SetUp => lang.pick("Set up", "Nastavit"),
        Action::RecoverAccess => lang.pick("Connect again…", "Připojit znovu…"),
        Action::AddFolder => lang.pick("Add a folder", "Přidat složku"),
        Action::BackUpNow => lang.pick("Back up now", "Zálohovat nyní"),
        Action::Resume => lang.pick("Resume backups", "Pokračovat v zálohování"),
        Action::Retry => lang.pick("Try again", "Zkusit znovu"),
        Action::ReviewProblems => lang.pick("Resolve issue", "Vyřešit problém"),
        Action::ReviewStorage => lang.pick("Review storage", "Zkontrolovat úložiště"),
        Action::ReviewPending => lang.pick("Review", "Zkontrolovat"),
        Action::ReviewClosure => lang.pick("Review or cancel", "Zkontrolovat nebo zrušit"),
    }
}

pub fn versions(lang: Lang, n: u64) -> String {
    lang.count(n, ["version", "versions"], ["verze", "verze", "verzí"])
}

pub fn word_number(lang: Lang, number: usize) -> String {
    match lang {
        Lang::En => format!("Word {number}"),
        Lang::Cs => format!("Slovo č. {number}"),
    }
}

pub fn support_code(lang: Lang, code: &str) -> String {
    match lang {
        Lang::En => format!("Support code: {code}"),
        Lang::Cs => format!("Kód pro podporu: {code}"),
    }
}

pub fn issue_seen(lang: Lang, clock: &Clock, first: i64, last: i64, count: u64) -> String {
    let (first, last) = (date_time(lang, clock, first), ago(lang, clock, last));
    match (lang, count) {
        (Lang::En, 0 | 1) => format!("Seen {last}."),
        (Lang::En, _) => format!("Seen {count} times since {first}, last {last}."),
        (Lang::Cs, 0 | 1) => format!("Zaznamenáno {last}."),
        (Lang::Cs, _) => format!("Zaznamenáno {count}× od {first}, naposledy {last}."),
    }
}

pub fn spool_use(lang: Lang, used: u64, budget: u64) -> String {
    let (used, budget) = (bytes(lang, used), bytes(lang, budget));
    match lang {
        Lang::En => format!(
            "While the server cannot be reached, changes are kept encrypted on this computer: {used} of at most {budget} in use."
        ),
        Lang::Cs => format!(
            "Když server není dostupný, změny se ukládají zašifrovaně na tomto počítači: využito {used} z nejvýše {budget}."
        ),
    }
}

fn days(lang: Lang, n: u64) -> String {
    lang.count(n, ["day", "days"], ["den", "dny", "dní"])
}

pub fn deletion_protection_value(lang: Lang, protection_days: u32) -> String {
    let period = days(lang, u64::from(protection_days));
    match lang {
        Lang::En => format!(
            "{period}. A version that is to be removed stays readable and can be recalled for that long."
        ),
        Lang::Cs => format!(
            "{period}. Verze určená k odstranění zůstává po tuto dobu čitelná a lze ji vrátit."
        ),
    }
}

/// The retention rule as the server applies it: the newest versions of
/// each window of time, and one a day further back. Never worded as a
/// maximum number of copies.
pub fn retention(lang: Lang, settings: &bakkit_protocol::RetentionSettings) -> String {
    if !settings.enabled {
        return lang
            .pick(
                "Every version is kept. The server removes none on its own.",
                "Uchovává se každá verze. Server sám žádnou neodstraňuje.",
            )
            .to_owned();
    }
    let hours = settings.window_seconds / 3600;
    let (per_window, horizon) = (settings.versions_per_window, settings.horizon_days);
    match lang {
        Lang::En => format!(
            "Of each file, the latest {per_window} versions in every {hours}-hour window are kept, and one recovery point per day before that, back to {horizon} days. Versions outside this wait out the deletion protection before they are removed."
        ),
        Lang::Cs => format!(
            "U každého souboru se uchovává posledních {per_window} verzí v každém {hours}hodinovém okně a starší denní body obnovy, nejdéle {horizon} dní zpět. Verze mimo tato pravidla před odstraněním vyčkají ochrannou lhůtu."
        ),
    }
}

pub fn as_of(lang: Lang, clock: &Clock, at: i64) -> String {
    let when = date_time(lang, clock, at);
    match lang {
        Lang::En => format!("As read {when}"),
        Lang::Cs => format!("Stav načtený {when}"),
    }
}

pub fn pending_not_before(lang: Lang, clock: &Clock, at: Option<i64>) -> String {
    match (lang, at) {
        (Lang::En, Some(at)) => format!(
            "Waiting to be removed, not before {}",
            deadline(lang, clock, at)
        ),
        (Lang::En, None) => "Waiting to be removed".to_owned(),
        (Lang::Cs, Some(at)) => format!(
            "Čeká na odstranění, ne dříve než {}",
            deadline(lang, clock, at)
        ),
        (Lang::Cs, None) => "Čeká na odstranění".to_owned(),
    }
}

pub fn reason(lang: Lang, reason: Option<bakkit_protocol::RemovalReason>) -> &'static str {
    use bakkit_protocol::RemovalReason;
    match reason {
        Some(RemovalReason::Retention) => lang.pick(
            "Reason: newer versions took its place in the history.",
            "Důvod: v historii ji nahradily novější verze.",
        ),
        Some(RemovalReason::SourceDeleted) => lang.pick(
            "Reason: the file was deleted on the computer and its history ran out.",
            "Důvod: soubor byl v počítači smazán a jeho historie vypršela.",
        ),
        Some(RemovalReason::Requested) => lang.pick(
            "Reason: its removal was asked for with the recovery words.",
            "Důvod: o odstranění bylo požádáno pomocí obnovovacích slov.",
        ),
        Some(RemovalReason::Released) => lang.pick(
            "Reason: its hold was released.",
            "Důvod: držení bylo uvolněno.",
        ),
        None => lang.pick("Reason: not given by the server.", "Důvod: server neuvedl."),
    }
}

pub fn requested_at(lang: Lang, clock: &Clock, at: i64) -> String {
    let when = date_time(lang, clock, at);
    match lang {
        Lang::En => format!("Since {when}"),
        Lang::Cs => format!("Od {when}"),
    }
}

pub fn remove_version_detail(lang: Lang, protection_days: Option<u32>) -> String {
    let period = protection_days.map(|n| days(lang, u64::from(n)));
    match (lang, period) {
        (Lang::En, Some(period)) => format!(
            "The version goes on the list of removals. For {period} it stays readable and can be recalled; after that the server may remove it for good."
        ),
        (Lang::En, None) => "The version goes on the list of removals. For the server's protection period it stays readable and can be recalled; after that the server may remove it for good.".to_owned(),
        (Lang::Cs, Some(period)) => format!(
            "Verze se zařadí na seznam k odstranění. Po dobu {period} zůstane čitelná a lze ji vrátit; poté ji server může odstranit natrvalo."
        ),
        (Lang::Cs, None) => "Verze se zařadí na seznam k odstranění. Po ochrannou lhůtu serveru zůstane čitelná a lze ji vrátit; poté ji server může odstranit natrvalo.".to_owned(),
    }
}

pub fn close_identity(lang: Lang, alias: &str, server: &str) -> String {
    let account = if alias.is_empty() {
        footer_default_account(lang)
    } else {
        alias
    };
    match lang {
        Lang::En => format!("Account: {account} on {server}"),
        Lang::Cs => format!("Účet: {account} na {server}"),
    }
}

/// What closing does, with the earliest removal as a time and not only
/// as a number of days.
pub fn close_consequences(
    lang: Lang,
    clock: &Clock,
    from: i64,
    protection_days: Option<u32>,
) -> String {
    let earliest = protection_days.map(|n| {
        (
            days(lang, u64::from(n)),
            deadline(lang, clock, from + i64::from(n) * 86_400),
        )
    });
    match (lang, earliest) {
        (Lang::En, Some((period, at))) => format!(
            "New backups stop at once and every computer loses its access. All backups, held versions included, may be removed after {period}: not before {at}. Until removal begins you can restore, export and cancel the closure with the recovery words."
        ),
        (Lang::En, None) => "New backups stop at once and every computer loses its access. All backups, held versions included, may be removed after the server's protection period. Until removal begins you can restore, export and cancel the closure with the recovery words.".to_owned(),
        (Lang::Cs, Some((period, at))) => format!(
            "Nové zálohy se ihned zastaví a všechny počítače ztratí přístup. Všechny zálohy včetně držených verzí mohou být odstraněny po {period}: ne dříve než {at}. Dokud mazání nezačne, lze pomocí obnovovacích slov obnovovat, exportovat i uzavření zrušit."
        ),
        (Lang::Cs, None) => "Nové zálohy se ihned zastaví a všechny počítače ztratí přístup. Všechny zálohy včetně držených verzí mohou být odstraněny po ochranné lhůtě serveru. Dokud mazání nezačne, lze pomocí obnovovacích slov obnovovat, exportovat i uzavření zrušit.".to_owned(),
    }
}

pub fn restore_selected(lang: Lang, count: u64) -> String {
    if count == 0 {
        return lang.pick("Restore selected", "Obnovit vybrané").to_owned();
    }
    let files = files(lang, count);
    match lang {
        Lang::En => format!("Restore {files}"),
        Lang::Cs => format!("Obnovit {files}"),
    }
}

/// One line of the server's record of removals and account changes.
pub fn event(lang: Lang, clock: &Clock, event: &bakkit_protocol::LifecycleEvent) -> String {
    let count = versions(lang, event.version_count.max(1));
    let not_before = event
        .eligible_at
        .map(|at| deadline(lang, clock, at))
        .unwrap_or_default();
    let (english, czech) = match event.kind.as_str() {
        "versions_scheduled" => (
            format!("{count} left the normal history and may be removed, not before {not_before}."),
            format!("{count}: opuštění běžné historie; odstranění ne dříve než {not_before}."),
        ),
        "removal_requested" => (
            format!("The removal of a version was asked for; not before {not_before}."),
            format!("Bylo požádáno o odstranění verze; ne dříve než {not_before}."),
        ),
        "version_recalled" => (
            "A version was recalled and is held.".to_owned(),
            "Verze byla vrácena a je držena.".to_owned(),
        ),
        "hold_released" => (
            "The hold of a version was released.".to_owned(),
            "Držení verze bylo uvolněno.".to_owned(),
        ),
        "versions_collected" => (
            format!("{count} passed the protection period and the server began removing them."),
            format!("{count}: ochranná lhůta uplynula a server zahájil odstraňování."),
        ),
        "versions_restored" => (
            format!("{count} returned to the normal history."),
            format!("{count}: návrat do běžné historie."),
        ),
        "closure_scheduled" => (
            format!("Account closure was asked for; nothing is removed before {not_before}."),
            format!("Bylo požádáno o uzavření účtu; nic nebude odstraněno dříve než {not_before}."),
        ),
        "closure_cancelled" => (
            "Account closure was cancelled.".to_owned(),
            "Uzavření účtu bylo zrušeno.".to_owned(),
        ),
        "purge_started" => (
            "The server began removing the account's backups.".to_owned(),
            "Server začal odstraňovat zálohy účtu.".to_owned(),
        ),
        "account_closed" => (
            "The account was closed.".to_owned(),
            "Účet byl uzavřen.".to_owned(),
        ),
        other => (
            format!("Server event: {other}"),
            format!("Událost serveru: {other}"),
        ),
    };
    match lang {
        Lang::En => english,
        Lang::Cs => czech,
    }
}

/// What the window says after something the user asked for was done.
pub fn done(lang: Lang, purpose: &crate::model::Purpose) -> &'static str {
    use crate::model::Purpose;
    match purpose {
        Purpose::RemoveVersion { .. } => lang.pick(
            "The removal is scheduled. Until it begins, the version can be recalled.",
            "Odstranění je naplánováno. Dokud nezačne, lze verzi vrátit.",
        ),
        Purpose::Recall { .. } => lang.pick(
            "The version was recalled. It is held until you release it.",
            "Verze byla vrácena. Zůstane držena, dokud ji neuvolníte.",
        ),
        Purpose::ReleaseHold { .. } => lang.pick(
            "The hold was released. The version follows the retention rules again.",
            "Držení bylo uvolněno. Verze se znovu řídí pravidly uchovávání.",
        ),
        Purpose::CloseAccount => lang.pick(
            "The closure is scheduled. New backups have stopped.",
            "Uzavření je naplánováno. Nové zálohy se zastavily.",
        ),
        Purpose::CancelClosure => lang.pick(
            "The closure was cancelled. Connect this computer again with the recovery words to go on backing up.",
            "Uzavření bylo zrušeno. Pro další zálohování tento počítač znovu připojte pomocí obnovovacích slov.",
        ),
        Purpose::Unlock => lang.pick(
            "The backups can be read until Bakkit is quit.",
            "Zálohy lze číst, dokud Bakkit neukončíte.",
        ),
    }
}

pub const fn setup_done(lang: Lang) -> &'static str {
    lang.pick(
        "This computer is connected. Choose the folders to back up.",
        "Tento počítač je připojen. Vyberte složky k zálohování.",
    )
}

pub const fn words_mismatch(lang: Lang) -> &'static str {
    lang.pick(
        "These are not the words that were shown. Go back and compare with what you wrote down.",
        "To nejsou slova, která byla zobrazena. Vraťte se a porovnejte je se svým zápisem.",
    )
}

pub const fn address_needed(lang: Lang) -> &'static str {
    lang.pick(
        "Enter the address of the server.",
        "Zadejte adresu serveru.",
    )
}

pub const fn chooser_failed(lang: Lang) -> &'static str {
    lang.pick(
        "The desktop's folder chooser did not open. Type the path instead.",
        "Výběr složky se neotevřel. Zadejte cestu ručně.",
    )
}

pub fn restored(lang: Lang, count: u64, directory: &str) -> String {
    let files = files(lang, count);
    match lang {
        Lang::En => format!("Restored {files} to {directory}."),
        Lang::Cs => format!("Obnoveno: {files} do {directory}."),
    }
}

pub fn versions_gone(lang: Lang, count: u64) -> String {
    let versions = versions(lang, count);
    match lang {
        Lang::En => format!(
            "Not restored: {versions} no longer on the server. Read the list again to see what is there."
        ),
        Lang::Cs => format!(
            "Neobnoveno: {versions} už na serveru není. Načtěte seznam znovu, abyste viděli, co tam je."
        ),
    }
}

pub fn record_mismatch(lang: Lang, path: &str) -> String {
    match lang {
        Lang::En => format!(
            "{path} was restored, but the server's record of its objects is not what the backing-up computer signed."
        ),
        Lang::Cs => format!(
            "{path} byl obnoven, ale záznam serveru o jeho objektech neodpovídá tomu, co podepsal zálohující počítač."
        ),
    }
}

pub fn not_restored(lang: Lang, count: u64) -> String {
    let files = files(lang, count);
    match lang {
        Lang::En => format!("Not restored: {files}."),
        Lang::Cs => format!("Neobnoveno: {files}."),
    }
}

pub const fn nothing_to_restore(lang: Lang) -> &'static str {
    lang.pick(
        "None of the selected files has content that can be restored.",
        "Žádný z vybraných souborů nemá obsah, který lze obnovit.",
    )
}
