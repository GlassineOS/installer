// SPDX-License-Identifier: GPL-2.0-or-later
//! The folder's failure cases, and an installation through it on a simulated
//! reader. All content is invented.

#[path = "../../readerwrite/tests/common/mod.rs"]
mod sim;

use super::*;
use glassine_installer::reader_execute::{Image, Setup, Stop, VerifiedBackup, install, reopen_backup, restore, take_backup};
use glassine_installer_readerwrite::{Client, Layout, Partition};
use sim::{Loop, SimDisk, Torn, client, disk_of, pattern, vendor_disk};
use std::os::unix::fs::symlink;

const SECTORS: u64 = 512;
const FLOOR: u64 = 64;

/// A new directory under the system's temporary one, removed at the end.
struct Temp(PathBuf);

impl Temp {
    fn new(what: &str) -> Temp {
        let p = std::env::temp_dir().join(format!("glassine-reader-store-{what}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir(&p).unwrap();
        Temp(p)
    }

    fn folder(&self) -> PathBuf {
        self.0.join("reader")
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn mode(p: &Path) -> u32 {
    std::fs::symlink_metadata(p).unwrap().mode() & 0o7777
}

fn chmod(p: &Path, m: u32) {
    std::fs::set_permissions(p, Permissions::from_mode(m)).unwrap();
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    v.sort();
    v
}

fn refused<T>(r: Result<T, String>, says: &str) {
    let e = r.err().expect(says);
    assert!(e.contains(says), "{e}");
}

fn record() -> Record {
    Record {
        format: 1,
        backup: "ab".repeat(32),
        table: "cd".repeat(68),
        images: vec!["ef".repeat(32); 4],
        begun: true,
        done: [false, false, true, true],
        table_begun: false,
        finished: false,
        restoring: false,
        again: false,
    }
}

fn quiet(_: &str, _: u64, _: u64) {}

fn take(disk: SimDisk, store: &mut dyn BackupStore) -> (Result<VerifiedBackup, Stop>, SimDisk) {
    let mut c = client(disk, FLOOR);
    let r = take_backup(&mut c, store, FLOOR, 8, &mut quiet);
    (r, disk_of(c))
}

/// A folder with a finished backup of the made-up maker's disk.
fn backed_up(t: &Temp) -> ReaderFolder {
    let mut f = ReaderFolder::create(&t.folder()).unwrap();
    take(vendor_disk(SECTORS), f.parts().0).0.unwrap();
    f
}

#[test]
fn the_folder_and_its_files_are_their_owner_s_alone() {
    let t = Temp::new("modes");
    let dir = t.folder();
    let mut f = backed_up(&t);
    f.parts().1.save(&record()).unwrap();
    assert_eq!(mode(&dir), 0o700);
    assert_eq!(names(&dir), [IMAGE, MANIFEST, RECORD]);
    for n in names(&dir) {
        assert_eq!(mode(&dir.join(n)), 0o600);
    }
    drop(f);
    // a copy made with wider permissions is closed again
    chmod(&dir, 0o755);
    chmod(&dir.join(IMAGE), 0o644);
    chmod(&dir.join(MANIFEST), 0o666);
    ReaderFolder::open(&dir).unwrap();
    assert_eq!((mode(&dir), mode(&dir.join(IMAGE)), mode(&dir.join(MANIFEST))), (0o700, 0o600, 0o600));
    // and so is an empty folder that was there before
    let empty = t.0.join("empty");
    std::fs::create_dir(&empty).unwrap();
    chmod(&empty, 0o755);
    ReaderFolder::create(&empty).unwrap();
    assert_eq!(mode(&empty), 0o700);
}

#[test]
fn a_backup_is_never_overwritten() {
    let t = Temp::new("existing");
    let dir = t.folder();
    let mut f = backed_up(&t);
    let image = std::fs::read(dir.join(IMAGE)).unwrap();
    let manifest = std::fs::read(dir.join(MANIFEST)).unwrap();
    let refuses = |s: &mut FolderBackup| {
        refused(s.room_for(512), "never overwritten");
        refused(s.write_at(0, &[1; 512]), "never overwritten");
        refused(s.save_manifest(b"{}"), "never overwritten");
        assert!(matches!(take(vendor_disk(SECTORS), s).0, Err(Stop::Refused(_))));
    };
    refuses(f.parts().0);
    drop(f);
    refused(ReaderFolder::create(&dir), "already holds a backup");
    refuses(ReaderFolder::open(&dir).unwrap().parts().0);
    assert!(std::fs::read(dir.join(IMAGE)).unwrap() == image);
    assert!(std::fs::read(dir.join(MANIFEST)).unwrap() == manifest);

    // a folder with something else in it
    let other = t.0.join("other");
    std::fs::create_dir(&other).unwrap();
    std::fs::write(other.join("notes.txt"), "mine").unwrap();
    chmod(&other, 0o755);
    refused(ReaderFolder::create(&other), "isn't empty");
    refused(ReaderFolder::open(&other), "no backup");
    assert_eq!((mode(&other), names(&other)), (0o755, vec!["notes.txt".into()]));
}

#[test]
fn an_unfinished_backup_is_taken_again() {
    let t = Temp::new("unfinished");
    let dir = t.folder();
    {
        let mut f = ReaderFolder::create(&dir).unwrap();
        // longer than the storage, then the process ends
        f.parts().0.write_at(0, &vec![7; (SECTORS as usize + 8) * 512]).unwrap();
    }
    refused(ReaderFolder::create(&dir), "already holds a backup");
    let mut f = ReaderFolder::open(&dir).unwrap();
    assert!(f.parts().0.manifest().unwrap().is_none());
    take(vendor_disk(SECTORS), f.parts().0).0.unwrap();
    assert!(std::fs::read(dir.join(IMAGE)).unwrap() == vendor_disk(SECTORS).data);
}

#[test]
fn links_and_odd_files_are_refused() {
    let t = Temp::new("links");
    let dir = t.folder();
    drop(backed_up(&t));

    let link = t.0.join("link");
    symlink(&dir, &link).unwrap();
    let slashed = PathBuf::from(format!("{}/", link.display()));
    for p in [&link, &slashed] {
        refused(ReaderFolder::open(p), "symbolic link");
        refused(ReaderFolder::create(p), "symbolic link");
    }
    let dangling = t.0.join("dangling");
    symlink(t.0.join("nowhere"), &dangling).unwrap();
    refused(ReaderFolder::create(&dangling), "symbolic link");
    assert!(!t.0.join("nowhere").exists());

    let file = t.0.join("file");
    std::fs::write(&file, "x").unwrap();
    refused(ReaderFolder::create(&file), "isn't a folder");
    refused(ReaderFolder::open(&file), "isn't a folder");
    refused(ReaderFolder::create(&t.0.join("no/parent")), "No such file");

    let outside = t.0.join("outside");
    std::fs::write(&outside, "keep me").unwrap();
    let kept = t.0.join("kept");
    for name in [IMAGE, MANIFEST, RECORD] {
        let p = dir.join(name);
        let was = p.exists();
        if was {
            std::fs::rename(&p, &kept).unwrap();
        }
        symlink(&outside, &p).unwrap();
        refused(ReaderFolder::open(&dir), "plain file");
        remove(&p).unwrap();
        std::fs::hard_link(&outside, &p).unwrap();
        refused(ReaderFolder::open(&dir), "plain file");
        remove(&p).unwrap();
        std::fs::create_dir(&p).unwrap();
        refused(ReaderFolder::open(&dir), "plain file");
        std::fs::remove_dir(&p).unwrap();
        if was {
            std::fs::rename(&kept, &p).unwrap();
        }
    }
    // links that appear while the folder is open
    let mut f = ReaderFolder::open(&dir).unwrap();
    symlink(t.0.join("nowhere"), dir.join(RECORD)).unwrap();
    refused(f.parts().1.load(), "plain file");
    remove(&dir.join(RECORD)).unwrap();
    symlink(&outside, dir.join(format!("{RECORD}.tmp"))).unwrap();
    f.parts().1.save(&record()).unwrap();
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep me");
}

#[test]
fn a_second_installer_is_kept_out() {
    let t = Temp::new("lock");
    let dir = t.folder();
    let first = ReaderFolder::create(&dir).unwrap();
    refused(ReaderFolder::open(&dir), "another installer");
    refused(ReaderFolder::create(&dir), "another installer");
    drop(first);
    let again = ReaderFolder::open(&dir).unwrap();
    refused(ReaderFolder::open(&dir), "another installer");
    drop(again);
    ReaderFolder::open(&dir).unwrap();
}

#[test]
fn a_cut_between_the_temporary_file_and_the_rename() {
    let t = Temp::new("cut");
    let dir = t.folder();
    {
        // the manifest, staged in part and never renamed
        let mut f = ReaderFolder::create(&dir).unwrap();
        f.parts().0.dir.stage(MANIFEST, |w| w.write_all(b"{\"format\":")).unwrap();
    }
    let mut f = ReaderFolder::open(&dir).unwrap();
    assert!(f.parts().0.manifest().unwrap().is_none());
    take(vendor_disk(SECTORS), f.parts().0).0.unwrap();

    // the first record
    f.parts().1.dir.stage(RECORD, |w| w.write_all(b"{")).unwrap();
    drop(f);
    let mut f = ReaderFolder::open(&dir).unwrap();
    assert_eq!(f.parts().1.load().unwrap(), None);
    f.parts().1.save(&record()).unwrap();
    // a later one: the record before it stays
    let mut newer = record();
    newer.finished = true;
    f.parts().1.dir.stage(RECORD, |w| w.write_all(&serde_json::to_vec(&newer)?)).unwrap();
    drop(f);
    let mut f = ReaderFolder::open(&dir).unwrap();
    assert_eq!(f.parts().1.load().unwrap(), Some(record()));
    f.parts().1.save(&newer).unwrap();
    assert_eq!(f.parts().1.load().unwrap(), Some(newer));
    assert_eq!(names(&dir), [IMAGE, MANIFEST, RECORD]);
}

#[test]
fn a_damaged_record_is_an_error_and_never_no_record() {
    let t = Temp::new("record");
    let dir = t.folder();
    let mut f = backed_up(&t);
    f.parts().1.save(&record()).unwrap();
    let whole = std::fs::read(dir.join(RECORD)).unwrap();
    let secret = b"{\"format\":\"INVENTED-SERIAL\"}".to_vec();
    for bytes in [&whole[..0], &whole[..1], &whole[..whole.len() / 2], &whole[..whole.len() - 1], &secret] {
        std::fs::write(dir.join(RECORD), bytes).unwrap();
        let e = f.parts().1.load().unwrap_err();
        assert!(e.contains("damaged or cut short") && !e.contains("INVENTED"), "{e}");
    }
    std::fs::write(dir.join(RECORD), vec![b' '; LARGEST_TEXT as usize + 1]).unwrap();
    refused(f.parts().1.load(), "too large");

    // the way the message names works
    let (store, journal) = f.parts();
    let backup = reopen_backup(store, 8).unwrap();
    let mut c = client(vendor_disk(SECTORS), FLOOR);
    restore(&mut c, journal, store, &backup, 8, &mut quiet).unwrap();
    assert_eq!(journal.load().unwrap(), None);
}

#[test]
fn a_damaged_manifest_is_an_error_that_shows_nothing_of_it() {
    let t = Temp::new("manifest");
    let dir = t.folder();
    let mut f = backed_up(&t);
    let whole = std::fs::read(dir.join(MANIFEST)).unwrap();
    let secret = b"{\"format\":\"INVENTED-SERIAL\"}".to_vec();
    for bytes in [&whole[..0], &whole[..whole.len() / 2], &whole[..whole.len() - 1], &secret] {
        std::fs::write(dir.join(MANIFEST), bytes).unwrap();
        let e = reopen_backup(f.parts().0, 8).err().unwrap().to_string();
        assert!(e.contains("manifest is damaged") && !e.contains("INVENTED"), "{e}");
    }
    // without its manifest, a folder with a record isn't taken for a new one
    f.parts().1.save(&record()).unwrap();
    drop(f);
    remove(&dir.join(MANIFEST)).unwrap();
    refused(ReaderFolder::open(&dir), "manifest is missing");
}

#[test]
fn a_cut_backup_file_is_refused() {
    let t = Temp::new("truncated");
    let dir = t.folder();
    drop(backed_up(&t));
    for len in [0, 511, SECTORS * 512 - 1] {
        OpenOptions::new().write(true).open(dir.join(IMAGE)).unwrap().set_len(len).unwrap();
        let mut f = ReaderFolder::open(&dir).unwrap();
        let e = reopen_backup(f.parts().0, 8).err().unwrap().to_string();
        assert!(e.contains("shorter than the backup"), "{e}");
    }
    remove(&dir.join(IMAGE)).unwrap();
    refused(ReaderFolder::open(&dir), "no backup");
}

/// The folder's store on a disk that has room for `left` more bytes.
struct Filling<'a> {
    inner: &'a mut FolderBackup,
    left: usize,
}

impl ReadAt for Filling<'_> {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        self.inner.read_at(offset, buf)
    }
}

impl BackupStore for Filling<'_> {
    fn room_for(&mut self, bytes: u64) -> Result<(), String> {
        match self.left {
            0 => Err("not enough room".into()),
            _ => self.inner.room_for(bytes),
        }
    }
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), String> {
        let n = data.len().min(self.left);
        self.inner.write_at(offset, &data[..n])?;
        self.left -= n;
        match n == data.len() {
            true => Ok(()),
            false => Err("no space left on device".into()),
        }
    }
    fn sync(&mut self) -> Result<(), String> {
        self.inner.sync()
    }
    fn manifest(&mut self) -> Result<Option<Vec<u8>>, String> {
        self.inner.manifest()
    }
    fn save_manifest(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.inner.save_manifest(bytes)
    }
}

#[test]
fn a_disk_that_fills_up_leaves_nothing_that_looks_whole() {
    let t = Temp::new("full");
    let dir = t.folder();
    let mut f = ReaderFolder::create(&dir).unwrap();
    let mut full = Filling {
        inner: f.parts().0,
        left: 100 * 512 + 3,
    };
    let (r, disk) = take(vendor_disk(SECTORS), &mut full);
    assert!(matches!(r, Err(Stop::Computer(_))));
    assert!(disk.log.is_empty());
    assert_eq!(names(&dir), [IMAGE]);
    take(vendor_disk(SECTORS), f.parts().0).0.unwrap();

    // while the record is saved
    f.parts().1.save(&record()).unwrap();
    let e = f.parts().1.dir.stage(RECORD, |w| {
        w.write_all(b"{\"form")?;
        Err(io::Error::from_raw_os_error(libc::ENOSPC))
    });
    refused(e, "No space left");
    assert_eq!(names(&dir), [IMAGE, MANIFEST, RECORD]);
    assert_eq!(f.parts().1.load().unwrap(), Some(record()));
}

#[test]
fn a_backup_that_doesnt_fit_is_refused_before_it_is_read() {
    let p = Path::new("there");
    assert!(fits(1000, 1000 + MARGIN, p).is_ok());
    refused(fits(1001, 1000 + MARGIN, p), "not enough room");
    refused(fits(u64::MAX, u64::MAX, p), "not enough room");
    let t = Temp::new("room");
    let mut f = ReaderFolder::create(&t.folder()).unwrap();
    f.parts().0.room_for(512).unwrap();
    refused(f.parts().0.room_for(u64::MAX / 2), "not enough room");
    // and the backup stops there, with nothing stored
    let mut full = Filling { inner: f.parts().0, left: 0 };
    let e = take(vendor_disk(SECTORS), &mut full).0.err().unwrap();
    assert_eq!(e, Stop::Computer("not enough room".into()));
    assert_eq!(std::fs::metadata(t.folder().join(IMAGE)).unwrap().len(), 0);
}

#[test]
fn clearing_the_record_keeps_the_backup() {
    let t = Temp::new("clear");
    let dir = t.folder();
    let mut f = backed_up(&t);
    f.parts().1.save(&record()).unwrap();
    f.parts().1.clear().unwrap();
    f.parts().1.clear().unwrap();
    assert_eq!(f.parts().1.load().unwrap(), None);
    assert_eq!(names(&dir), [IMAGE, MANIFEST]);
    reopen_backup(f.parts().0, 8).unwrap();
}

struct Img(Vec<u8>);

impl ReadAt for Img {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        let at = offset as usize;
        buf.copy_from_slice(self.0.get(at..at + buf.len()).ok_or("past the image")?);
        Ok(())
    }
}

impl Image for Img {
    fn size(&self) -> u64 {
        self.0.len() as u64
    }
}

fn setup() -> Setup {
    let p = |start, sectors| Partition { kind: 0x83, start, sectors };
    Setup {
        layout: Layout {
            signature: 0x1122_3344,
            partitions: vec![p(72, 32), p(104, 32), p(136, 128), p(264, 248)],
        },
        floor: FLOOR,
        chunk: 8,
    }
}

fn images() -> [Img; 4] {
    [
        Img(pattern(20 * 512 + 100, 1)),
        Img(pattern(32 * 512, 2)),
        Img(pattern(100 * 512 + 1, 3)),
        Img(pattern(200 * 512, 4)),
    ]
}

/// One run of an installer: it opens the folder, or makes it, and installs.
fn run(dir: &Path, c: &mut Client<Loop>) -> Result<(), Stop> {
    let mut f = match dir.exists() {
        true => ReaderFolder::open(dir),
        false => ReaderFolder::create(dir),
    }
    .map_err(Stop::Computer)?;
    let (store, journal) = f.parts();
    let backup = match store.manifest().map_err(Stop::Computer)? {
        Some(_) => reopen_backup(store, 8)?,
        None => take_backup(c, store, FLOOR, 8, &mut quiet)?,
    };
    let [a, b, d, e] = &mut images();
    install(c, journal, &backup, &setup(), &mut [a, b, d, e], false, &mut quiet)
}

#[test]
fn install_cut_resume_and_restore_through_the_folder() {
    let t = Temp::new("whole");
    let dir = t.folder();
    let mut disk = vendor_disk(SECTORS);
    disk.cut = Some((20, Torn::Half));
    let mut c = client(disk, FLOOR);
    assert!(matches!(run(&dir, &mut c), Err(Stop::Reader(_))));
    let disk = disk_of(c);
    assert_eq!(disk.log.len(), 20);
    let cut: Record = serde_json::from_slice(&std::fs::read(dir.join(RECORD)).unwrap()).unwrap();
    assert!(cut.begun && !cut.finished);

    let mut c = client(disk.restarted(), FLOOR);
    run(&dir, &mut c).unwrap();
    let disk = disk_of(c);
    for (image, p) in images().iter().zip(&setup().layout.partitions) {
        let at = (p.start * 512) as usize;
        assert!(disk.data[at..at + image.0.len()] == image.0[..]);
    }
    assert!(disk.data[446..510] == setup().layout.table_fields()[4..]);
    assert!(std::fs::read(dir.join(IMAGE)).unwrap() == vendor_disk(SECTORS).data);

    let mut f = ReaderFolder::open(&dir).unwrap();
    let (store, journal) = f.parts();
    assert!(journal.load().unwrap().unwrap().finished);
    let backup = reopen_backup(store, 8).unwrap();
    let mut c = client(disk.restarted(), FLOOR);
    restore(&mut c, journal, store, &backup, 8, &mut quiet).unwrap();
    assert!(disk_of(c).data == vendor_disk(SECTORS).data);
    assert_eq!(names(&dir), [IMAGE, MANIFEST]);
}
