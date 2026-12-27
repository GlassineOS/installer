// SPDX-License-Identifier: GPL-2.0-or-later
//! The rules, over one disk. Every check is made here, whatever the computer
//! checked before: a request that breaks one changes nothing.

use crate::disk::Disk;
use crate::layout::{Layout, TableFields, fields_of, with_fields};
use crate::proto::{self, Error, ErrorKind, Identity, MAX_DATA, Request};
use crate::{FLOOR, SECTOR};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::ops::Range;
use std::path::PathBuf;

/// How much is read at once for a hash.
const HASH_STEP: u64 = 1 << 20;

#[derive(Clone, PartialEq, Eq)]
enum Purpose {
    Install(Layout),
    Restore,
}

struct Unlocked {
    purpose: Purpose,
    /// SHA-256 of the first sector as it was last seen
    first_sector: [u8; 32],
}

pub struct Server<D> {
    disk: D,
    floor: u64,
    unlocked: Option<Unlocked>,
    /// the file `Facts` passes on
    facts: Option<PathBuf>,
}

fn sha(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}

impl<D: Disk> Server<D> {
    pub fn new(disk: D) -> Server<D> {
        Server::with_floor(disk, FLOOR)
    }

    /// With another floor, for tests on small disks. The program uses [`FLOOR`].
    pub fn with_floor(disk: D, floor: u64) -> Server<D> {
        Server {
            disk,
            // the first sector is never data
            floor: floor.max(1),
            unlocked: None,
            facts: None,
        }
    }

    /// The file the `Facts` request passes on, read again at every request.
    pub fn with_facts(mut self, file: Option<PathBuf>) -> Server<D> {
        self.facts = file;
        self
    }

    pub fn disk(&self) -> &D {
        &self.disk
    }

    /// For tests that change a simulated disk under a running writer.
    pub fn disk_mut(&mut self) -> &mut D {
        &mut self.disk
    }

    pub fn into_disk(self) -> D {
        self.disk
    }

    /// Answers requests until the computer says quit or closes the stream.
    pub fn serve(&mut self, input: &mut impl Read, output: &mut impl Write) -> Result<(), Error> {
        while self.serve_one(input, output)? {}
        Ok(())
    }

    /// Answers one request; `false` when there are no more.
    pub fn serve_one(&mut self, input: &mut impl Read, output: &mut impl Write) -> Result<bool, Error> {
        let lost = |e: std::io::Error| Error::protocol(format!("the reply couldn't be sent: {e}"));
        let (op, body) = match proto::receive(input) {
            Ok(Some(m)) => m,
            Ok(None) => return Ok(false),
            Err(e) => {
                let _ = proto::send(output, e.kind as u8, e.message.as_bytes());
                return Err(e);
            }
        };
        let request = Request::decode(op, &body);
        let quit = request == Ok(Request::Quit);
        match request.and_then(|r| self.handle(r)) {
            Ok(body) => proto::send(output, proto::OK, &body).map_err(lost)?,
            Err(e) => proto::send(output, e.kind as u8, e.message.as_bytes()).map_err(lost)?,
        }
        Ok(!quit)
    }

    fn handle(&mut self, request: Request) -> Result<Vec<u8>, Error> {
        match request {
            Request::Identify => {
                let id = self.identify()?;
                let mut b = vec![];
                b.extend(id.sectors.to_le_bytes());
                b.extend(id.sector_size.to_le_bytes());
                b.extend(id.first_sector);
                Ok(b)
            }
            Request::Read { sector, count } => {
                let size = self.disk.sector_size() as u64;
                let len = count as u64 * size;
                if len == 0 || len > MAX_DATA as u64 {
                    return Err(Error::refused(format!("a read of {len} bytes: it must be 1 to {MAX_DATA}")));
                }
                self.range(sector, count as u64)?;
                let mut b = vec![0; len as usize];
                self.read(sector * size, &mut b)?;
                Ok(b)
            }
            Request::Hash { sector, count } => {
                let range = self.range(sector, count)?;
                let size = self.disk.sector_size() as u64;
                let (mut at, end) = (range.start * size, range.end * size);
                let mut h = Sha256::new();
                let mut b = vec![0; HASH_STEP.min(end - at) as usize];
                while at < end {
                    let n = (end - at).min(HASH_STEP) as usize;
                    self.read(at, &mut b[..n])?;
                    h.update(&b[..n]);
                    at += n as u64;
                }
                Ok(h.finalize().to_vec())
            }
            Request::Unlock { first_sector, layout } => {
                layout.validate(self.floor, self.sectors()).map_err(Error::refused)?;
                self.unlock(first_sector, Purpose::Install(layout))
            }
            Request::UnlockRestore { first_sector } => self.unlock(first_sector, Purpose::Restore),
            Request::Write { sector, data } => {
                self.write(sector, &data)?;
                Ok(vec![])
            }
            Request::Flush => {
                self.disk.flush().map_err(Error::failed)?;
                Ok(vec![])
            }
            Request::WriteTable { layout } => {
                match &self.unlocked {
                    Some(Unlocked {
                        purpose: Purpose::Install(l), ..
                    }) if *l == layout => {}
                    Some(_) => return Err(Error::refused("the table isn't the one of the unlocked layout")),
                    None => return Err(Error::refused("the storage is locked")),
                }
                self.table(&layout.table_fields())?;
                Ok(vec![])
            }
            Request::RestoreTable { fields } => {
                match &self.unlocked {
                    Some(Unlocked { purpose: Purpose::Restore, .. }) => {}
                    _ => return Err(Error::refused("the storage isn't unlocked for a restore")),
                }
                // the type byte of each of the four entries
                if (0..4).all(|i| fields[4 + i * 16 + 4] == 0) {
                    return Err(Error::refused("the table to put back has no partitions"));
                }
                self.table(&fields)?;
                Ok(vec![])
            }
            Request::Quit => Ok(vec![]),
            Request::Facts => self.facts(),
        }
    }

    fn facts(&self) -> Result<Vec<u8>, Error> {
        let file = self.facts.as_ref().ok_or_else(|| Error::refused("the writer was started without facts"))?;
        let mut b = vec![];
        std::fs::File::open(file)
            .and_then(|f| f.take(proto::MAX_FACTS as u64 + 1).read_to_end(&mut b))
            .map_err(|e| Error::failed(format!("the facts can't be read: {e}")))?;
        if b.len() > proto::MAX_FACTS {
            return Err(Error::failed("the facts are too long"));
        }
        Ok(b)
    }

    fn sectors(&self) -> u64 {
        self.disk.size() / self.disk.sector_size() as u64
    }

    /// `count` sectors from `sector`, if the storage has them.
    fn range(&self, sector: u64, count: u64) -> Result<Range<u64>, Error> {
        match sector.checked_add(count) {
            Some(end) if count > 0 && end <= self.sectors() => Ok(sector..end),
            _ => Err(Error::refused("that range isn't on the storage")),
        }
    }

    fn read(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), Error> {
        self.disk.read(offset, buf).map_err(Error::failed)
    }

    fn first_sector(&mut self) -> Result<[u8; 512], Error> {
        let mut s = [0; 512];
        self.read(0, &mut s)?;
        Ok(s)
    }

    fn identify(&mut self) -> Result<Identity, Error> {
        Ok(Identity {
            sectors: self.sectors(),
            sector_size: self.disk.sector_size(),
            first_sector: self.first_sector()?,
        })
    }

    fn unlock(&mut self, first_sector: [u8; 32], purpose: Purpose) -> Result<Vec<u8>, Error> {
        if self.disk.sector_size() as u64 != SECTOR {
            return Err(Error::refused("the storage doesn't have 512-byte sectors"));
        }
        // Asking again for the same is harmless; for something else is not.
        if self.unlocked.as_ref().is_some_and(|u| u.purpose != purpose) {
            return Err(Error::refused("the storage is already unlocked for something else; start the writer again"));
        }
        let now = self.first_sector()?;
        if now[510..] != [0x55, 0xaa] {
            return Err(Error::refused("the first sector has no partition table"));
        }
        if sha(&now) != first_sector {
            return Err(Error::refused("the first sector isn't the one the unlock names"));
        }
        self.disk.allow_writes().map_err(Error::failed)?;
        self.unlocked = Some(Unlocked { purpose, first_sector });
        Ok(vec![])
    }

    fn write(&mut self, sector: u64, data: &[u8]) -> Result<(), Error> {
        let Some(u) = &self.unlocked else {
            return Err(Error::refused("the storage is locked"));
        };
        if data.is_empty() || data.len() > MAX_DATA || !(data.len() as u64).is_multiple_of(SECTOR) {
            return Err(Error::refused("a write must be a whole number of sectors"));
        }
        let range = self.range(sector, data.len() as u64 / SECTOR)?;
        if range.start < self.floor {
            return Err(Error::refused("a write into the protected area"));
        }
        let inside = match &u.purpose {
            Purpose::Install(l) => l.partitions.iter().any(|p| range.start >= p.start && range.end <= p.start + p.sectors),
            // everything from the floor to the end
            Purpose::Restore => true,
        };
        if !inside {
            return Err(Error::refused("a write outside the partitions"));
        }
        self.disk.write(range.start * SECTOR, data).map_err(Error::failed)
    }

    /// The one write of the first sector: only the table fields change.
    fn table(&mut self, fields: &TableFields) -> Result<(), Error> {
        let expected = self.unlocked.as_ref().ok_or_else(|| Error::refused("the storage is locked"))?.first_sector;
        let old = self.first_sector()?;
        if sha(&old) != expected {
            return Err(Error::refused("the first sector changed since the unlock"));
        }
        if old[510..] != [0x55, 0xaa] {
            return Err(Error::refused("the first sector has no partition table"));
        }
        let new = with_fields(&old, fields);
        // What the rule promises, checked on the bytes that go out.
        if with_fields(&new, &fields_of(&old)) != old {
            return Err(Error::refused("more than the table would change"));
        }
        self.disk.write(0, &new).map_err(Error::failed)?;
        self.disk.flush().map_err(Error::failed)?;
        let back = self.first_sector()?;
        if back != new {
            return Err(Error {
                kind: ErrorKind::ReadBack,
                message: "the first sector reads back otherwise than written".into(),
            });
        }
        if let Some(u) = &mut self.unlocked {
            u.first_sector = sha(&new);
        }
        Ok(())
    }
}
