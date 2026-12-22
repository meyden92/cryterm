use std::time::SystemTime;

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
const WEEK: u64 = 7 * DAY;

/// How long ago a Host was used, in the largest unit that fits, such as
/// "3 h ago".
pub fn last_used(time: Option<SystemTime>) -> String {
    let Some(time) = time else {
        return "Never".to_owned();
    };
    // It lies in the future when the clock has been set back since then.
    let elapsed = time.elapsed().unwrap_or_default().as_secs();
    match elapsed {
        0..MINUTE => "Just now".to_owned(),
        MINUTE..HOUR => format!("{} min ago", elapsed / MINUTE),
        HOUR..DAY => format!("{} h ago", elapsed / HOUR),
        DAY..WEEK => format!("{} d ago", elapsed / DAY),
        WEEK.. => format!("{} w ago", elapsed / WEEK),
    }
}
