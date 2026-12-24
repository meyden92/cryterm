use std::{ffi::OsString, path::Path};

use crate::FileError;

/// Whether this can be the name of something in a folder at all.
pub(crate) fn is_name(name: &[u8]) -> bool {
    !matches!(name, b"" | b"." | b"..") && !name.iter().any(|byte| matches!(byte, b'/' | 0))
}

/// The name for a file of this device, or an error if this system cannot have it.
pub(crate) fn device_name(name: &[u8]) -> Result<OsString, FileError> {
    if !is_name(name) {
        return Err(FileError::InvalidName);
    }
    #[cfg(target_os = "linux")]
    return Ok(std::os::unix::ffi::OsStringExt::from_vec(name.to_vec()));
    #[cfg(not(target_os = "linux"))]
    match String::from_utf8(name.to_vec()) {
        Ok(name) if !cfg!(windows) || is_windows_name(&name) => Ok(name.into()),
        _ => Err(FileError::InvalidName),
    }
}

/// The name of a file of this device in bytes, or an error if it has none that others
/// could have as well.
pub(crate) fn bytes_of_name(path: &Path) -> Result<Vec<u8>, FileError> {
    let name = path.file_name().ok_or(FileError::InvalidName)?;
    // On Windows, a name that is no text could not be read back.
    if cfg!(windows) && name.to_str().is_none() {
        return Err(FileError::InvalidName);
    }
    Ok(name.as_encoded_bytes().to_vec())
}

/// What no name can contain on Windows.
fn is_forbidden(character: char) -> bool {
    character < ' '
        || matches!(
            character,
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
        )
}

/// Whether Windows can have such a file. It would take some of the others for a device or
/// for a path, and changes those that end with a dot or a space.
#[cfg_attr(
    all(target_os = "linux", not(test)),
    expect(dead_code, reason = "for Windows only")
)]
pub(crate) fn is_windows_name(name: &str) -> bool {
    is_name(name.as_bytes())
        && !name.contains(is_forbidden)
        && !name.ends_with(['.', ' '])
        && !is_windows_device(name)
}

/// The same name, changed until Windows can have it.
#[cfg_attr(
    all(target_os = "linux", not(test)),
    expect(dead_code, reason = "for Windows only")
)]
pub(crate) fn windows_name_for(name: &str) -> String {
    let mut name = name.replace(is_forbidden, "_");
    if name.ends_with(['.', ' ']) {
        name.pop();
        name.push('_');
    }
    match is_windows_device(&name) {
        true => format!("_{name}"),
        false => name,
    }
}

/// Such as `CON`, also with an extension and in any case.
fn is_windows_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_ascii_uppercase();
    if let "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" = &stem[..] {
        return true;
    }
    let number = stem.strip_prefix("COM").or(stem.strip_prefix("LPT"));
    let mut number = number.unwrap_or_default().chars();
    // Those that look like them count as well.
    matches!(number.next(), Some('0'..='9' | '¹' | '²' | '³')) && number.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_name_for_windows() {
        for (name, expected) in [
            ("nginx.conf", "nginx.conf"),
            ("a:b\\c", "a_b_c"),
            ("CON", "_CON"),
            ("con.txt", "_con.txt"),
            ("x. .", "x. _"),
            ("..", "._"),
        ] {
            let found = windows_name_for(name);
            assert_eq!(found, expected);
            assert!(is_windows_name(&found), "{found}");
        }
    }

    #[test]
    fn knows_what_windows_cannot_have() {
        for name in [
            "a:b", "a\\b", "what?", "CON", "con.txt", "nul", "Com1.log", "LPT²", "aux .x", "x.",
            "x ", "..", "", "a\nb", "a/b", "CONIN$",
        ] {
            assert!(!is_windows_name(name), "{name:?}");
        }
        for name in [
            "console",
            "COM",
            "COM10",
            ".env",
            "a b.txt",
            "größe.tar.gz",
            "...x",
        ] {
            assert!(is_windows_name(name), "{name:?}");
        }
    }
}
