// SPDX-License-Identifier: GPL-2.0-or-later
//! The storage: one block device or plain file, or a simulated one in tests.

/// Offsets are in bytes. A read fills the buffer or fails.
pub trait Disk {
    fn size(&self) -> u64;
    fn sector_size(&self) -> u32;
    /// What the storage holds, past the system's cache.
    fn read(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String>;
    /// Opens the storage for writing. Until then [`Disk::write`] fails.
    fn allow_writes(&mut self) -> Result<(), String>;
    fn write(&mut self, offset: u64, data: &[u8]) -> Result<(), String>;
    /// Makes every write durable.
    fn flush(&mut self) -> Result<(), String>;
}

#[cfg(target_os = "linux")]
pub use linux::FileDisk;

#[cfg(target_os = "linux")]
mod linux {
    use super::Disk;
    use std::fs::{File, OpenOptions};
    use std::io::{Seek, SeekFrom};
    use std::os::unix::fs::{FileExt, FileTypeExt, OpenOptionsExt};
    use std::os::unix::io::AsRawFd;
    use std::path::{Path, PathBuf};

    const ALIGN: u64 = 4096;
    /// `_IO(0x12, 104)`, the same on every architecture the reader has.
    const BLKSSZGET: u32 = 0x1268;

    pub struct FileDisk {
        path: PathBuf,
        size: u64,
        sector: u32,
        block: bool,
        read: File,
        /// past the cache, where the device or file system offers it
        direct: Option<File>,
        /// only after `allow_writes`
        write: Option<Writer>,
    }

    /// Writes go past the cache: a buffered write of one sector to a disk can
    /// go out as a whole 4 KiB page, which for the first sector would rewrite
    /// the protected sectors beside it.
    struct Writer {
        file: File,
        direct: bool,
    }

    /// `len` bytes of `v` that start on an `ALIGN` boundary.
    fn aligned(v: &mut Vec<u8>, len: usize) -> &mut [u8] {
        v.resize(len + ALIGN as usize, 0);
        let off = v.as_ptr().align_offset(ALIGN as usize);
        &mut v[off..off + len]
    }

    impl FileDisk {
        /// Opens `path` for reading only.
        pub fn open(path: &Path) -> Result<FileDisk, String> {
            let fail = |e: std::io::Error| format!("{}: {e}", path.display());
            let mut read = File::open(path).map_err(fail)?;
            let kind = read.metadata().map_err(fail)?.file_type();
            if !kind.is_file() && !kind.is_block_device() {
                return Err(format!("{} is neither a disk nor a file", path.display()));
            }
            let size = read.seek(SeekFrom::End(0)).map_err(fail)?;
            let mut sector: libc::c_int = 512;
            // SAFETY: the ioctl writes one int, into an int.
            if kind.is_block_device() && unsafe { libc::ioctl(read.as_raw_fd(), BLKSSZGET as _, &mut sector) } != 0 {
                return Err(fail(std::io::Error::last_os_error()));
            }
            let sector = u32::try_from(sector)
                .ok()
                .filter(|s| (512..=4096).contains(s) && s.is_power_of_two())
                .ok_or_else(|| format!("{}: a sector size the writer doesn't know", path.display()))?;
            if size == 0 || !size.is_multiple_of(sector as u64) {
                return Err(format!("{} isn't a whole number of sectors", path.display()));
            }
            Ok(FileDisk {
                direct: OpenOptions::new().read(true).custom_flags(libc::O_DIRECT).open(path).ok(),
                path: path.to_path_buf(),
                size,
                sector,
                block: kind.is_block_device(),
                read,
                write: None,
            })
        }

        fn fail(&self, e: std::io::Error) -> String {
            format!("{}: {e}", self.path.display())
        }

        fn writer(&self, direct: bool) -> std::io::Result<Writer> {
            // On a disk, O_EXCL is refused while anything on it is mounted.
            let mut flags = if self.block { libc::O_EXCL } else { 0 };
            if direct {
                flags |= libc::O_DIRECT;
            }
            let file = OpenOptions::new().write(true).custom_flags(flags).open(&self.path)?;
            Ok(Writer { file, direct })
        }
    }

    impl Disk for FileDisk {
        fn size(&self) -> u64 {
            self.size
        }

        fn sector_size(&self) -> u32 {
            self.sector
        }

        fn read(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
            let end = offset.checked_add(buf.len() as u64).filter(|&e| e <= self.size).ok_or("a read past the end")?;
            let start = offset / ALIGN * ALIGN;
            let aligned_end = end.div_ceil(ALIGN) * ALIGN;
            // Where the last bytes aren't a whole ALIGN, they go through the cache below.
            if let Some(d) = self.direct.as_ref().filter(|_| aligned_end <= self.size) {
                let len = (aligned_end - start) as usize;
                let mut v = vec![];
                let a = aligned(&mut v, len);
                match d.read_exact_at(a, start) {
                    Ok(()) => {
                        let skip = (offset - start) as usize;
                        buf.copy_from_slice(&a[skip..skip + buf.len()]);
                        return Ok(());
                    }
                    // a file system without direct reads: drop the cache below
                    Err(e) if e.raw_os_error() == Some(libc::EINVAL) => self.direct = None,
                    Err(e) => return Err(self.fail(e)),
                }
            }
            // Only clean pages can be dropped, so what was written goes out first.
            if let Some(w) = &self.write {
                w.file.sync_data().map_err(|e| self.fail(e))?;
            }
            // SAFETY: a plain advisory call on an open descriptor. The whole file,
            // so that no offset has to fit a 32-bit off_t.
            unsafe {
                libc::posix_fadvise(self.read.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED);
            }
            self.read.read_exact_at(buf, offset).map_err(|e| self.fail(e))
        }

        fn allow_writes(&mut self) -> Result<(), String> {
            if self.write.is_none() {
                let w = match self.writer(true) {
                    // Only a plain file may do without: its sectors aren't a disk's.
                    Err(e) if !self.block && e.raw_os_error() == Some(libc::EINVAL) => self.writer(false),
                    w => w,
                };
                self.write = Some(w.map_err(|e| self.fail(e))?);
            }
            Ok(())
        }

        fn write(&mut self, offset: u64, data: &[u8]) -> Result<(), String> {
            if offset.checked_add(data.len() as u64).is_none_or(|e| e > self.size) {
                return Err("a write past the end".into());
            }
            let w = self.write.as_ref().ok_or("the storage is open for reading only")?;
            if !w.direct {
                return w.file.write_all_at(data, offset).map_err(|e| self.fail(e));
            }
            let mut v = vec![];
            let a = aligned(&mut v, data.len());
            a.copy_from_slice(data);
            match w.file.write_all_at(a, offset) {
                // a file system that wants more than sectors
                Err(e) if !self.block && e.raw_os_error() == Some(libc::EINVAL) => {
                    let w = self.writer(false).map_err(|e| self.fail(e))?;
                    w.file.write_all_at(data, offset).map_err(|e| self.fail(e))?;
                    self.write = Some(w);
                    Ok(())
                }
                r => r.map_err(|e| self.fail(e)),
            }
        }

        fn flush(&mut self) -> Result<(), String> {
            match &self.write {
                Some(w) => w.file.sync_data().map_err(|e| self.fail(e)),
                None => Ok(()),
            }
        }
    }
}
