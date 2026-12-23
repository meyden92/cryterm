use std::{
    fs::{self, File},
    io::{self, Read},
    path::Path,
};

/// More than any SSH config or `known_hosts` file needs.
pub(crate) const MAX_CONFIG_SIZE: usize = 16 * 1024 * 1024;

/// Reads a regular file of up to `max_size` bytes. A pipe or a device could
/// keep the reader waiting forever.
pub(crate) fn read(path: &Path, max_size: usize) -> io::Result<Vec<u8>> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    if metadata.len() > max_size as u64 {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    // Room for all of it, so that no copy of a key is left behind by growing.
    let mut content = Vec::with_capacity(metadata.len() as usize + 1);
    // The file may have grown meanwhile.
    File::open(path)?
        .take(max_size as u64)
        .read_to_end(&mut content)?;
    Ok(content)
}
