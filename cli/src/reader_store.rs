// SPDX-License-Identifier: GPL-2.0-or-later
//! One folder on the computer for one e-reader's installation
//! (specs/007-reader-install): the backup of the whole storage, its manifest
//! and the record of how far the installation is. They are only opened
//! together, so a record can't be read without the backup it belongs to.
//!
//! The backup holds the serial number, the waveform and the panel's voltage
//! (FR-008): the folder and its files are for their owner alone, and no
//! message here holds anything that was read from them.

use glassine_installer::reader_execute::{BackupStore, Journal, Record};
use glassine_installer::table::ReadAt;
use std::fs::{DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;

const IMAGE: &str = "backup.img";
const MANIFEST: &str = "manifest.json";
const RECORD: &str = "record.json";
/// What must stay free beside the backup, for the manifest, the record and
/// whatever else the computer writes meanwhile.
const MARGIN: u64 = 64 << 20;
/// Far more than a manifest or a record takes.
const LARGEST_TEXT: u64 = 1 << 20;

/// The folder, open and locked against a second installer until dropped.
struct Folder {
    path: PathBuf,
    handle: File,
}

impl Folder {
    fn lock(path: &Path) -> Result<Folder, String> {
        let handle = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)
            .map_err(|e| match std::fs::symlink_metadata(path) {
                Ok(m) if m.is_symlink() => format!("{} is a symbolic link, not a folder", path.display()),
                Ok(m) if !m.is_dir() => format!("{} isn't a folder", path.display()),
                _ => at(path, e),
            })?;
        // A program this process is just starting holds a copy of every open
        // file, a closed folder's lock too, until it runs: so not at the first no.
        let mut lock = handle.try_lock();
        for _ in 0..20 {
            if !matches!(lock, Err(std::fs::TryLockError::WouldBlock)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            lock = handle.try_lock();
        }
        match lock {
            Ok(()) => Ok(Folder {
                path: path.to_path_buf(),
                handle,
            }),
            Err(std::fs::TryLockError::WouldBlock) => Err(format!("another installer is using {}", path.display())),
            Err(std::fs::TryLockError::Error(e)) => Err(format!("{} can't be locked: {e}", path.display())),
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }

    /// Whether `name` is there. Anything but a plain file is an error.
    fn has(&self, name: &str) -> Result<bool, String> {
        let p = self.file(name);
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.is_file() && m.nlink() == 1 => Ok(true),
            Ok(_) => Err(not_plain(&p)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            Err(e) => Err(at(&p, e)),
        }
    }

    /// Opens a file that is there, never through a link.
    fn open(&self, name: &str, write: bool) -> Result<File, String> {
        let p = self.file(name);
        let f = OpenOptions::new()
            .read(true)
            .write(write)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&p)
            .map_err(|e| at(&p, e))?;
        let m = f.metadata().map_err(|e| at(&p, e))?;
        if !m.is_file() || m.nlink() != 1 {
            return Err(not_plain(&p));
        }
        Ok(f)
    }

    fn sync(&self) -> Result<(), String> {
        self.handle.sync_all().map_err(|e| at(&self.path, e))
    }

    /// The whole of a small file, or `None` when there is none.
    fn text(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        if !self.has(name)? {
            return Ok(None);
        }
        let p = self.file(name);
        let mut bytes = vec![];
        self.open(name, false)?.take(LARGEST_TEXT + 1).read_to_end(&mut bytes).map_err(|e| at(&p, e))?;
        if bytes.len() as u64 > LARGEST_TEXT {
            return Err(format!("{} is too large to be what this installer wrote", p.display()));
        }
        Ok(Some(bytes))
    }

    /// Writes the new content of `name` under its temporary name, and syncs
    /// it. A cut here leaves `name` as it was.
    fn stage(&self, name: &str, write: impl FnOnce(&mut File) -> io::Result<()>) -> Result<PathBuf, String> {
        let tmp = self.file(&format!("{name}.tmp"));
        remove(&tmp)?;
        let mut f = new_file(&tmp)?;
        if let Err(e) = write(&mut f).and_then(|_| f.sync_all()) {
            let _ = std::fs::remove_file(&tmp);
            return Err(at(&tmp, e));
        }
        Ok(tmp)
    }

    /// Replaces `name` atomically, durable before it returns.
    fn replace(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        let tmp = self.stage(name, |f| f.write_all(bytes))?;
        let to = self.file(name);
        std::fs::rename(tmp, &to).map_err(|e| at(&to, e))?;
        self.sync()
    }
}

fn at(path: &Path, e: io::Error) -> String {
    format!("{}: {e}", path.display())
}

fn not_plain(path: &Path) -> String {
    format!("{} isn't a plain file of its own (a link, a folder or something else)", path.display())
}

fn remove(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(at(path, e)),
        _ => Ok(()),
    }
}

/// Takes everyone else's access away, and checks that it is gone: some file
/// systems keep none of this.
fn make_private(f: &File, path: &Path, mode: u32) -> Result<(), String> {
    f.set_permissions(Permissions::from_mode(mode)).map_err(|e| at(path, e))?;
    if f.metadata().map_err(|e| at(path, e))?.mode() & 0o077 != 0 {
        return Err(format!("{} can't be kept private: choose a folder on another disk", path.display()));
    }
    Ok(())
}

fn new_file(path: &Path) -> Result<File, String> {
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| at(path, e))?;
    make_private(&f, path, 0o600)?;
    Ok(f)
}

fn free_space(dir: &Folder) -> Result<u64, String> {
    // SAFETY: statvfs is plain numbers, and the descriptor is open.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatvfs(dir.handle.as_raw_fd(), &mut s) } != 0 {
        return Err(at(&dir.path, io::Error::last_os_error()));
    }
    // the two are narrower on some targets
    #[allow(clippy::unnecessary_cast)]
    Ok((s.f_bavail as u64).saturating_mul(s.f_frsize as u64))
}

fn fits(bytes: u64, free: u64, path: &Path) -> Result<(), String> {
    if bytes.checked_add(MARGIN).is_some_and(|need| need <= free) {
        return Ok(());
    }
    Err(format!(
        "not enough room in {}: the backup takes {} MiB and {} MiB more must stay free, but only {} MiB are",
        path.display(),
        bytes.div_ceil(1 << 20),
        MARGIN >> 20,
        free >> 20
    ))
}

/// The backup and the record of one installation.
pub struct ReaderFolder {
    backup: FolderBackup,
    record: FolderRecord,
}

impl ReaderFolder {
    /// A folder for a new backup: one that doesn't exist yet (its parent
    /// must), or an empty one.
    pub fn create(path: &Path) -> Result<ReaderFolder, String> {
        // without a trailing slash, which would follow a link
        let path: PathBuf = path.components().collect();
        match DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => {
                let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
                File::open(parent).and_then(|d| d.sync_all()).map_err(|e| at(parent, e))?;
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(at(&path, e)),
        }
        let dir = Folder::lock(&path)?;
        if dir.file(IMAGE).symlink_metadata().is_ok() || dir.file(MANIFEST).symlink_metadata().is_ok() {
            return Err(format!(
                "{} already holds a backup, which is never overwritten: open it, or choose another folder",
                path.display()
            ));
        }
        if std::fs::read_dir(&path).map_err(|e| at(&path, e))?.next().is_some() {
            return Err(format!("{} isn't empty: a backup goes into a new or empty folder", path.display()));
        }
        make_private(&dir.handle, &path, 0o700)?;
        let image = new_file(&dir.file(IMAGE))?;
        dir.sync()?;
        Ok(ReaderFolder::of(dir, image, false))
    }

    /// The folder an earlier run made. Its backup may be unfinished
    /// (`manifest()` is `None`): nothing was installed from it, and it is
    /// taken again.
    pub fn open(path: &Path) -> Result<ReaderFolder, String> {
        let path: PathBuf = path.components().collect();
        let dir = Folder::lock(&path)?;
        if !dir.has(IMAGE)? {
            return Err(format!("there is no backup in {}", path.display()));
        }
        let finished = dir.has(MANIFEST)?;
        let recorded = dir.has(RECORD)?;
        if recorded && !finished {
            return Err(format!(
                "{} holds an installation's record, but its backup's manifest is missing",
                path.display()
            ));
        }
        make_private(&dir.handle, &path, 0o700)?;
        for (name, there) in [(IMAGE, true), (MANIFEST, finished), (RECORD, recorded)] {
            if there {
                make_private(&dir.open(name, false)?, &dir.file(name), 0o600)?;
            }
        }
        // a finished backup is opened for reading only
        let image = dir.open(IMAGE, !finished)?;
        Ok(ReaderFolder::of(dir, image, finished))
    }

    fn of(dir: Folder, image: File, finished: bool) -> ReaderFolder {
        let dir = Rc::new(dir);
        ReaderFolder {
            backup: FolderBackup {
                dir: dir.clone(),
                image,
                finished,
            },
            record: FolderRecord { dir },
        }
    }

    /// The two halves, which `restore` takes at once.
    pub fn parts(&mut self) -> (&mut FolderBackup, &mut FolderRecord) {
        (&mut self.backup, &mut self.record)
    }
}

pub struct FolderBackup {
    dir: Rc<Folder>,
    image: File,
    /// it has a manifest: nothing of it is written again
    finished: bool,
}

impl FolderBackup {
    fn unfinished(&self) -> Result<(), String> {
        match self.finished {
            true => Err(format!("{} holds a finished backup, which is never overwritten", self.dir.path.display())),
            false => Ok(()),
        }
    }
}

impl ReadAt for FolderBackup {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        let p = self.dir.file(IMAGE);
        self.image.read_exact_at(buf, offset).map_err(|e| match e.kind() {
            ErrorKind::UnexpectedEof => format!("{} is shorter than the backup: it was cut or damaged", p.display()),
            _ => at(&p, e),
        })
    }
}

impl BackupStore for FolderBackup {
    fn room_for(&mut self, bytes: u64) -> Result<(), String> {
        self.unfinished()?;
        // what an unfinished backup holds counts as free
        self.image.set_len(0).map_err(|e| at(&self.dir.file(IMAGE), e))?;
        fits(bytes, free_space(&self.dir)?, &self.dir.path)
    }

    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), String> {
        self.unfinished()?;
        self.image.write_all_at(data, offset).map_err(|e| at(&self.dir.file(IMAGE), e))
    }

    fn sync(&mut self) -> Result<(), String> {
        self.image.sync_all().map_err(|e| at(&self.dir.file(IMAGE), e))?;
        // The comparison that follows should read the disk, not what is still in memory. Only
        // a request: a failure changes nothing.
        // SAFETY: the descriptor is open.
        unsafe { libc::posix_fadvise(self.image.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
        self.dir.sync()
    }

    fn manifest(&mut self) -> Result<Option<Vec<u8>>, String> {
        self.dir.text(MANIFEST)
    }

    fn save_manifest(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.unfinished()?;
        // never a manifest that lasts longer than the bytes it describes
        self.sync()?;
        self.dir.replace(MANIFEST, bytes)?;
        self.finished = true;
        Ok(())
    }
}

pub struct FolderRecord {
    dir: Rc<Folder>,
}

impl Journal for FolderRecord {
    fn load(&mut self) -> Result<Option<Record>, String> {
        let Some(bytes) = self.dir.text(RECORD)? else {
            return Ok(None);
        };
        // the parser's message could repeat what the file holds
        serde_json::from_slice(&bytes).map(Some).map_err(|_| {
            format!(
                "{} is damaged or cut short, so how far the installation got isn't known. Restoring the backup is the way back",
                self.dir.file(RECORD).display()
            )
        })
    }

    fn save(&mut self, record: &Record) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(record).map_err(|e| e.to_string())?;
        self.dir.replace(RECORD, &bytes)
    }

    fn clear(&mut self) -> Result<(), String> {
        remove(&self.dir.file(RECORD))?;
        remove(&self.dir.file(&format!("{RECORD}.tmp")))?;
        self.dir.sync()
    }
}

#[cfg(test)]
#[path = "reader_store_tests.rs"]
mod tests;
