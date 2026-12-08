// SPDX-License-Identifier: GPL-2.0-or-later
//! A read-only reader of a FAT16 or FAT32 volume (an EFI system partition),
//! for what the systems on a disk keep there: boot loader entries, the names
//! of the directories below `EFI`, the GRUB configuration. Long names are
//! read; names compare without regard to case. Every read is bounded.

use crate::table::{ReadAt, le16, le32, read_vec, utf16le};

const MAX_FAT: u64 = 16 << 20;
const MAX_DIR: usize = 1 << 20;
pub const MAX_FILE: usize = 256 << 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ent {
    pub name: String,
    pub dir: bool,
    cluster: u32,
    size: u32,
}

pub struct Fat<'a> {
    r: &'a mut dyn ReadAt,
    fat: Vec<u8>,
    bits: u32,
    data: u64,
    cluster: u64,
    /// FAT32's root directory cluster; 0 for FAT16's fixed root.
    root: u32,
    root16: (u64, u64),
}

impl<'a> Fat<'a> {
    pub fn open(r: &'a mut dyn ReadAt) -> Result<Self, String> {
        let b = read_vec(r, 0, 512)?;
        if b[510] != 0x55 || b[511] != 0xaa || !matches!(b[0], 0xeb | 0xe9) {
            return Err("not a FAT volume".into());
        }
        let bps = le16(&b, 11) as u64;
        let spc = b[13] as u64;
        let reserved = le16(&b, 14) as u64;
        let nfats = b[16] as u64;
        let root_entries = le16(&b, 17) as u64;
        let total = match le16(&b, 19) as u64 {
            0 => le32(&b, 32) as u64,
            n => n,
        };
        let fatsz = match le16(&b, 22) as u64 {
            0 => le32(&b, 36) as u64,
            n => n,
        };
        if !bps.is_power_of_two() || !(512..=4096).contains(&bps) || !spc.is_power_of_two() || nfats == 0 || reserved == 0 || fatsz == 0 {
            return Err("not a FAT volume".into());
        }
        let root_sectors = (root_entries * 32).div_ceil(bps);
        let meta = reserved + nfats * fatsz + root_sectors;
        if total <= meta {
            return Err("not a FAT volume".into());
        }
        let clusters = (total - meta) / spc;
        let bits = if clusters < 4085 {
            12
        } else if clusters < 65525 {
            16
        } else {
            32
        };
        if bits == 12 {
            return Err("FAT12 isn't read".into());
        }
        if fatsz * bps > MAX_FAT {
            return Err("the FAT is too large to read".into());
        }
        let fat = read_vec(r, reserved * bps, (fatsz * bps) as usize)?;
        Ok(Fat {
            r,
            fat,
            bits,
            data: (reserved + nfats * fatsz + root_sectors) * bps,
            cluster: bps * spc,
            root: if bits == 32 { le32(&b, 44) } else { 0 },
            root16: ((reserved + nfats * fatsz) * bps, root_entries * 32),
        })
    }

    fn next(&self, c: u32) -> u32 {
        if self.bits == 32 {
            let o = c as usize * 4;
            self.fat.get(o..o + 4).map_or(0, |_| le32(&self.fat, o) & 0x0fff_ffff)
        } else {
            let o = c as usize * 2;
            self.fat.get(o..o + 2).map_or(0, |_| le16(&self.fat, o) as u32)
        }
    }

    fn end(&self, c: u32) -> bool {
        if self.bits == 32 { c >= 0x0fff_fff8 } else { c >= 0xfff8 }
    }

    fn chain(&mut self, mut c: u32, max: usize) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        let mut n = 0;
        while c >= 2 && !self.end(c) && out.len() < max {
            n += 1;
            if n > 1 << 20 {
                return Err("a cluster chain doesn't end".into());
            }
            let at = self.data + (c as u64 - 2) * self.cluster;
            out.extend(read_vec(self.r, at, self.cluster as usize)?);
            c = self.next(c);
        }
        out.truncate(max);
        Ok(out)
    }

    fn dir(&mut self, cluster: u32) -> Result<Vec<Ent>, String> {
        let raw = if cluster == 0 && self.root == 0 {
            let (at, len) = self.root16;
            read_vec(self.r, at, len as usize)?
        } else {
            let c = if cluster == 0 { self.root } else { cluster };
            self.chain(c, MAX_DIR)?
        };
        let mut out = Vec::new();
        let mut lfn: Vec<(u8, Vec<u16>)> = Vec::new();
        for e in raw.as_chunks::<32>().0 {
            if e[0] == 0 {
                break;
            }
            if e[0] == 0xe5 {
                lfn.clear();
                continue;
            }
            let attr = e[11];
            if attr == 0x0f {
                let mut u = Vec::new();
                for r in [1..11, 14..26, 28..32] {
                    u.extend(utf16le(&e[r]));
                }
                lfn.push((e[0] & 0x3f, u));
                continue;
            }
            if attr & 0x08 != 0 {
                lfn.clear();
                continue; // the volume label
            }
            let name = if lfn.is_empty() {
                // The NT flags say the base and the extension are lower case.
                let case = |s: String, lower: bool| if lower { s.to_ascii_lowercase() } else { s };
                let base = case(String::from_utf8_lossy(&e[0..8]).trim_end().to_string(), e[12] & 0x08 != 0);
                let ext = case(String::from_utf8_lossy(&e[8..11]).trim_end().to_string(), e[12] & 0x10 != 0);
                if ext.is_empty() { base } else { format!("{base}.{ext}") }
            } else {
                lfn.sort_by_key(|(n, _)| *n);
                let u: Vec<u16> = lfn
                    .iter()
                    .flat_map(|(_, u)| u.iter().copied())
                    .take_while(|c| *c != 0 && *c != 0xffff)
                    .collect();
                String::from_utf16_lossy(&u)
            };
            lfn.clear();
            if name == "." || name == ".." {
                continue;
            }
            out.push(Ent {
                name,
                dir: attr & 0x10 != 0,
                cluster: ((le16(e, 20) as u32) << 16) | le16(e, 26) as u32,
                size: le32(e, 28),
            });
        }
        Ok(out)
    }

    fn find(&mut self, path: &str) -> Result<Option<Ent>, String> {
        let mut cur = Ent {
            name: String::new(),
            dir: true,
            cluster: 0,
            size: 0,
        };
        for part in path.split('/').filter(|p| !p.is_empty()) {
            if !cur.dir {
                return Ok(None);
            }
            let es = self.dir(cur.cluster)?;
            match es.into_iter().find(|e| e.name.eq_ignore_ascii_case(part)) {
                Some(e) => cur = e,
                None => return Ok(None),
            }
        }
        Ok(Some(cur))
    }

    /// The entries of the directory at `path`; empty where it isn't there.
    pub fn list(&mut self, path: &str) -> Result<Vec<Ent>, String> {
        match self.find(path)? {
            Some(e) if e.dir => self.dir(e.cluster),
            _ => Ok(vec![]),
        }
    }

    /// The first `MAX_FILE` bytes of the file at `path`.
    pub fn read(&mut self, path: &str) -> Result<Option<Vec<u8>>, String> {
        match self.find(path)? {
            Some(e) if !e.dir => {
                let mut b = if e.cluster == 0 {
                    vec![]
                } else {
                    self.chain(e.cluster, (e.size as usize).min(MAX_FILE))?
                };
                b.truncate((e.size as usize).min(MAX_FILE));
                Ok(Some(b))
            }
            _ => Ok(None),
        }
    }
}
