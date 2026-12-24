//! What the app says about Backups.

use std::{
    fmt::Display,
    time::{Duration, SystemTime},
};

use cryterm_vault::{Backup, VaultError};
use gpui_kit::{App, Window, component::calendar::CalendarState, prelude::*};

use crate::vault_state::explain;

/// The name that the system suggests for a new Backup, with the local date.
pub(crate) fn suggested_name(window: &mut Window, cx: &mut App) -> String {
    // The only access to the time zone of the system without another dependency.
    let calendar = cx.new(|cx| CalendarState::new(window, cx));
    format!("cryterm-{}.cryterm-backup", calendar.read(cx).today())
}

/// What the Backup would bring back, as a whole sentence.
pub(crate) fn describe(backup: &Backup) -> String {
    let count = |count, thing| match count {
        1 => format!("1 {thing}"),
        count => format!("{count} {thing}s"),
    };
    let created_at = in_utc(backup.created_at());
    let hosts = count(backup.hosts(), "host");
    let keys = count(backup.keys(), "key");
    format!("The backup from {created_at} has {hosts} and {keys}.")
}

/// Such as "2026-12-23, 14:05 UTC".
pub(crate) fn in_utc(time: SystemTime) -> String {
    format!("{} UTC", date_and_time(time))
}

/// The same without saying that it is UTC.
pub(crate) fn date_and_time(time: SystemTime) -> String {
    const DAY: u64 = 24 * 60 * 60;
    let since_1970 = time.duration_since(SystemTime::UNIX_EPOCH);
    let seconds = since_1970.unwrap_or(Duration::ZERO).as_secs();
    let (hour, minute) = (seconds % DAY / 3600, seconds % 3600 / 60);
    // Counted from the first of March of the year 0, so that a leap day is the last
    // day of its year. 400 years always have 146097 days.
    let days = seconds / DAY + 719_468;
    let (era, day_of_era) = (days / 146_097, days % 146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    // From March on, the lengths of the months repeat every five months, 153 days.
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let (month, next_year) = match month_from_march {
        0..10 => (month_from_march + 3, 0),
        _ => (month_from_march - 9, 1),
    };
    let year = era * 400 + year_of_era + next_year;
    format!("{year:04}-{month:02}-{day:02}, {hour:02}:{minute:02}")
}

/// Why a Backup does not open or cannot be restored.
pub(crate) fn why_not_opened(error: VaultError) -> String {
    match error {
        VaultError::Missing => "The backup file is gone.".to_owned(),
        VaultError::WrongSecret => "This is not the password of this backup.".to_owned(),
        VaultError::Damaged => {
            "This file is not a backup, or it is damaged. It cannot be restored.".to_owned()
        }
        VaultError::WrongKind => {
            "This file is a vault, not a backup. Choose one that you have made with “Create \
             backup…”."
                .to_owned()
        }
        VaultError::NewerVersion => {
            "A newer version of CryTerm has written this backup. Update CryTerm to restore it."
                .to_owned()
        }
        VaultError::Unreadable(reason) => format!("The backup cannot be read: {reason}."),
        VaultError::InUse | VaultError::NotWritten(_) | VaultError::TooLargeToSync => {
            unreachable!("only a vault is locked, written or synced")
        }
    }
}

/// Tells that the contents of the open Vault have stayed, and why. The Backup had
/// been opened by then.
pub(crate) fn why_not_restored(error: VaultError) -> String {
    let reason = match error {
        VaultError::Damaged => "An entry in the backup is damaged.".to_owned(),
        VaultError::Missing => "The vault has locked meanwhile.".to_owned(),
        error => explain(error),
    };
    format!("The backup was not restored, and the vault is as it was. {reason}")
}

/// Notes why the system has not asked for a file. The user reads less about it.
pub(crate) fn log_failed_dialog<T, E: Display>(answer: Result<gpui_kit::Result<T>, E>) {
    let error = match answer {
        Ok(Ok(_)) => return,
        Ok(Err(error)) => error.to_string(),
        Err(canceled) => canceled.to_string(),
    };
    tracing::error!("the system's dialog for files has failed: {error}");
}

/// Tells that there is no new Backup, and why.
pub(crate) fn why_not_saved(error: VaultError) -> String {
    let reason = match error {
        VaultError::WrongKind => {
            "This place belongs to a vault, which a backup never replaces.".to_owned()
        }
        VaultError::NewerVersion => {
            "The file there is from a newer version of CryTerm and was not replaced.".to_owned()
        }
        VaultError::Damaged => "An entry in the vault is damaged.".to_owned(),
        VaultError::NotWritten(reason) => format!("The file cannot be written: {reason}."),
        VaultError::Unreadable(reason) => format!("The file cannot be read: {reason}."),
        VaultError::Missing | VaultError::InUse | VaultError::WrongSecret => {
            "The vault is not open.".to_owned()
        }
        VaultError::TooLargeToSync => unreachable!("a backup is not synced"),
    };
    format!("The backup has failed. {reason} Make it again before you rely on it.")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The expected values are those of `date -u -r <seconds>`.
    #[test]
    fn writes_a_time_as_a_date() {
        for (seconds, expected) in [
            (0, "1970-01-01, 00:00 UTC"),
            (951_782_399, "2000-02-28, 23:59 UTC"),
            (951_782_400, "2000-02-29, 00:00 UTC"),
            (1_709_251_199, "2024-02-29, 23:59 UTC"),
            (1_709_251_200, "2024-03-01, 00:00 UTC"),
            (1_798_761_599, "2026-12-31, 23:59 UTC"),
            (1_798_761_600, "2027-01-01, 00:00 UTC"),
            (4_107_542_400, "2100-03-01, 00:00 UTC"),
        ] {
            let time = SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
            assert_eq!(in_utc(time), expected);
        }
        let before = SystemTime::UNIX_EPOCH - Duration::from_secs(1);
        assert_eq!(in_utc(before), "1970-01-01, 00:00 UTC");
    }

    #[test]
    fn blames_the_backup_and_not_the_vault_for_a_damaged_entry() {
        let expected = "The backup was not restored, and the vault is as it was. An entry in the \
                        backup is damaged.";
        assert_eq!(why_not_restored(VaultError::Damaged), expected);
    }

    /// The test platform of GPUI does not tell which name was suggested.
    #[cfg(unix)]
    #[gpui_kit::test]
    fn suggests_a_name_with_the_local_date(cx: &mut gpui_kit::TestAppContext) {
        let today = || {
            let output = std::process::Command::new("date").arg("+%F").output();
            let date = String::from_utf8(output.unwrap().stdout).unwrap();
            format!("cryterm-{}.cryterm-backup", date.trim())
        };
        cx.update(gpui_kit::init);
        let window = cx.add_empty_window();
        // It may be midnight.
        let before = today();
        let suggested = window.update(suggested_name);
        assert!([before, today()].contains(&suggested), "{suggested}");
    }
}
