//! What has gone through a Port Forward, in words for the user.

use cryterm_ssh::{Activity, Endpoint, Failure, FailureReason};
use cryterm_ui::DetailList;

use crate::last_used::last_used;

/// `host` is the name of the Host.
pub(crate) fn activity_details(activity: &Activity, host: &str) -> DetailList {
    let details = DetailList::new("port-forward-activity")
        .row("Open connections", activity.open.to_string())
        .row("Sent", size_text(activity.sent))
        .row("Received", size_text(activity.received));
    match &activity.last_failure {
        Some(failure) => {
            let text = failure_text(failure, host);
            details.row(
                "Last error",
                format!("{}: {text}", last_used(Some(failure.at))),
            )
        }
        None => details,
    }
}

pub(crate) fn failure_text(failure: &Failure, host: &str) -> String {
    let Endpoint { address, port } = &failure.destination;
    let destination = match address.contains(':') {
        true => format!("[{address}]:{port}"),
        false => format!("{address}:{port}"),
    };
    match failure.reason {
        FailureReason::UnreachableFromHost => format!("{host} cannot reach {destination}."),
        FailureReason::ForbiddenByHost => {
            format!("{host} does not allow connections to {destination}.")
        }
        FailureReason::UnreachableFromDevice => {
            format!("This device cannot reach {destination}.")
        }
        FailureReason::StoppedReading => {
            format!("A program stopped reading, so CryTerm closed its connection to {destination}.")
        }
        FailureReason::TooManyConnections => {
            "More than 128 connections at once. New ones are refused.".to_owned()
        }
    }
}

/// Such as "1.5 MB".
fn size_text(bytes: u64) -> String {
    if bytes < 1000 {
        let unit = if bytes == 1 { "byte" } else { "bytes" };
        return format!("{bytes} {unit}");
    }
    let (mut size, mut unit) = (bytes, "bytes");
    // In tenths of the unit, rounded down.
    for larger in ["KB", "MB", "GB"] {
        if unit != "bytes" && size < 10_000 {
            break;
        }
        size /= if unit == "bytes" { 100 } else { 1000 };
        unit = larger;
    }
    match size % 10 {
        0 => format!("{} {unit}", size / 10),
        tenth => format!("{}.{tenth} {unit}", size / 10),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puts_sizes_into_words() {
        for (bytes, expected) in [
            (0, "0 bytes"),
            (1, "1 byte"),
            (999, "999 bytes"),
            (1000, "1 KB"),
            (1540, "1.5 KB"),
            (999_999, "999.9 KB"),
            (1_000_000, "1 MB"),
            (2_345_000_000, "2.3 GB"),
            (5_000_000_000_000, "5000 GB"),
        ] {
            assert_eq!(size_text(bytes), expected);
        }
    }
}
