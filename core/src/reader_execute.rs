// SPDX-License-Identifier: GPL-2.0-or-later
//! The installation of an e-reader (specs/007-reader-install): the computer
//! writes the reader's storage through the writer in its memory system, a
//! [`Reader`] (`readerwrite/`, in tests over a simulated disk). The writer
//! guards the storage by its own rules; this is what decides what is written,
//! and in which order.
//!
//! - Nothing is written without a [`VerifiedBackup`], which only
//!   [`take_backup`] and [`reopen_backup`] make.
//! - The order is data, system, trial, boot, then the table. Each chunk is
//!   flushed, read back and compared before the next.
//! - The [`Record`] is saved between steps. A step it holds as done is read
//!   again and compared; one that was cut runs again whole. Until the table
//!   is written the whole plan can be run again.
//! - [`restore`] puts back everything after the protected area and then the
//!   maker's table. It needs no record, only the backup.

use crate::ops::hex;
use crate::table::ReadAt;
use glassine_installer_readerwrite::layout::{fields_of, with_fields};
use glassine_installer_readerwrite::{Client, Error, ErrorKind, FLOOR, Identity, Layout, Partition, SECTOR, TableFields};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

/// The writer's requests.
pub trait Reader {
    fn identify(&mut self) -> Result<Identity, Error>;
    fn read(&mut self, sector: u64, count: u32) -> Result<Vec<u8>, Error>;
    fn hash(&mut self, sector: u64, count: u64) -> Result<[u8; 32], Error>;
    fn unlock(&mut self, first_sector: [u8; 32], layout: &Layout) -> Result<(), Error>;
    fn unlock_restore(&mut self, first_sector: [u8; 32]) -> Result<(), Error>;
    fn write(&mut self, sector: u64, data: &[u8]) -> Result<(), Error>;
    fn flush(&mut self) -> Result<(), Error>;
    fn write_table(&mut self, layout: &Layout) -> Result<(), Error>;
    fn restore_table(&mut self, fields: &TableFields) -> Result<(), Error>;
}

impl<S: Read + Write> Reader for Client<S> {
    fn identify(&mut self) -> Result<Identity, Error> {
        Client::identify(self)
    }
    fn read(&mut self, sector: u64, count: u32) -> Result<Vec<u8>, Error> {
        Client::read(self, sector, count)
    }
    fn hash(&mut self, sector: u64, count: u64) -> Result<[u8; 32], Error> {
        Client::hash(self, sector, count)
    }
    fn unlock(&mut self, first_sector: [u8; 32], layout: &Layout) -> Result<(), Error> {
        Client::unlock(self, first_sector, layout)
    }
    fn unlock_restore(&mut self, first_sector: [u8; 32]) -> Result<(), Error> {
        Client::unlock_restore(self, first_sector)
    }
    fn write(&mut self, sector: u64, data: &[u8]) -> Result<(), Error> {
        Client::write(self, sector, data)
    }
    fn flush(&mut self) -> Result<(), Error> {
        Client::flush(self)
    }
    fn write_table(&mut self, layout: &Layout) -> Result<(), Error> {
        Client::write_table(self, layout)
    }
    fn restore_table(&mut self, fields: &TableFields) -> Result<(), Error> {
        Client::restore_table(self, fields)
    }
}

/// Where and how to install.
#[derive(Debug, Clone)]
pub struct Setup {
    /// boot, trial, system, data, in this order
    pub layout: Layout,
    /// the first sector after the protected area
    pub floor: u64,
    /// sectors moved at once
    pub chunk: u32,
}

/// 1 MiB.
pub const CHUNK: u32 = 2048;

/// The Tolino Vision 3 HD's partitions (FR-009); the data partition reaches
/// the end of the storage.
pub fn vision_3_hd(disk_sectors: u64) -> Setup {
    let p = |start, sectors| Partition { kind: 0x83, start, sectors };
    Setup {
        layout: Layout {
            signature: 0x474c_5352,
            partitions: vec![
                p(40960, 65536),
                p(106496, 65536),
                p(172032, 3145728),
                p(3317760, disk_sectors.saturating_sub(3317760)),
            ],
        },
        floor: FLOOR,
        chunk: CHUNK,
    }
}

/// What the installation writes, in FR-010's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Data,
    System,
    Trial,
    Boot,
    Table,
}

impl Step {
    const PARTITIONS: [Step; 4] = [Step::Data, Step::System, Step::Trial, Step::Boot];

    /// Its place in the layout and among the images.
    fn index(self) -> usize {
        match self {
            Step::Boot => 0,
            Step::Trial => 1,
            Step::System => 2,
            Step::Data => 3,
            Step::Table => 4,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Step::Boot => "the boot partition (1)",
            Step::Trial => "the trial partition (2)",
            Step::System => "the system partition (3)",
            Step::Data => "the data partition (4)",
            Step::Table => "the partition table",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// It isn't done, and why.
    Refused(String),
    /// What was written reads back otherwise.
    ReadBack(Step),
    /// The same during a restore, from this sector on.
    RestoreReadBack(u64),
    /// The reader or the connection to it failed.
    Reader(Error),
    /// A file on the computer (backup, record, image) failed.
    Computer(String),
}

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Stop::Refused(m) => f.write_str(m),
            Stop::ReadBack(s) => write!(f, "{} reads back otherwise than written", s.name()),
            Stop::RestoreReadBack(s) => write!(f, "the storage at sector {s} reads back otherwise than written"),
            Stop::Reader(e) => write!(f, "the reader: {e}"),
            Stop::Computer(m) => f.write_str(m),
        }
    }
}

impl From<Error> for Stop {
    fn from(e: Error) -> Stop {
        Stop::Reader(e)
    }
}

fn computer(e: String) -> Stop {
    Stop::Computer(e)
}

fn refused(m: &str) -> Stop {
    Stop::Refused(m.into())
}

/// The backup on the computer: the storage's bytes, and a manifest.
pub trait BackupStore: ReadAt {
    /// Fails when a new backup of this many bytes can't be kept. Called before
    /// the first `write_at`.
    fn room_for(&mut self, bytes: u64) -> Result<(), String>;
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), String>;
    /// Makes what was written durable.
    fn sync(&mut self) -> Result<(), String>;
    fn manifest(&mut self) -> Result<Option<Vec<u8>>, String>;
    /// Saves the manifest atomically, durable before it returns.
    fn save_manifest(&mut self, bytes: &[u8]) -> Result<(), String>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Manifest {
    format: u32,
    disk_sectors: u64,
    floor: u64,
    sha256: String,
    /// of sectors 1 up to the floor
    protected_sha256: String,
    first_sector: String,
}

/// A backup of the whole storage that two reads agreed on.
pub struct VerifiedBackup {
    manifest: Manifest,
    first_sector: [u8; 512],
    /// taken in this run, so the storage is as it holds it
    fresh: bool,
    /// the chunk the pieces were hashed in
    chunk: u32,
    /// sha256 of each chunk of the stored copy
    pieces: Vec<[u8; 32]>,
}

impl VerifiedBackup {
    pub fn disk_sectors(&self) -> u64 {
        self.manifest.disk_sectors
    }
}

/// How far a part of the work is: (what, bytes done, bytes in all).
pub type Progress<'a> = dyn FnMut(&str, u64, u64) + 'a;

/// The chunks of `from..to` sectors: (first sector, sectors).
fn chunks(from: u64, to: u64, chunk: u32) -> impl Iterator<Item = (u64, u32)> {
    let chunk = chunk.max(1) as u64;
    (from..to).step_by(chunk as usize).map(move |s| (s, (to - s).min(chunk) as u32))
}

/// A chunk of the backup: (first sector, bytes).
type Chunk<'a> = dyn FnMut(u64, &[u8]) -> Result<(), Stop> + 'a;

/// Hashes the stored copy chunk by chunk, handing each chunk on.
fn stored(store: &mut dyn BackupStore, sectors: u64, floor: u64, chunk: u32, each: &mut Chunk) -> Result<(String, String, [u8; 512]), Stop> {
    let (mut all, mut protected) = (Sha256::new(), Sha256::new());
    let mut first = [0u8; 512];
    for (at, n) in chunks(0, sectors, chunk) {
        let mut b = vec![0; n as usize * SECTOR as usize];
        store.read_at(at * SECTOR, &mut b).map_err(computer)?;
        each(at, &b)?;
        all.update(&b);
        if at == 0 {
            first.copy_from_slice(&b[..512]);
        }
        let from = at.max(1);
        let to = (at + n as u64).min(floor);
        if from < to {
            protected.update(&b[((from - at) * SECTOR) as usize..((to - at) * SECTOR) as usize]);
        }
    }
    Ok((hex(&all.finalize()), hex(&protected.finalize()), first))
}

/// Reads the whole storage into an empty store, then reads it a second time
/// and compares that with what the store gives back.
pub fn take_backup(reader: &mut dyn Reader, store: &mut dyn BackupStore, floor: u64, chunk: u32, progress: &mut Progress) -> Result<VerifiedBackup, Stop> {
    if store.manifest().map_err(computer)?.is_some() {
        return Err(refused("there is a backup here already; it is never overwritten"));
    }
    let id = reader.identify()?;
    if id.sector_size as u64 != SECTOR || floor < 2 || id.sectors <= floor {
        return Err(refused("this isn't the storage of a supported reader"));
    }
    let bytes = id.sectors * SECTOR;
    store.room_for(bytes).map_err(computer)?;
    for (at, n) in chunks(0, id.sectors, chunk) {
        let b = reader.read(at, n)?;
        if b.len() as u64 != n as u64 * SECTOR {
            return Err(refused("the reader sent less than asked for"));
        }
        store.write_at(at * SECTOR, &b).map_err(computer)?;
        progress("backup", (at + n as u64) * SECTOR, bytes);
    }
    store.sync().map_err(computer)?;
    let mut pieces = vec![];
    let (sha256, protected_sha256, first_sector) = stored(store, id.sectors, floor, chunk, &mut |at, b| {
        pieces.push(Sha256::digest(b).into());
        let second = reader.hash(at, b.len() as u64 / SECTOR)?;
        if second[..] != Sha256::digest(b)[..] {
            return Err(refused("the second read of the storage differs from the backup: nothing is written"));
        }
        progress("verify the backup", at * SECTOR + b.len() as u64, bytes);
        Ok(())
    })?;
    let manifest = Manifest {
        format: 1,
        disk_sectors: id.sectors,
        floor,
        sha256,
        protected_sha256,
        first_sector: hex(&first_sector),
    };
    store
        .save_manifest(&serde_json::to_vec_pretty(&manifest).map_err(|e| computer(e.to_string()))?)
        .map_err(computer)?;
    Ok(VerifiedBackup {
        manifest,
        first_sector,
        fresh: true,
        chunk,
        pieces,
    })
}

/// The backup an earlier run verified, if the stored copy is still what the
/// two reads agreed on.
pub fn reopen_backup(store: &mut dyn BackupStore, chunk: u32) -> Result<VerifiedBackup, Stop> {
    let m = store.manifest().map_err(computer)?.ok_or_else(|| refused("there is no finished backup here"))?;
    let manifest: Manifest = serde_json::from_slice(&m)
        // the parser's message could repeat what the manifest holds (FR-008)
        .map_err(|_| computer("the backup's manifest is damaged or cut short".into()))?;
    if manifest.format != 1 || manifest.floor < 2 || manifest.disk_sectors <= manifest.floor || manifest.disk_sectors > u64::MAX / SECTOR {
        return Err(refused("the backup's manifest isn't one this installer wrote"));
    }
    let mut pieces = vec![];
    let (sha256, protected, first_sector) = stored(store, manifest.disk_sectors, manifest.floor, chunk, &mut |_, b| {
        pieces.push(Sha256::digest(b).into());
        Ok(())
    })?;
    if sha256 != manifest.sha256 || protected != manifest.protected_sha256 || hex(&first_sector) != manifest.first_sector {
        return Err(refused("the backup is damaged: it isn't what was verified when it was taken"));
    }
    Ok(VerifiedBackup {
        manifest,
        first_sector,
        fresh: false,
        chunk,
        pieces,
    })
}

/// The content of a partition. It may be shorter than the partition.
pub trait Image: ReadAt {
    fn size(&self) -> u64;
}

/// How far the installation is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub format: u32,
    /// sha256 of the backup taken before the first write
    pub backup: String,
    /// the disk's number and entries to be written
    pub table: String,
    /// sha256 of each image, in the layout's order
    pub images: Vec<String>,
    /// a partition's write has begun
    pub begun: bool,
    pub done: [bool; 4],
    pub table_begun: bool,
    pub finished: bool,
    /// a restore has begun and hasn't ended
    #[serde(default)]
    pub restoring: bool,
    /// installs over a finished installation: the table was already the new
    /// one at the start, so the table alone doesn't say that everything is there
    #[serde(default)]
    pub again: bool,
}

/// Where the record is kept.
pub trait Journal {
    fn load(&mut self) -> Result<Option<Record>, String>;
    /// Saves atomically, durable before it returns.
    fn save(&mut self, record: &Record) -> Result<(), String>;
    fn clear(&mut self) -> Result<(), String>;
}

/// The storage is this backup's: the same size, and the protected area as the
/// backup holds it.
fn same_reader(reader: &mut dyn Reader, backup: &VerifiedBackup) -> Result<Identity, Stop> {
    let id = reader.identify()?;
    let m = &backup.manifest;
    if id.sector_size as u64 != SECTOR || id.sectors != m.disk_sectors {
        return Err(refused("the storage isn't the size of the backed up one: is this the same reader?"));
    }
    let original = fields_of(&backup.first_sector);
    if with_fields(&id.first_sector, &original) != backup.first_sector || hex(&reader.hash(1, m.floor - 1)?) != m.protected_sha256 {
        return Err(refused("the protected area differs from the backup: nothing is written"));
    }
    Ok(id)
}

/// One image on its partition, chunk by chunk: written and read back, or
/// only compared. `false` when what the storage holds differs.
fn partition(
    reader: &mut dyn Reader,
    part: &Partition,
    image: &mut dyn Image,
    chunk: u32,
    write: bool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<bool, Stop> {
    let len = image.size();
    let sectors = len.div_ceil(SECTOR);
    for (at, n) in chunks(0, sectors, chunk) {
        // the last sector is filled up with zeros
        let mut b = vec![0; n as usize * SECTOR as usize];
        let have = (len - at * SECTOR).min(b.len() as u64) as usize;
        image.read_at(at * SECTOR, &mut b[..have]).map_err(computer)?;
        if write {
            reader.write(part.start + at, &b)?;
            reader.flush()?;
        }
        if reader.hash(part.start + at, n as u64)?[..] != Sha256::digest(&b)[..] {
            return Ok(false);
        }
        progress(((at + n as u64) * SECTOR).min(len), len);
    }
    Ok(true)
}

fn image_sha(image: &mut dyn Image) -> Result<String, Stop> {
    let len = image.size();
    let mut h = Sha256::new();
    let mut b = vec![0; 1 << 20];
    let mut at = 0;
    while at < len {
        let n = (len - at).min(b.len() as u64) as usize;
        image.read_at(at, &mut b[..n]).map_err(computer)?;
        h.update(&b[..n]);
        at += n as u64;
    }
    Ok(hex(&h.finalize()))
}

/// Whether the storage is still what the backup holds, asked chunk by chunk:
/// one hash of a whole storage would take longer than a transfer may.
fn unchanged(reader: &mut dyn Reader, backup: &VerifiedBackup, progress: &mut Progress) -> Result<bool, Stop> {
    let sectors = backup.manifest.disk_sectors;
    for ((at, n), piece) in chunks(0, sectors, backup.chunk).zip(&backup.pieces) {
        if reader.hash(at, n as u64)? != *piece {
            return Ok(false);
        }
        progress("compare with the backup", (at + n as u64) * SECTOR, sectors * SECTOR);
    }
    Ok(true)
}

/// Installs the four images (boot, trial, system, data), or finishes what a
/// cut run left. Over an installation the record calls finished it writes
/// nothing, unless `again` asks for a new one: the four partitions are then
/// written anew, with these images.
pub fn install(
    reader: &mut dyn Reader,
    journal: &mut dyn Journal,
    backup: &VerifiedBackup,
    setup: &Setup,
    images: &mut [&mut dyn Image; 4],
    again: bool,
    progress: &mut Progress,
) -> Result<(), Stop> {
    let m = &backup.manifest;
    let layout = &setup.layout;
    layout.validate(setup.floor, m.disk_sectors).map_err(Stop::Refused)?;
    if layout.partitions.len() != 4 || setup.floor != m.floor {
        return Err(refused("the layout and the backup don't fit together"));
    }
    let mut shas = vec![];
    for (i, (image, p)) in images.iter_mut().zip(&layout.partitions).enumerate() {
        if image.size() == 0 || image.size() > p.sectors * SECTOR {
            return Err(Stop::Refused(format!("the image for partition {} is empty or doesn't fit it", i + 1)));
        }
        shas.push(image_sha(&mut **image)?);
    }

    let id = same_reader(reader, backup)?;
    let target = layout.table_fields();
    let current = fields_of(&id.first_sector);
    let mut record = match journal.load().map_err(computer)? {
        Some(r) if r.restoring => {
            return Err(refused(
                "a restore of the backup was cut short, and the reader's storage is half restored: restore again first",
            ));
        }
        Some(r) => {
            if r.format != 1 || r.backup != m.sha256 || r.table != hex(&target) {
                return Err(refused("the record of the unfinished installation belongs to another backup or layout"));
            }
            r
        }
        None => Record {
            format: 1,
            backup: m.sha256.clone(),
            table: hex(&target),
            images: shas.clone(),
            begun: false,
            done: [false; 4],
            table_begun: false,
            finished: false,
            restoring: false,
            again: false,
        },
    };
    if again && record.finished && current == target {
        record = Record {
            images: shas.clone(),
            begun: true,
            done: [false; 4],
            table_begun: true,
            finished: false,
            again: true,
            ..record
        };
    }
    // Set until the new installation is finished: the partitions decide then.
    let again = record.again && !record.finished;
    if !again && (record.finished || current == target) && record.images != shas {
        return Err(refused("the reader already has the new table, written with other images"));
    }
    if record.finished {
        return match current == target {
            true => Ok(()),
            false => Err(refused("the record says the installation is finished, but the table isn't its table")),
        };
    }
    if current == target && !again {
        // The table is written last: with it, everything is there.
        if !record.table_begun {
            return Err(refused("the storage already has the new table, which this installation didn't write"));
        }
        record.finished = true;
        return journal.save(&record).map_err(computer);
    }
    // A table write that was cut may have left anything in the entries.
    if current != fields_of(&backup.first_sector) && !record.table_begun {
        return Err(refused("the partition table changed since the backup"));
    }
    // Before the first write the backup must still be what the storage holds.
    if !record.begun && !backup.fresh && !unchanged(reader, backup, progress)? {
        return Err(refused(
            "the storage changed since this backup was taken, and no record says an installation did it; if the reader was used since, take a new backup into another folder and keep this one",
        ));
    }
    if record.images != shas {
        // other images: every partition is written again
        record.images = shas;
        record.done = [false; 4];
    }
    journal.save(&record).map_err(computer)?;
    reader.unlock(Sha256::digest(id.first_sector).into(), layout)?;

    // What an earlier run finished is compared again: the reader may have been
    // used since.
    for step in Step::PARTITIONS {
        let i = step.index();
        if record.done[i] {
            record.done[i] = partition(reader, &layout.partitions[i], &mut *images[i], setup.chunk, false, &mut |d, t| {
                progress(step.name(), d, t)
            })?;
        }
    }
    for step in Step::PARTITIONS {
        let i = step.index();
        if record.done[i] {
            continue;
        }
        record.begun = true;
        journal.save(&record).map_err(computer)?;
        let same = partition(reader, &layout.partitions[i], &mut *images[i], setup.chunk, true, &mut |d, t| {
            progress(step.name(), d, t)
        })?;
        if !same {
            return Err(Stop::ReadBack(step));
        }
        record.done[i] = true;
        journal.save(&record).map_err(computer)?;
    }

    record.table_begun = true;
    journal.save(&record).map_err(computer)?;
    reader.write_table(layout).map_err(table_stop)?;
    let after = reader.identify()?;
    if after.first_sector != with_fields(&backup.first_sector, &target) {
        return Err(Stop::ReadBack(Step::Table));
    }
    same_reader(reader, backup)?;
    record.finished = true;
    record.again = false;
    journal.save(&record).map_err(computer)
}

fn table_stop(e: Error) -> Stop {
    match e.kind {
        ErrorKind::ReadBack => Stop::ReadBack(Step::Table),
        _ => Stop::Reader(e),
    }
}

/// Puts the backed up storage back: everything after the protected area, then
/// the table. Run again after a cut, it starts over.
pub fn restore(
    reader: &mut dyn Reader,
    journal: &mut dyn Journal,
    store: &mut dyn BackupStore,
    backup: &VerifiedBackup,
    chunk: u32,
    progress: &mut Progress,
) -> Result<(), Stop> {
    let m = &backup.manifest;
    let id = same_reader(reader, backup)?;
    reader.unlock_restore(Sha256::digest(id.first_sector).into())?;
    // From the first write on, the storage is neither the maker's nor the installation's: kept,
    // so that a run after a cut knows it. A record that can't be read is replaced unread.
    journal
        .save(&Record {
            format: 1,
            backup: m.sha256.clone(),
            restoring: true,
            ..Record::default()
        })
        .map_err(computer)?;
    let total = (m.disk_sectors - m.floor) * SECTOR;
    for (at, n) in chunks(m.floor, m.disk_sectors, chunk) {
        let mut b = vec![0; n as usize * SECTOR as usize];
        store.read_at(at * SECTOR, &mut b).map_err(computer)?;
        reader.write(at, &b)?;
        reader.flush()?;
        if reader.hash(at, n as u64)?[..] != Sha256::digest(&b)[..] {
            return Err(Stop::RestoreReadBack(at));
        }
        progress("restore", (at + n as u64 - m.floor) * SECTOR, total);
    }
    reader.restore_table(&fields_of(&backup.first_sector)).map_err(table_stop)?;
    if same_reader(reader, backup)?.first_sector != backup.first_sector {
        return Err(Stop::ReadBack(Step::Table));
    }
    journal.clear().map_err(computer)
}
