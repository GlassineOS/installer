// SPDX-License-Identifier: GPL-2.0-or-later
//! A partition layout of the older kind (MBR), and the bytes of the first
//! sector it becomes.

use std::ops::Range;

/// The disk's number in the first sector.
pub const SIGNATURE: Range<usize> = 440..444;
/// The four partition entries.
pub const ENTRIES: Range<usize> = 446..510;
/// The disk's number and the entries, as one value.
pub type TableFields = [u8; 68];

/// A main partition, in sectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Partition {
    pub kind: u8,
    pub start: u64,
    pub sectors: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub signature: u32,
    pub partitions: Vec<Partition>,
}

impl Layout {
    /// Refuses a layout the writer won't take: nothing may start below
    /// `floor` or end past the disk.
    pub fn validate(&self, floor: u64, disk_sectors: u64) -> Result<(), String> {
        if self.signature == 0 {
            return Err("the layout has no disk number".into());
        }
        if self.partitions.is_empty() || self.partitions.len() > 4 {
            return Err(format!("the layout has {} partitions; it must have 1 to 4", self.partitions.len()));
        }
        let mut free = floor.max(1);
        for (i, p) in self.partitions.iter().enumerate() {
            let n = i + 1;
            // 0 is an unused entry; the others are extended partitions.
            if matches!(p.kind, 0 | 0x05 | 0x0f | 0x85) {
                return Err(format!("partition {n} has type {:#04x}, which isn't a plain partition", p.kind));
            }
            if p.start < floor {
                return Err(format!("partition {n} starts in the protected area"));
            }
            if p.start < free {
                return Err(format!("partition {n} overlaps the one before it, or is out of order"));
            }
            if p.sectors == 0 {
                return Err(format!("partition {n} is empty"));
            }
            if p.start > u32::MAX as u64 || p.sectors > u32::MAX as u64 {
                return Err(format!("partition {n} doesn't fit the table's 32-bit numbers"));
            }
            free = p.start.checked_add(p.sectors).ok_or_else(|| format!("partition {n} is too large"))?;
            if free > disk_sectors {
                return Err(format!("partition {n} ends past the end of the storage"));
            }
        }
        Ok(())
    }

    /// The disk's number and the four entries (of a valid layout).
    pub fn table_fields(&self) -> TableFields {
        let mut f = [0u8; 68];
        f[..4].copy_from_slice(&self.signature.to_le_bytes());
        for (e, p) in f[4..].as_chunks_mut::<16>().0.iter_mut().zip(&self.partitions) {
            // Not bootable; the old cylinder numbers say "use the sector numbers".
            e[1..4].copy_from_slice(&[0xfe, 0xff, 0xff]);
            e[4] = p.kind;
            e[5..8].copy_from_slice(&[0xfe, 0xff, 0xff]);
            e[8..12].copy_from_slice(&(p.start as u32).to_le_bytes());
            e[12..16].copy_from_slice(&(p.sectors as u32).to_le_bytes());
        }
        f
    }
}

/// The table fields of a first sector.
pub fn fields_of(sector: &[u8; 512]) -> TableFields {
    let mut f = [0u8; 68];
    f[..4].copy_from_slice(&sector[SIGNATURE]);
    f[4..].copy_from_slice(&sector[ENTRIES]);
    f
}

/// `sector` with the table fields replaced, every other byte as it was.
pub fn with_fields(sector: &[u8; 512], fields: &TableFields) -> [u8; 512] {
    let mut s = *sector;
    s[SIGNATURE].copy_from_slice(&fields[..4]);
    s[ENTRIES].copy_from_slice(&fields[4..]);
    s
}
