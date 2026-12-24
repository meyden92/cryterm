use std::{
    collections::{HashMap, VecDeque},
    fs::{self, File},
    io::{Read as _, Seek as _, SeekFrom, Write as _},
    sync::Arc,
};

use cryterm_ssh::EntryKind;
use russh_sftp::{
    extensions::POSIX_RENAME,
    protocol::{
        Attrs, Data, File as NamedFile, FileAttributes, Handle, Name, OpenFlags, Packet,
        SftpHandle, SftpString, Status, StatusCode, Version,
    },
    server::Handler,
};
use tokio::time::timeout;

use crate::{
    Shared,
    disk::{Access, bits_of, os_name, status},
};

/// How much is read at once, and how many names are in one answer, as with OpenSSH.
const MAX_READ: usize = 64 * 1024;
const NAMES_PER_ANSWER: usize = 100;

/// One SFTP channel.
pub(crate) struct Sftp {
    shared: Arc<Shared>,
    open: HashMap<u32, Open>,
    next_handle: u32,
}

enum Open {
    File(File),
    /// The names still to be sent.
    Folder(VecDeque<NamedFile>),
}

impl Sftp {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            open: HashMap::new(),
            next_handle: 0,
        }
    }

    async fn delay(&self) {
        let delay = self.shared.behavior().delay;
        if !delay.is_zero() {
            let mut hang_ups = self.shared.hang_ups.subscribe();
            // Nobody waits for the answer any more once the connection is broken.
            let _ = timeout(delay, hang_ups.changed()).await;
        }
    }

    fn keep(&mut self, id: u32, open: Open) -> Handle {
        self.next_handle += 1;
        self.open.insert(self.next_handle, open);
        Handle {
            id,
            handle: self.next_handle.to_be_bytes().to_vec().into(),
        }
    }

    fn opened(&mut self, handle: &SftpHandle) -> Result<&mut Open, StatusCode> {
        let number = number(handle)?;
        self.open.get_mut(&number).ok_or(StatusCode::Failure)
    }

    fn attributes(&self, id: u32, path: &[u8], follow: bool) -> Result<Attrs, StatusCode> {
        let disk = self.shared.disk();
        let attrs = disk.attributes(&disk.locate(path, follow)?)?;
        Ok(Attrs { id, attrs })
    }

    fn replace(&self, from: &[u8], to: &[u8]) -> Result<(), StatusCode> {
        let mut disk = self.shared.disk();
        let from = disk.locate(from, false)?;
        let mut target = disk.locate(to, false)?;
        from.existing()?;
        disk.check_folder_of(&from)?;
        disk.check_folder_of(&target)?;
        if target.path() == from.path() {
            // Only the case of the name changes, or nothing at all.
            target = disk.named(&target, to)?;
        }
        fs::rename(&from.real, &target.real).map_err(status)?;
        if target.path() != from.path() {
            disk.moved(&from.path(), &target.path());
        }
        Ok(())
    }
}

fn number(handle: &SftpHandle) -> Result<u32, StatusCode> {
    let bytes = handle.as_bytes().try_into();
    Ok(u32::from_be_bytes(bytes.map_err(|_| StatusCode::Failure)?))
}

fn done(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: "Success".to_owned(),
        language_tag: String::new(),
    }
}

/// The first of the texts in `data`, and what is behind it.
fn text(data: &[u8]) -> Option<(&[u8], &[u8])> {
    let (length, rest) = data.split_first_chunk()?;
    rest.split_at_checked(u32::from_be_bytes(*length) as usize)
}

impl Handler for Sftp {
    type Error = StatusCode;

    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn init(
        &mut self,
        _version: u32,
        _extensions: HashMap<String, String>,
    ) -> Result<Version, StatusCode> {
        self.delay().await;
        let mut version = Version::new();
        if !self.shared.behavior().without_replace {
            let name = POSIX_RENAME.to_owned();
            version.extensions.insert(name, "1".to_owned());
        }
        Ok(version)
    }

    async fn open(
        &mut self,
        id: u32,
        path: SftpString,
        flags: OpenFlags,
        attributes: FileAttributes,
    ) -> Result<Handle, StatusCode> {
        self.delay().await;
        let file = {
            let mut disk = self.shared.disk();
            let place = disk.locate(&path, !flags.contains(OpenFlags::EXCLUDE))?;
            let is_new = place.metadata.is_none();
            if is_new {
                if !flags.contains(OpenFlags::CREATE) {
                    return Err(StatusCode::NoSuchFile);
                }
                disk.check_folder_of(&place)?;
            } else {
                if flags.contains(OpenFlags::EXCLUDE) || place.is_folder() {
                    return Err(StatusCode::Failure);
                }
                if flags.contains(OpenFlags::READ) {
                    disk.check(&place, Access::Read)?;
                }
                if flags.contains(OpenFlags::WRITE) {
                    disk.check(&place, Access::Write)?;
                }
            }
            let file = fs::OpenOptions::from(flags).open(&place.real);
            let file = file.map_err(status)?;
            if is_new {
                let mode = attributes.permissions.unwrap_or(0o666);
                disk.created(place.path(), mode & 0o7777 & !0o022);
            }
            file
        };
        Ok(self.keep(id, Open::File(file)))
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, StatusCode> {
        self.delay().await;
        let closed = self.open.remove(&number(&handle)?);
        closed.map(|_| done(id)).ok_or(StatusCode::Failure)
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        length: u32,
    ) -> Result<Data, StatusCode> {
        self.delay().await;
        let Open::File(file) = self.opened(&handle)? else {
            return Err(StatusCode::Failure);
        };
        let mut data = vec![0; MAX_READ.min(length as usize)];
        file.seek(SeekFrom::Start(offset)).map_err(status)?;
        let count = file.read(&mut data).map_err(status)?;
        data.truncate(count);
        if count == 0 {
            return Err(StatusCode::Eof);
        }
        match self.shared.transfer(count) {
            true => Ok(Data { id, data }),
            false => Err(StatusCode::Failure),
        }
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, StatusCode> {
        self.delay().await;
        if !self.shared.transfer(data.len()) {
            return Err(StatusCode::Failure);
        }
        let Open::File(file) = self.opened(&handle)? else {
            return Err(StatusCode::Failure);
        };
        file.seek(SeekFrom::Start(offset)).map_err(status)?;
        file.write_all(&data).map_err(status)?;
        Ok(done(id))
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        self.delay().await;
        self.attributes(id, &path, false)
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        self.delay().await;
        self.attributes(id, &path, true)
    }

    async fn setstat(
        &mut self,
        id: u32,
        path: SftpString,
        attributes: FileAttributes,
    ) -> Result<Status, StatusCode> {
        self.delay().await;
        let mut disk = self.shared.disk();
        let place = disk.locate(&path, true)?;
        disk.change(&place, &attributes)?;
        Ok(done(id))
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, StatusCode> {
        self.delay().await;
        let names = {
            let disk = self.shared.disk();
            let folder = disk.locate(&path, true)?;
            folder.existing()?;
            if !folder.is_folder() {
                return Err(StatusCode::Failure);
            }
            disk.check(&folder, Access::Read)?;
            let here = folder.path();
            let mut names = VecDeque::from([".", ".."].map(NamedFile::dummy));
            for (folder, name, kind) in &disk.invented {
                if folder.as_bytes() == here {
                    let mut attributes = FileAttributes::dummy();
                    attributes.permissions = Some(bits_of(*kind) | 0o777);
                    names.push_back(NamedFile::new(name, attributes));
                }
            }
            let entries = fs::read_dir(&folder.real).map_err(status)?;
            let mut entries: Vec<_> = entries
                .filter_map(|entry| Some(entry.ok()?.file_name().into_encoded_bytes()))
                .collect();
            entries.sort();
            for name in entries {
                let path = [&here[..], b"/", &name].concat();
                // What is refused is still listed.
                let place = disk.listed(&path)?;
                if let Ok(attributes) = disk.attributes(&place) {
                    names.push_back(NamedFile::new(&name, attributes));
                }
            }
            names
        };
        Ok(self.keep(id, Open::Folder(names)))
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusCode> {
        self.delay().await;
        let Open::Folder(names) = self.opened(&handle)? else {
            return Err(StatusCode::Failure);
        };
        if names.is_empty() {
            return Err(StatusCode::Eof);
        }
        let count = names.len().min(NAMES_PER_ANSWER);
        let files = names.drain(..count).collect();
        Ok(Name { id, files })
    }

    async fn remove(&mut self, id: u32, path: SftpString) -> Result<Status, StatusCode> {
        self.delay().await;
        let mut disk = self.shared.disk();
        let place = disk.locate(&path, false)?;
        place.existing()?;
        disk.check_folder_of(&place)?;
        if place.is_folder() {
            return Err(StatusCode::Failure);
        }
        fs::remove_file(&place.real).map_err(status)?;
        disk.removed(&place.path());
        Ok(done(id))
    }

    async fn mkdir(
        &mut self,
        id: u32,
        path: SftpString,
        attributes: FileAttributes,
    ) -> Result<Status, StatusCode> {
        self.delay().await;
        let mut disk = self.shared.disk();
        let place = disk.locate(&path, false)?;
        disk.check_folder_of(&place)?;
        fs::create_dir(&place.real).map_err(status)?;
        let mode = attributes.permissions.unwrap_or(0o777);
        disk.created(place.path(), mode & 0o7777 & !0o022);
        Ok(done(id))
    }

    async fn rmdir(&mut self, id: u32, path: SftpString) -> Result<Status, StatusCode> {
        self.delay().await;
        let mut disk = self.shared.disk();
        let place = disk.locate(&path, false)?;
        place.existing()?;
        disk.check_folder_of(&place)?;
        fs::remove_dir(&place.real).map_err(status)?;
        disk.removed(&place.path());
        Ok(done(id))
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
        self.delay().await;
        let place = self.shared.disk().locate(&path, true)?;
        place.existing()?;
        let files = vec![NamedFile::dummy(place.path())];
        Ok(Name { id, files })
    }

    async fn rename(
        &mut self,
        id: u32,
        from: SftpString,
        to: SftpString,
    ) -> Result<Status, StatusCode> {
        self.delay().await;
        let target = self.shared.disk().locate(&to, false)?;
        if target.metadata.is_some() {
            return Err(StatusCode::Failure);
        }
        self.replace(&from, &to)?;
        Ok(done(id))
    }

    async fn readlink(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
        self.delay().await;
        let disk = self.shared.disk();
        let is_invented = disk.invented.iter().any(|(folder, name, kind)| {
            let folder = folder.trim_end_matches('/').as_bytes();
            *kind == EntryKind::Link && path.as_bytes() == [folder, b"/", name].concat()
        });
        let target = match is_invented {
            true => b"../outside".to_vec(),
            false => {
                let place = disk.locate(&path, false)?;
                let target = fs::read_link(&place.real).map_err(status)?;
                target.into_os_string().into_encoded_bytes()
            }
        };
        let files = vec![NamedFile::dummy(target)];
        Ok(Name { id, files })
    }

    /// In the order of OpenSSH, which is not the one of the library.
    async fn symlink(
        &mut self,
        id: u32,
        target: SftpString,
        path: SftpString,
    ) -> Result<Status, StatusCode> {
        self.delay().await;
        let disk = self.shared.disk();
        let place = disk.locate(&path, false)?;
        disk.check_folder_of(&place)?;
        if place.metadata.is_some() {
            return Err(StatusCode::Failure);
        }
        let target = os_name(&target).ok_or(StatusCode::Failure)?;
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(target, &place.real);
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(target, &place.real);
        linked.map_err(status)?;
        Ok(done(id))
    }

    async fn extended(
        &mut self,
        id: u32,
        request: String,
        data: Vec<u8>,
    ) -> Result<Packet, StatusCode> {
        self.delay().await;
        if request != POSIX_RENAME {
            return Err(StatusCode::OpUnsupported);
        }
        let (from, rest) = text(&data).ok_or(StatusCode::BadMessage)?;
        let (to, _) = text(rest).ok_or(StatusCode::BadMessage)?;
        self.replace(from, to)?;
        Ok(done(id).into())
    }
}
