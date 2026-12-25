#![allow(dead_code, reason = "every test binary uses a part of it")]

use std::{
    fs,
    io::Write as _,
    path::{Path, PathBuf},
};

use cryterm_files::{FileError, FilePath, Files};
use cryterm_files_testing::FileHost;
use tempfile::TempDir;

/// A folder with files, once as one of this device and once as one of a Host.
pub struct Side {
    pub files: Files,
    /// How the files are found.
    pub root: FilePath,
    /// Where they really are.
    pub disk: PathBuf,
    pub host: Option<FileHost>,
    _folder: TempDir,
}

impl Side {
    pub fn device() -> Self {
        let folder = TempDir::new().unwrap();
        // The folder for temporary files may be behind a link.
        let disk = folder.path().canonicalize().unwrap();
        Self {
            files: Files::Device,
            root: FilePath::Device(disk.clone()),
            disk,
            host: None,
            _folder: folder,
        }
    }

    pub async fn host() -> Self {
        let folder = TempDir::new().unwrap();
        let host = FileHost::start(folder.path(), "secret");
        Self {
            files: Files::Host(host.files().await),
            root: FilePath::Host("/".into()),
            disk: folder.path().to_owned(),
            host: Some(host),
            _folder: folder,
        }
    }

    /// Another way to the files of `self`, which only looks like another Host.
    pub async fn same(&self) -> Self {
        let host = FileHost::start(&self.disk, "secret");
        Self {
            files: Files::Host(host.files().await),
            root: FilePath::Host("/".into()),
            disk: self.disk.clone(),
            host: Some(host),
            _folder: TempDir::new().unwrap(),
        }
    }

    pub async fn both() -> [Self; 2] {
        [Self::device(), Self::host().await]
    }

    /// After the connection broke.
    pub async fn connect_again(&mut self) {
        if let Some(host) = &self.host {
            self.files = Files::Host(host.files().await);
        }
    }

    pub fn the_host(&self) -> &FileHost {
        self.host.as_ref().expect("this is a host")
    }

    pub fn at(&self, path: &str) -> FilePath {
        let parts = path.split('/');
        parts.fold(self.root.clone(), |path, part| path.join(part).unwrap())
    }

    pub fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.disk.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    pub fn append(&self, path: &str, content: &[u8]) {
        let file = fs::File::options().append(true).open(self.disk.join(path));
        file.unwrap().write_all(content).unwrap();
    }

    pub fn folder(&self, path: &str) {
        fs::create_dir_all(self.disk.join(path)).unwrap();
    }

    pub fn read(&self, path: &str) -> Vec<u8> {
        fs::read(self.disk.join(path)).unwrap_or_else(|error| panic!("{path}: {error}"))
    }

    pub fn has(&self, path: &str) -> bool {
        fs::symlink_metadata(self.disk.join(path)).is_ok()
    }

    /// Everything in it, with a slash behind folders.
    pub fn all(&self) -> Vec<String> {
        let mut all = Vec::new();
        collect(&self.disk, "", &mut all);
        all.sort();
        all
    }

    #[cfg(unix)]
    pub fn link(&self, path: &str, to: &str) {
        std::os::unix::fs::symlink(to, self.disk.join(path)).unwrap();
    }

    #[cfg(unix)]
    pub fn mode(&self, path: &str) -> u32 {
        use std::os::unix::fs::PermissionsExt as _;
        match &self.host {
            Some(host) => host.mode(path),
            None => {
                let metadata = fs::metadata(self.disk.join(path)).unwrap();
                metadata.permissions().mode() & 0o7777
            }
        }
    }

    #[cfg(unix)]
    pub fn set_mode(&self, path: &str, mode: u32) {
        use std::os::unix::fs::PermissionsExt as _;
        match &self.host {
            Some(host) => host.set_mode(path, mode),
            None => {
                let mode = fs::Permissions::from_mode(mode);
                fs::set_permissions(self.disk.join(path), mode).unwrap();
            }
        }
    }
}

fn collect(folder: &Path, prefix: &str, all: &mut Vec<String>) {
    for entry in fs::read_dir(folder).unwrap() {
        let entry = entry.unwrap();
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        match entry.file_type().unwrap().is_dir() {
            true => {
                collect(&entry.path(), &format!("{name}/"), all);
                all.push(format!("{name}/"));
            }
            false => all.push(name),
        }
    }
}

/// In which nothing can be missing or in another place unnoticed.
pub fn content(length: usize) -> Vec<u8> {
    let numbers = (0..length as u64).step_by(8).flat_map(u64::to_be_bytes);
    numbers.take(length).collect()
}

/// For a trash of a test: a folder.
pub fn into(trash: &Path) -> impl Fn(&Path) -> Result<(), FileError> + Send + Sync + 'static {
    let trash = trash.to_owned();
    move |path| Ok(fs::rename(path, trash.join(path.file_name().unwrap()))?)
}
