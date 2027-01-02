// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Files inside one folder, for somebody who may name them but not reach past it
//! (`mailcraft-cli mcp --files DIR`).
//!
//! A path that was looked at and is opened afterwards may lead elsewhere by then: whoever can write
//! in the folder can put a link where one of its folders was. So nothing here is opened by a whole
//! path: each folder on the way is opened in the one before it, never through a link, and the file
//! in the last of them.
//!
//! - On Unix that is `openat` from the folder itself, which is held open all the while.
//! - Windows has no such call in the standard library, and a path through a folder below may lead
//!   elsewhere by the time it is opened. There only files directly in the folder are used, and the
//!   folder is held so that its own path can't lead elsewhere ([`system::Held`]); one that no file can be
//!   made in can't be held so, and is refused.

use std::fs::File;
use std::io::{Error, ErrorKind, Result, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// The folder, as it was when it was named.
#[derive(Clone, Debug)]
pub struct Folder {
    path: PathBuf,
    /// (On Windows it is only held, so that it stays where it is.)
    #[cfg_attr(windows, allow(dead_code))]
    held: Arc<system::Held>,
}

impl Folder {
    /// `path` must be a folder that is there; a link to one is followed, here only.
    pub fn open(path: &Path) -> Result<Folder> {
        let path = path.canonicalize()?;
        let held = Arc::new(system::folder(&path)?);
        Ok(Folder { path, held })
    }

    /// Where it is, every link followed.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The plain file `real` names, to be read: a path in the folder, every link in it followed. An
    /// error when there is a link by now, or anything else than a plain file (a pipe isn't waited for).
    pub fn read(&self, real: &Path) -> Result<File> {
        let (way, name) = self.way(real)?;
        let file = way.read(name)?;
        if file.metadata()?.is_file() { Ok(file) } else { Err(Error::new(ErrorKind::InvalidInput, "not a file")) }
    }

    /// Bytes from mail as the new file `real` names, as [`Folder::read`] does: never over one that is
    /// there (an error of kind `AlreadyExists` then), and marked as from the Internet. What was written
    /// of a file that couldn't be written whole is removed.
    pub(crate) fn write_new(&self, real: &Path, bytes: &[u8]) -> Result<()> {
        let (way, name) = self.way(real)?;
        let mut file = way.create(name)?;
        if let Err(e) = file.write_all(bytes).and_then(|()| file.flush()) {
            drop(file);
            way.remove(name);
            return Err(e);
        }
        way.mark(name, file);
        Ok(())
    }

    /// Whether a file at `real` can be used at all: an error when it isn't in the folder, or in a part of
    /// it that isn't reached here.
    pub fn reaches(&self, real: &Path) -> Result<()> {
        self.way(real).map(|_| ())
    }

    /// The way to the folder `real` is in, and the file's name there.
    fn way<'a>(&self, real: &'a Path) -> Result<(system::Way, &'a std::ffi::OsStr)> {
        let outside = || Error::new(ErrorKind::InvalidInput, "not in the folder");
        let below = real.strip_prefix(&self.path).map_err(|_| outside())?;
        let mut names = Vec::new();
        for part in below.components() {
            let Component::Normal(name) = part else { return Err(outside()) };
            names.push(name);
        }
        let name = names.pop().ok_or_else(outside)?;
        Ok((system::Way::to(self, &names)?, name))
    }
}

#[cfg(unix)]
mod system {
    use super::{File, Folder, Path, Result};
    use rustix::fs::{AtFlags, Mode, OFlags};
    use std::ffi::OsStr;

    pub(super) type Held = File;

    const FOLDER: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

    pub(super) fn folder(path: &Path) -> Result<File> {
        Ok(rustix::fs::open(path, FOLDER, Mode::empty())?.into())
    }

    /// The last folder on the way, open.
    pub(super) struct Way(File);

    impl Way {
        pub(super) fn to(from: &Folder, names: &[&OsStr]) -> Result<Way> {
            let mut dir = from.held.try_clone()?;
            for name in names {
                dir = rustix::fs::openat(&dir, *name, FOLDER, Mode::empty())?.into();
            }
            Ok(Way(dir))
        }

        pub(super) fn read(&self, name: &OsStr) -> Result<File> {
            let how = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
            Ok(rustix::fs::openat(&self.0, name, how, Mode::empty())?.into())
        }

        pub(super) fn create(&self, name: &OsStr) -> Result<File> {
            let how = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            // (As the standard library makes a file; the umask takes from it.)
            Ok(rustix::fs::openat(&self.0, name, how, Mode::from_raw_mode(0o666))?.into())
        }

        pub(super) fn remove(&self, name: &OsStr) {
            let _ = rustix::fs::unlinkat(&self.0, name, AtFlags::empty());
        }

        pub(super) fn mark(&self, _: &OsStr, file: File) {
            crate::mark::mark_open_from_internet(&file);
        }
    }
}

#[cfg(windows)]
mod system {
    use super::{Error, File, Folder, Path, PathBuf, Result};
    use std::ffi::OsStr;
    use std::io::Write as _;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::sync::atomic::{AtomicU64, Ordering};

    /// FILE_FLAG_OPEN_REPARSE_POINT: a link (a junction too) opens as itself.
    const ITSELF: u32 = 0x0020_0000;
    /// FILE_FLAG_BACKUP_SEMANTICS, without which no folder is opened.
    const FOLDER: u32 = 0x0200_0000;
    /// FILE_FLAG_DELETE_ON_CLOSE.
    const PASSING: u32 = 0x0400_0000;
    /// GENERIC_WRITE and DELETE, which [`PASSING`] asks for.
    const WRITE_AND_DELETE: u32 = 0x4000_0000 | 0x0001_0000;
    /// FILE_ATTRIBUTE_REPARSE_POINT.
    const LINK: u32 = 0x0000_0400;
    /// FILE_SHARE_READ and FILE_SHARE_WRITE, without FILE_SHARE_DELETE: while it is open nobody
    /// renames or removes it, nor a folder it is in.
    const STAYS: u32 = 0x1 | 0x2;

    /// The folder held open where it is, and a hidden empty file held in it that goes when it is
    /// closed: a folder with a file in it can't be made a junction, so its path leads to it for as
    /// long as both are held.
    #[derive(Debug)]
    pub(super) struct Held {
        #[cfg(test)]
        pub(super) name: PathBuf,
        _file: File,
        _folder: File,
    }

    pub(super) fn folder(path: &Path) -> Result<Held> {
        static MADE: AtomicU64 = AtomicU64::new(0);
        let itself = || std::fs::OpenOptions::new().read(true).share_mode(STAYS).custom_flags(FOLDER | ITSELF).open(path);
        let folder = itself()?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
        let name = path.join(format!(".mailcraft-{}-{now:x}-{}", std::process::id(), MADE.fetch_add(1, Ordering::Relaxed)));
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .access_mode(WRITE_AND_DELETE)
            .share_mode(STAYS)
            // FILE_ATTRIBUTE_HIDDEN.
            .attributes(0x2)
            .custom_flags(PASSING)
            .open(&name)?;
        // (Of a link `is_dir` is false.)
        if folder.metadata()?.is_dir() && itself()?.metadata()?.is_dir() && name.canonicalize()? == name {
            Ok(Held {
                #[cfg(test)]
                name,
                _file: file,
                _folder: folder,
            })
        } else {
            Err(Error::other("a link is in the way"))
        }
    }

    /// The folder itself: nothing below it is reached.
    pub(super) struct Way(PathBuf);

    impl Way {
        pub(super) fn to(from: &Folder, names: &[&OsStr]) -> Result<Way> {
            if !names.is_empty() {
                return Err(Error::other("on Windows only files directly in the folder can be used, not those in a folder inside it"));
            }
            Ok(Way(from.path.clone()))
        }

        pub(super) fn read(&self, name: &OsStr) -> Result<File> {
            // Opened once, as itself, and read through that: what the name leads to later is not asked.
            let file = std::fs::OpenOptions::new().read(true).share_mode(STAYS).custom_flags(ITSELF).open(self.0.join(name))?;
            if file.metadata()?.file_attributes() & LINK != 0 { Err(Error::other("a link is in the way")) } else { Ok(file) }
        }

        pub(super) fn create(&self, name: &OsStr) -> Result<File> {
            // (`create_new` follows no link at the name; held, so that the name stays its own until it is
            // marked.)
            std::fs::OpenOptions::new().write(true).create_new(true).share_mode(STAYS).open(self.0.join(name))
        }

        pub(super) fn remove(&self, name: &OsStr) {
            let _ = std::fs::remove_file(self.0.join(name));
        }

        /// The mark is a stream of the file, opened as the file's own while that is held.
        pub(super) fn mark(&self, name: &OsStr, _held: File) {
            let stream = crate::mark::zone_stream(&self.0.join(name));
            let opened = std::fs::OpenOptions::new().write(true).create(true).truncate(true).custom_flags(ITSELF).open(stream);
            if opened.and_then(|mut f| f.write_all(crate::mark::ZONE_IDENTIFIER)).is_err() {
                log::warn!("a file from mail wasn't marked as from the Internet");
            }
        }
    }
}

/// The browser has no folders: none is opened, so there is no way into one.
#[cfg(not(any(unix, windows)))]
mod system {
    use super::{File, Folder, Path, Result};
    use std::ffi::OsStr;

    #[derive(Debug)]
    pub(super) enum Held {}

    pub(super) fn folder(_: &Path) -> Result<Held> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    pub(super) enum Way {}

    impl Way {
        pub(super) fn to(from: &Folder, _: &[&OsStr]) -> Result<Way> {
            match *from.held {}
        }

        pub(super) fn read(&self, _: &OsStr) -> Result<File> {
            match *self {}
        }

        pub(super) fn create(&self, _: &OsStr) -> Result<File> {
            match *self {}
        }

        pub(super) fn remove(&self, _: &OsStr) {
            match *self {}
        }

        pub(super) fn mark(&self, _: &OsStr, _: File) {
            match *self {}
        }
    }
}

#[cfg(all(test, windows))]
pub(crate) fn held_name(folder: &Folder) -> PathBuf {
    folder.held.name.clone()
}
