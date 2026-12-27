// SPDX-License-Identifier: GPL-2.0-or-later
//! The e-reader's installation on a simulated disk, through the real writer
//! and its protocol: a power cut at every write (whole and torn) and at every
//! save of the record, each resumed; reads that differ; and the restore.

#[path = "../../readerwrite/tests/common/mod.rs"]
mod sim;

use glassine_installer::reader_execute::*;
use glassine_installer::table::ReadAt;
use glassine_installer_readerwrite::{Client, FLOOR, Layout, Partition};
use sim::{Loop, SimDisk, Torn, client, disk_of, pattern, vendor_disk};

const SECTORS: u64 = 512;
const SMALL_FLOOR: u64 = 64;

fn setup() -> Setup {
    let p = |start, sectors| Partition { kind: 0x83, start, sectors };
    Setup {
        layout: Layout {
            signature: 0x1122_3344,
            partitions: vec![p(72, 32), p(104, 32), p(136, 128), p(264, 248)],
        },
        floor: SMALL_FLOOR,
        chunk: 8,
    }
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

/// boot, trial, system, data; shorter than their partitions, one of them full.
fn images() -> [Img; 4] {
    [
        Img(pattern(20 * 512 + 100, 1)),
        Img(pattern(32 * 512, 2)),
        Img(pattern(100 * 512 + 1, 3)),
        Img(pattern(200 * 512, 4)),
    ]
}

#[derive(Default, Clone)]
struct Store {
    data: Vec<u8>,
    manifest: Option<Vec<u8>>,
    /// the byte that the store loses
    bad: Option<u64>,
}

impl ReadAt for Store {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        let at = offset as usize;
        buf.copy_from_slice(self.data.get(at..at + buf.len()).ok_or("past the backup")?);
        Ok(())
    }
}

impl BackupStore for Store {
    fn room_for(&mut self, _: u64) -> Result<(), String> {
        Ok(())
    }
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), String> {
        let at = offset as usize;
        self.data.resize(self.data.len().max(at + data.len()), 0);
        self.data[at..at + data.len()].copy_from_slice(data);
        if let Some(b) = self.bad.filter(|b| (offset..offset + data.len() as u64).contains(b)) {
            self.data[b as usize] ^= 1;
        }
        Ok(())
    }
    fn sync(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn manifest(&mut self) -> Result<Option<Vec<u8>>, String> {
        Ok(self.manifest.clone())
    }
    fn save_manifest(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.manifest = Some(bytes.to_vec());
        Ok(())
    }
}

#[derive(Default, Clone)]
struct Book {
    record: Option<Record>,
    saves: usize,
    /// the n-th save fails; `true` when it had reached the disk
    cut: Option<(usize, bool)>,
}

impl Journal for Book {
    fn load(&mut self) -> Result<Option<Record>, String> {
        Ok(self.record.clone())
    }
    fn save(&mut self, record: &Record) -> Result<(), String> {
        self.saves += 1;
        if let Some((_, reached)) = self.cut.filter(|c| c.0 == self.saves) {
            if reached {
                self.record = Some(record.clone());
            }
            return Err("the computer stopped".into());
        }
        self.record = Some(record.clone());
        Ok(())
    }
    fn clear(&mut self) -> Result<(), String> {
        self.record = None;
        Ok(())
    }
}

fn quiet(_: &str, _: u64, _: u64) {}

fn backup_of(c: &mut Client<Loop>, store: &mut Store) -> Result<VerifiedBackup, Stop> {
    if store.manifest.is_some() {
        reopen_backup(store, 8)
    } else {
        take_backup(c, store, SMALL_FLOOR, 8, &mut quiet)
    }
}

/// One run of the installer, from the reader's start.
fn run_with(disk: SimDisk, book: &mut Book, store: &mut Store, images: &mut [Img; 4]) -> (Result<(), Stop>, SimDisk) {
    run_again(disk, book, store, images, false)
}

fn run_again(disk: SimDisk, book: &mut Book, store: &mut Store, images: &mut [Img; 4], again: bool) -> (Result<(), Stop>, SimDisk) {
    let mut c = client(disk, SMALL_FLOOR);
    let [a, b, d, e] = images;
    let result = backup_of(&mut c, store).and_then(|backup| install(&mut c, book, &backup, &setup(), &mut [a, b, d, e], again, &mut quiet));
    (result, disk_of(c))
}

fn run(disk: SimDisk, book: &mut Book, store: &mut Store) -> (Result<(), Stop>, SimDisk) {
    run_with(disk, book, store, &mut images())
}

fn run_restore(disk: SimDisk, book: &mut Book, store: &mut Store) -> (Result<(), Stop>, SimDisk) {
    let mut c = client(disk, SMALL_FLOOR);
    let result = reopen_backup(store, 8).and_then(|backup| restore(&mut c, book, store, &backup, 8, &mut quiet));
    (result, disk_of(c))
}

/// The protected area is as the maker's disk had it.
fn protected_kept(disk: &SimDisk) {
    let v = vendor_disk(SECTORS);
    assert!(disk.sectors(1, SMALL_FLOOR) == v.sectors(1, SMALL_FLOOR), "the protected area changed");
    assert!(disk.data[..440] == v.data[..440] && disk.data[444..446] == v.data[444..446]);
    assert_eq!(disk.data[510..512], [0x55, 0xaa]);
}

fn installed(disk: &SimDisk) {
    protected_kept(disk);
    assert_eq!(disk.data[440..444], 0x1122_3344u32.to_le_bytes());
    assert_eq!(disk.data[440..444], setup().layout.table_fields()[..4]);
    assert_eq!(disk.data[446..510], setup().layout.table_fields()[4..]);
    for (image, p) in images().iter().zip(&setup().layout.partitions) {
        let at = (p.start * 512) as usize;
        assert!(disk.data[at..at + image.0.len()] == image.0[..], "partition at {} is wrong", p.start);
    }
}

/// An installed disk, with its backup and record.
fn done() -> (SimDisk, Book, Store) {
    let (mut book, mut store) = (Book::default(), Store::default());
    let (result, disk) = run(vendor_disk(SECTORS), &mut book, &mut store);
    result.unwrap();
    (disk, book, store)
}

#[test]
fn a_full_install_writes_in_order_and_the_table_once_at_the_end() {
    let (disk, book, store) = done();
    installed(&disk);
    assert!(book.record.unwrap().finished);
    assert!(store.data == vendor_disk(SECTORS).data);
    // FR-010: data, system, trial, boot, table
    let order: Vec<u64> = disk
        .log
        .iter()
        .map(|&(at, _)| setup().layout.partitions.iter().rposition(|p| at / 512 >= p.start).map_or(0, |i| i as u64 + 1))
        .collect();
    let mut steps = order.clone();
    steps.dedup();
    assert_eq!(steps, [4, 3, 2, 1, 0]);
    assert_eq!(disk.log.iter().filter(|w| w.0 == 0).count(), 1);
    assert_eq!(*disk.log.last().unwrap(), (0, 512));
    // and nothing between the protected area and the first partition
    let v = vendor_disk(SECTORS);
    assert!(disk.sectors(SMALL_FLOOR, 72) == v.sectors(SMALL_FLOOR, 72));
    // A second run has nothing to do.
    let (mut book, mut store) = (done().1, store);
    let (result, again) = run(disk.restarted(), &mut book, &mut store);
    result.unwrap();
    assert!(again.log.is_empty());
    // and doesn't call other images installed
    let (_, mut book, mut store) = done();
    let mut newer = images();
    newer[3] = Img(pattern(180 * 512, 9));
    let (result, again) = run_with(disk.restarted(), &mut book, &mut store, &mut newer);
    untouched(result, &again, "other images");
}

/// The images of a later release.
fn newer() -> [Img; 4] {
    [
        Img(pattern(25 * 512, 11)),
        Img(pattern(25 * 512, 11)),
        Img(pattern(110 * 512, 12)),
        Img(vec![0; 16 * 512]),
    ]
}

fn holds(disk: &SimDisk, images: &[Img; 4]) -> bool {
    images.iter().zip(&setup().layout.partitions).all(|(image, p)| {
        let at = (p.start * 512) as usize;
        disk.data[at..at + image.0.len()] == image.0[..]
    })
}

/// FR-018: over a finished installation, cut at every write and resumed by a
/// plain run; the backup is still the maker's storage and can be put back.
#[test]
fn a_new_installation_over_a_finished_one_cut_at_any_write() {
    let (disk, book, store) = done();
    let (result, whole) = run_again(disk.restarted(), &mut book.clone(), &mut store.clone(), &mut newer(), true);
    result.unwrap();
    assert!(holds(&whole, &newer()));
    let writes = whole.log.len();
    for n in 1..=writes {
        for torn in [Torn::Nothing, Torn::Half, Torn::AllButOneSector, Torn::All] {
            let (mut book, mut store) = (book.clone(), store.clone());
            let mut start = disk.restarted();
            start.cut = Some((n, torn));
            let (result, cut) = run_again(start, &mut book, &mut store, &mut newer(), true);
            assert!(result.is_err(), "write {n} {torn:?}");
            protected_kept(&cut);
            let record = book.record.clone().unwrap();
            assert!(record.again && !record.finished, "write {n} {torn:?}");
            let (result, disk) = run_with(cut.restarted(), &mut book, &mut store, &mut newer());
            result.unwrap_or_else(|e| panic!("write {n} {torn:?}: {e}"));
            protected_kept(&disk);
            assert!(holds(&disk, &newer()), "write {n} {torn:?}");
            assert_eq!(disk.data[440..444], setup().layout.table_fields()[..4]);
            assert_eq!(disk.data[446..510], setup().layout.table_fields()[4..]);
            let record = book.record.clone().unwrap();
            assert!(record.finished && !record.again);
            assert!(store.data == vendor_disk(SECTORS).data);
            let (result, disk) = run_restore(disk.restarted(), &mut book, &mut store);
            result.unwrap();
            assert!(disk.data == vendor_disk(SECTORS).data);
        }
    }
}

/// Asked for where nothing is finished, it changes nothing about the rules.
#[test]
fn a_new_installation_needs_a_finished_one_and_this_reader() {
    let (mut book, mut store) = (Book::default(), Store::default());
    let (result, disk) = run_again(vendor_disk(SECTORS), &mut book, &mut store, &mut images(), true);
    result.unwrap();
    installed(&disk);
    // the table isn't the installation's any more
    let (_, mut book, mut store) = done();
    let (result, disk) = run_again(vendor_disk(SECTORS), &mut book, &mut store, &mut newer(), true);
    assert!(result.is_err() && disk.log.is_empty());
    // another reader's protected area
    let (disk, mut book, mut store) = done();
    let mut other = disk.restarted();
    other.data[10 * 512] ^= 1;
    let (result, disk) = run_again(other, &mut book, &mut store, &mut newer(), true);
    assert!(result.is_err() && disk.log.is_empty());
}

#[test]
fn a_cut_at_any_write_is_finished_by_a_second_run() {
    let writes = done().0.log.len();
    assert!(writes > 40);
    for n in 1..=writes {
        for torn in [Torn::Nothing, Torn::Half, Torn::AllButOneSector, Torn::All] {
            let (mut book, mut store) = (Book::default(), Store::default());
            let mut disk = vendor_disk(SECTORS);
            disk.cut = Some((n, torn));
            let (result, disk) = run(disk, &mut book, &mut store);
            assert!(result.is_err(), "write {n} {torn:?}");
            assert_eq!(disk.log.len(), n);
            protected_kept(&disk);
            if n < writes {
                assert!(disk.data[..512] == vendor_disk(SECTORS).data[..512], "write {n} {torn:?}");
            }
            let (result, disk) = run(disk.restarted(), &mut book, &mut store);
            result.unwrap_or_else(|e| panic!("write {n} {torn:?}: {e}"));
            installed(&disk);
            assert!(book.record.as_ref().unwrap().finished);
        }
    }
}

#[test]
fn a_table_write_torn_inside_the_sector_is_finished() {
    let writes = done().0.log.len();
    for bytes in [1, 442, 450, 470, 500] {
        let (mut book, mut store) = (Book::default(), Store::default());
        let mut disk = vendor_disk(SECTORS);
        disk.cut = Some((writes, Torn::Bytes(bytes)));
        let (result, disk) = run(disk, &mut book, &mut store);
        assert!(result.is_err());
        protected_kept(&disk);
        let (result, disk) = run(disk.restarted(), &mut book, &mut store);
        result.unwrap_or_else(|e| panic!("{bytes} bytes: {e}"));
        installed(&disk);
    }
}

#[test]
fn a_cut_at_any_save_of_the_record_is_finished() {
    let saves = done().1.saves;
    for n in 1..=saves {
        for reached in [false, true] {
            let (mut book, mut store) = (Book::default(), Store::default());
            book.cut = Some((n, reached));
            let (result, disk) = run(vendor_disk(SECTORS), &mut book, &mut store);
            assert!(matches!(result, Err(Stop::Computer(_))), "save {n}");
            protected_kept(&disk);
            if n == 1 {
                assert!(disk.log.is_empty() && !disk.writable, "written before the record");
            }
            book.cut = None;
            let (result, disk) = run(disk.restarted(), &mut book, &mut store);
            result.unwrap_or_else(|e| panic!("save {n} {reached}: {e}"));
            installed(&disk);
        }
    }
}

#[test]
fn a_write_that_reads_back_otherwise_stops_and_names_the_partition() {
    let log = done().0.log;
    let l = setup().layout;
    for (step, p) in [(Step::Data, 3), (Step::System, 2), (Step::Trial, 1), (Step::Boot, 0)] {
        let p = l.partitions[p];
        let n = 1 + log.iter().position(|w| (p.start..p.start + p.sectors).contains(&(w.0 / 512))).unwrap();
        let (mut book, mut store) = (Book::default(), Store::default());
        let mut disk = vendor_disk(SECTORS);
        disk.corrupt = Some(n);
        let (result, disk) = run(disk, &mut book, &mut store);
        assert_eq!(result, Err(Stop::ReadBack(step)));
        assert!(result.unwrap_err().to_string().contains(step.name()));
        assert_eq!(disk.log.len(), n, "nothing is written after it");
        assert!(disk.data[..512] == vendor_disk(SECTORS).data[..512]);
        protected_kept(&disk);
        let (result, disk) = run(disk.restarted(), &mut book, &mut store);
        result.unwrap();
        installed(&disk);
    }
    // the table
    let (mut book, mut store) = (Book::default(), Store::default());
    let mut disk = vendor_disk(SECTORS);
    disk.corrupt = Some(log.len());
    let (result, disk) = run(disk, &mut book, &mut store);
    assert_eq!(result, Err(Stop::ReadBack(Step::Table)));
    assert!(!book.record.as_ref().unwrap().finished);
    protected_kept(&disk);
    let (result, disk) = run(disk.restarted(), &mut book, &mut store);
    result.unwrap();
    installed(&disk);
}

#[test]
fn a_finished_partition_that_changed_since_is_written_again() {
    let (mut book, mut store) = (Book::default(), Store::default());
    let mut disk = vendor_disk(SECTORS);
    disk.cut = Some((done().0.log.len(), Torn::Nothing));
    let (_, disk) = run(disk, &mut book, &mut store);
    let mut disk = disk.restarted();
    // the maker's system was started and wrote where the data partition is
    disk.data[300 * 512] ^= 0xff;
    let (result, disk) = run(disk, &mut book, &mut store);
    result.unwrap();
    installed(&disk);
}

#[test]
fn other_images_on_a_second_run_are_all_written() {
    let (mut book, mut store) = (Book::default(), Store::default());
    let mut disk = vendor_disk(SECTORS);
    disk.cut = Some((done().0.log.len(), Torn::Nothing));
    let (_, disk) = run(disk, &mut book, &mut store);
    let mut newer = images();
    newer[3] = Img(pattern(180 * 512, 9));
    let (result, disk) = run_with(disk.restarted(), &mut book, &mut store, &mut newer);
    result.unwrap();
    assert!(disk.sectors(264, 264 + 180) == &newer[3].0[..]);
}

fn untouched(result: Result<(), Stop>, disk: &SimDisk, says: &str) {
    let e = result.unwrap_err().to_string();
    assert!(e.contains(says), "{e}");
    assert!(disk.log.is_empty(), "something was written");
}

#[test]
fn nothing_is_written_without_a_backup_that_two_reads_agree_on() {
    // the second read of one sector differs, anywhere on the disk
    for byte in [0, 500, 40 * 512, 300 * 512 + 7, SECTORS * 512 - 1] {
        let (mut book, mut store) = (Book::default(), Store::default());
        let mut disk = vendor_disk(SECTORS);
        disk.flaky = Some((byte, if byte < 512 { 3 } else { 2 }));
        let (result, disk) = run(disk, &mut book, &mut store);
        untouched(result, &disk, "second read");
        assert!(store.manifest.is_none() && book.record.is_none() && !disk.writable);
    }
    // the computer's copy isn't what was read
    let (mut book, mut store) = (Book::default(), Store::default());
    store.bad = Some(100 * 512);
    let (result, disk) = run(vendor_disk(SECTORS), &mut book, &mut store);
    untouched(result, &disk, "second read");
}

#[test]
fn a_backup_is_never_overwritten_and_a_damaged_one_is_refused() {
    let (disk, mut book, mut store) = done();
    let mut c = client(disk.restarted(), SMALL_FLOOR);
    assert!(matches!(take_backup(&mut c, &mut store, SMALL_FLOOR, 8, &mut quiet), Err(Stop::Refused(_))));
    assert!(store.data == vendor_disk(SECTORS).data);
    store.data[200 * 512] ^= 1;
    let (result, disk) = run_restore(disk.restarted(), &mut book, &mut store);
    untouched(result, &disk, "damaged");
    let (result, disk) = run(disk, &mut book, &mut store);
    untouched(result, &disk, "damaged");
}

#[test]
fn what_doesnt_fit_the_backup_is_refused_before_anything_is_written() {
    let backed_up = || {
        let mut store = Store::default();
        let mut c = client(vendor_disk(SECTORS), SMALL_FLOOR);
        take_backup(&mut c, &mut store, SMALL_FLOOR, 8, &mut quiet).unwrap();
        store
    };
    let try_on = |disk: SimDisk, says: &str| {
        let (result, disk) = run(disk, &mut Book::default(), &mut backed_up());
        untouched(result, &disk, says);
    };
    // the reader was used since the backup
    let mut d = vendor_disk(SECTORS);
    d.data[300 * 512] ^= 1;
    try_on(d, "changed since this backup");
    // another reader, or a damaged protected area
    let mut d = vendor_disk(SECTORS);
    d.data[30 * 512] ^= 1;
    try_on(d, "protected area differs");
    let mut d = vendor_disk(SECTORS);
    d.data[10] ^= 1;
    try_on(d, "protected area differs");
    let mut d = vendor_disk(SECTORS);
    d.data[450] ^= 1;
    try_on(d, "table changed");
    try_on(vendor_disk(SECTORS + 8), "size");

    // an image that doesn't fit, or an empty one
    for bad in [33 * 512, 0] {
        let mut big = images();
        big[0] = Img(vec![1; bad]);
        let (result, disk) = run_with(vendor_disk(SECTORS), &mut Book::default(), &mut Store::default(), &mut big);
        untouched(result, &disk, "partition 1");
    }

    // a record that belongs to another backup
    let (_, mut book, _) = done();
    book.record.as_mut().unwrap().backup = "0".repeat(64);
    let (result, disk) = run(vendor_disk(SECTORS), &mut book, &mut backed_up());
    untouched(result, &disk, "another backup");
}

#[test]
fn restore_puts_the_maker_s_disk_back_with_the_table_last() {
    let (disk, mut book, mut store) = done();
    let (result, disk) = run_restore(disk.restarted(), &mut book, &mut store);
    result.unwrap();
    assert!(disk.data == vendor_disk(SECTORS).data);
    assert!(book.record.is_none());
    assert!(disk.log.iter().all(|w| w.0 == 0 || w.0 >= SMALL_FLOOR * 512));
    assert_eq!(*disk.log.last().unwrap(), (0, 512));
    assert_eq!(disk.log.iter().filter(|w| w.0 == 0).count(), 1);
    // and it can be installed again with the same backup
    let (result, disk) = run(disk.restarted(), &mut book, &mut store);
    result.unwrap();
    installed(&disk);
}

#[test]
fn restore_after_an_installation_cut_in_the_middle() {
    let (mut book, mut store) = (Book::default(), Store::default());
    let mut disk = vendor_disk(SECTORS);
    disk.cut = Some((10, Torn::Half));
    let (_, disk) = run(disk, &mut book, &mut store);
    let (result, disk) = run_restore(disk.restarted(), &mut book, &mut store);
    result.unwrap();
    assert!(disk.data == vendor_disk(SECTORS).data);
}

#[test]
fn a_restore_cut_at_any_write_is_finished_by_a_second_run() {
    let (installed_disk, book, store) = done();
    let writes = run_restore(installed_disk.restarted(), &mut book.clone(), &mut store.clone()).1.log.len();
    assert!(writes > 50);
    for n in 1..=writes {
        for torn in [Torn::Nothing, Torn::Half, Torn::All, Torn::Bytes(450)] {
            let (mut book, mut store) = (book.clone(), store.clone());
            let mut disk = installed_disk.restarted();
            disk.cut = Some((n, torn));
            let (result, disk) = run_restore(disk, &mut book, &mut store);
            assert!(result.is_err());
            protected_kept(&disk);
            if n < writes {
                assert!(disk.data[..512] == installed_disk.data[..512], "the table before the partitions");
            }
            // An installation doesn't start over a half restored storage.
            let before = disk.data.clone();
            let (result, disk) = run(disk.restarted(), &mut book, &mut store);
            untouched(result, &disk, "restore again");
            assert!(disk.data == before);
            let (result, disk) = run_restore(disk.restarted(), &mut book, &mut store);
            result.unwrap_or_else(|e| panic!("write {n} {torn:?}: {e}"));
            assert!(disk.data == vendor_disk(SECTORS).data, "write {n} {torn:?}");
            assert!(book.record.is_none());
        }
    }
}

#[test]
fn a_restore_that_cant_be_recorded_writes_nothing_and_keeps_the_record() {
    let (disk, mut book, mut store) = done();
    let (before, record) = (disk.data.clone(), book.record.clone());
    book.cut = Some((book.saves + 1, false));
    let (result, disk) = run_restore(disk.restarted(), &mut book, &mut store);
    assert!(result.is_err());
    assert!(disk.log.is_empty() && disk.data == before);
    assert_eq!(book.record, record);
}

#[test]
fn restore_refuses_a_changed_protected_area() {
    let (disk, book, store) = done();
    for byte in [10, 512, 40 * 512, SMALL_FLOOR as usize * 512 - 1] {
        let mut d = disk.restarted();
        d.data[byte] ^= 1;
        let mut b = book.clone();
        let (result, d) = run_restore(d, &mut b, &mut store.clone());
        untouched(result, &d, "protected area differs");
        assert!(!d.writable && b.record.is_some());
    }
}

#[test]
fn a_restore_that_reads_back_otherwise_stops() {
    let (disk, book, store) = done();
    let writes = run_restore(disk.restarted(), &mut book.clone(), &mut store.clone()).1.log.len();
    for (n, stop) in [(3, Stop::RestoreReadBack(SMALL_FLOOR + 16)), (writes, Stop::ReadBack(Step::Table))] {
        let mut d = disk.restarted();
        d.corrupt = Some(n);
        let (mut book, mut store) = (book.clone(), store.clone());
        let (result, d) = run_restore(d, &mut book, &mut store);
        assert_eq!(result, Err(stop));
        assert_eq!(d.log.len(), n);
        let (result, d) = run_restore(d.restarted(), &mut book, &mut store);
        result.unwrap();
        assert!(d.data == vendor_disk(SECTORS).data);
    }
}

#[test]
fn the_vision_3_hd_layout_is_the_specs_table() {
    let s = vision_3_hd(7_733_248);
    let got: Vec<(u8, u64, u64)> = s.layout.partitions.iter().map(|p| (p.kind, p.start, p.sectors)).collect();
    assert_eq!(
        got,
        [
            (0x83, 40960, 65536),
            (0x83, 106496, 65536),
            (0x83, 172032, 3145728),
            (0x83, 3317760, 7_733_248 - 3317760)
        ]
    );
    assert_eq!((s.layout.signature, s.floor), (0x474c_5352, FLOOR));
    assert_eq!(FLOOR, 38912);
    s.layout.validate(FLOOR, 7_733_248).unwrap();
    // a storage too small for it
    assert!(vision_3_hd(3_317_760).layout.validate(FLOOR, 3_317_760).is_err());
}
