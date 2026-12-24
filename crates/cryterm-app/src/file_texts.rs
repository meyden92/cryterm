//! How the app writes what it knows about files.

use std::time::{SystemTime, UNIX_EPOCH};

use cryterm_files::{Entry, EntryKind};

use crate::backup_texts::date_and_time;

/// In the unit that most file managers use, of which 1000 make the next one.
pub(crate) fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["kB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut size = bytes as f64 / 1000.;
    let mut units = UNITS.iter();
    let mut unit = units.next().expect("there are some");
    // What rounds up to 1000 belongs to the next one.
    while size >= 999.5
        && let Some(next) = units.next()
    {
        size /= 1000.;
        unit = next;
    }
    match size < 9.95 {
        true => format!("{size:.1} {unit}"),
        false => format!("{size:.0} {unit}"),
    }
}

/// In UTC, which the head of the column says.
pub(crate) fn modified_text(modified: Option<SystemTime>) -> String {
    modified.map(date_and_time).unwrap_or_default()
}

/// Compares whole seconds. A Host keeps no more of a time, so that a file would be newer than
/// its own copy.
pub(crate) fn is_newer(modified: Option<SystemTime>, than: Option<SystemTime>) -> bool {
    let seconds = |time: Option<SystemTime>| Some(time?.duration_since(UNIX_EPOCH).ok()?.as_secs());
    than.is_some() && seconds(modified) > seconds(than)
}

/// As `ls` writes it, such as `-rw-r--r--`.
pub(crate) fn mode_text(entry: &Entry) -> String {
    let Some(mode) = entry.mode else {
        return String::new();
    };
    let kind = match entry.kind {
        EntryKind::Folder => 'd',
        EntryKind::Link => 'l',
        EntryKind::File => '-',
        EntryKind::Other => '?',
    };
    let rights = (0..9).map(|index| match mode & 0o400 >> index {
        0 => '-',
        _ => ['r', 'w', 'x'][index % 3],
    });
    [kind].into_iter().chain(rights).collect()
}

/// "1 item" or "3 items".
pub(crate) fn count(count: usize, thing: &str) -> String {
    match count {
        1 => format!("1 {thing}"),
        count => format!("{count} {thing}s"),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_file_is_not_newer_than_its_copy_on_a_host() {
        let at = |milliseconds| Some(UNIX_EPOCH + Duration::from_millis(milliseconds));
        assert!(!is_newer(at(5_900), at(5_000)));
        assert!(is_newer(at(6_000), at(5_900)));
        assert!(!is_newer(at(5_000), at(6_000)));
        assert!(!is_newer(at(5_000), None));
    }

    #[test]
    fn writes_sizes_with_two_or_three_digits() {
        for (bytes, expected) in [
            (0, "0 B"),
            (999, "999 B"),
            (1000, "1.0 kB"),
            (9_949, "9.9 kB"),
            (9_950, "10 kB"),
            (999_499, "999 kB"),
            (999_500, "1.0 MB"),
            (23_400_000, "23 MB"),
            (u64::MAX, "18447 PB"),
        ] {
            assert_eq!(size_text(bytes), expected, "{bytes}");
        }
    }
}
