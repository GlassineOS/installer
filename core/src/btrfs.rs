// SPDX-License-Identifier: GPL-2.0-or-later
//! A read-only reader of a btrfs file system on one partition, for telling
//! which operating system an image-based layout holds: the superblock, the
//! chunk map, the root tree (the default subvolume, the subvolumes' roots),
//! directories (by name hash and by index), inodes and file extents (inline
//! and regular, plain, zlib and zstd). Subvolumes are entered where a
//! directory entry names one.
//!
//! Nothing is mounted and nothing is written; every read goes through the
//! partition's [`ReadAt`] and is bounded: a tree is visited node by node
//! with a cap on nodes, depth and result size, so a damaged file system
//! ends the read with an error and never loops or allocates without end.
//! One device only; striped profiles (RAID0/10/5/6) aren't read.

use crate::table::{ReadAt, le16, le32, le64, read_vec};

const SB_AT: u64 = 0x10000;
const HEADER: usize = 101;
const KEY: usize = 17;

const INODE_ITEM: u8 = 1;
const DIR_ITEM: u8 = 84;
const DIR_INDEX: u8 = 96;
const EXTENT_DATA: u8 = 108;
const ROOT_ITEM: u8 = 132;
const CHUNK_ITEM: u8 = 228;

const FS_TREE: u64 = 5;
const ROOT_TREE_DIR: u64 = 6;
const FIRST_DIR: u64 = 256;

/// The most nodes one query may visit, the deepest tree, the largest file
/// a read returns and the most directory entries a listing returns.
const MAX_NODES: usize = 4096;
const MAX_LEVEL: u8 = 8;
pub const MAX_FILE: usize = 256 << 10;
const MAX_ENTRIES: usize = 4096;
const MAX_LINKS: u32 = 8;

type Key = (u64, u8, u64);

fn key_at(b: &[u8], o: usize) -> Key {
    (le64(b, o), b[o + 8], le64(b, o + 9))
}

/// btrfs's name hash: CRC-32C, seeded with `!1`, without the final inversion.
pub fn name_hash(name: &[u8]) -> u32 {
    let mut c = 0xffff_fffeu32;
    for &b in name {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0x82f6_3b78 } else { c >> 1 };
        }
    }
    c
}

#[derive(Debug, Clone, Copy)]
struct Chunk {
    logical: u64,
    len: u64,
    physical: u64,
}

/// A subvolume: where its tree starts and its root directory's inode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Subvol {
    pub id: u64,
    root: u64,
    dir: u64,
}

/// One entry of a directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    /// A directory (a subvolume counts as one).
    pub is_dir: bool,
    /// The subvolume it is, where it is one.
    pub subvol: Option<u64>,
}

pub struct Btrfs<'a> {
    r: &'a mut dyn ReadAt,
    nodesize: usize,
    chunks: Vec<Chunk>,
    root_tree: u64,
    pub label: Option<String>,
    pub uuid: String,
}

fn add_chunk(chunks: &mut Vec<Chunk>, logical: u64, item: &[u8]) -> Result<(), String> {
    if item.len() < 48 + 32 {
        return Err("a chunk item is cut short".into());
    }
    let (len, ty, stripes) = (le64(item, 0), le64(item, 24), le16(item, 44));
    // RAID0, RAID10, RAID5, RAID6: the data isn't in one place.
    if ty & (0x8 | 0x40 | 0x80 | 0x100) != 0 {
        return Err("a striped btrfs profile isn't read".into());
    }
    if stripes == 0 {
        return Err("a chunk has no stripe".into());
    }
    let physical = le64(item, 48 + 8);
    if !chunks.iter().any(|c| c.logical == logical) {
        chunks.push(Chunk { logical, len, physical });
    }
    Ok(())
}

pub fn uuid_text(b: &[u8]) -> String {
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

impl<'a> Btrfs<'a> {
    pub fn open(r: &'a mut dyn ReadAt) -> Result<Self, String> {
        let sb = read_vec(r, SB_AT, 4096)?;
        if &sb[0x40..0x48] != b"_BHRfS_M" {
            return Err("not a btrfs file system".into());
        }
        let nodesize = le32(&sb, 148) as usize;
        if !nodesize.is_power_of_two() || !(4096..=65536).contains(&nodesize) {
            return Err(format!("btrfs node size {nodesize} isn't one btrfs uses"));
        }
        let (root_tree, chunk_root) = (le64(&sb, 80), le64(&sb, 88));
        let sys = le32(&sb, 160) as usize;
        if sys > 2048 {
            return Err("the system chunk array is too long".into());
        }
        let mut chunks = Vec::new();
        let (mut o, arr) = (0usize, &sb[0x32b..0x32b + sys]);
        while o + KEY + 48 <= arr.len() {
            let k = key_at(arr, o);
            let stripes = le16(arr, o + KEY + 44) as usize;
            let end = o + KEY + 48 + stripes * 32;
            if k.1 != CHUNK_ITEM || end > arr.len() {
                return Err("the system chunk array is damaged".into());
            }
            add_chunk(&mut chunks, k.2, &arr[o + KEY..end])?;
            o = end;
        }
        let label_raw = &sb[299..299 + 256];
        let label = String::from_utf8_lossy(&label_raw[..label_raw.iter().position(|b| *b == 0).unwrap_or(256)]).to_string();
        let mut fs = Btrfs {
            r,
            nodesize,
            chunks,
            root_tree,
            label: Some(label).filter(|l| !l.is_empty()),
            uuid: uuid_text(&sb[0x20..0x30]),
        };
        // The rest of the chunk map: the chunk tree.
        for (k, v) in fs.items(chunk_root, (256, CHUNK_ITEM, 0), (256, CHUNK_ITEM, u64::MAX))? {
            add_chunk(&mut fs.chunks, k.2, &v)?;
        }
        Ok(fs)
    }

    fn physical(&self, logical: u64, len: usize) -> Result<u64, String> {
        self.chunks
            .iter()
            .find(|c| logical >= c.logical && logical + len as u64 <= c.logical + c.len)
            .map(|c| c.physical + (logical - c.logical))
            .ok_or_else(|| format!("btrfs address {logical} isn't in any chunk"))
    }

    fn read_logical(&mut self, logical: u64, len: usize) -> Result<Vec<u8>, String> {
        let at = self.physical(logical, len)?;
        read_vec(self.r, at, len)
    }

    /// The items with keys from `lo` to `hi` (inclusive) of the tree rooted
    /// at `root`, in key order.
    fn items(&mut self, root: u64, lo: Key, hi: Key) -> Result<Vec<(Key, Vec<u8>)>, String> {
        let mut out = Vec::new();
        let mut budget = MAX_NODES;
        self.walk(root, lo, hi, MAX_LEVEL + 1, &mut budget, &mut out)?;
        Ok(out)
    }

    fn walk(&mut self, at: u64, lo: Key, hi: Key, depth: u8, budget: &mut usize, out: &mut Vec<(Key, Vec<u8>)>) -> Result<(), String> {
        if depth == 0 || *budget == 0 {
            return Err("the btrfs tree is too deep or too large".into());
        }
        *budget -= 1;
        let n = self.read_logical(at, self.nodesize)?;
        if le64(&n, 48) != at {
            return Err("a btrfs node isn't where it says".into());
        }
        let (count, level) = (le32(&n, 96) as usize, n[100]);
        if level > MAX_LEVEL {
            return Err("a btrfs node's level is wrong".into());
        }
        if level == 0 {
            if HEADER + count * 25 > n.len() {
                return Err("a btrfs leaf is damaged".into());
            }
            for i in 0..count {
                let h = HEADER + i * 25;
                let k = key_at(&n, h);
                if k < lo || k > hi {
                    continue;
                }
                let (off, size) = (le32(&n, h + 17) as usize, le32(&n, h + 21) as usize);
                let data = n.get(HEADER + off..HEADER + off + size).ok_or("a btrfs item is outside its leaf")?;
                if out.len() >= MAX_ENTRIES * 4 {
                    return Err("a btrfs query returned too many items".into());
                }
                out.push((k, data.to_vec()));
            }
            return Ok(());
        }
        if HEADER + count * 33 > n.len() {
            return Err("a btrfs node is damaged".into());
        }
        for i in 0..count {
            let h = HEADER + i * 33;
            let k = key_at(&n, h);
            let next = (i + 1 < count).then(|| key_at(&n, HEADER + (i + 1) * 33));
            if k > hi || next.is_some_and(|nk| nk <= lo) {
                continue;
            }
            self.walk(le64(&n, h + KEY), lo, hi, depth - 1, budget, out)?;
        }
        Ok(())
    }

    /// The subvolume with this id, from the root tree.
    pub fn subvol(&mut self, id: u64) -> Result<Option<Subvol>, String> {
        let rt = self.root_tree;
        let found = self.items(rt, (id, ROOT_ITEM, 0), (id, ROOT_ITEM, u64::MAX))?;
        Ok(found.last().filter(|(_, v)| v.len() >= 184).map(|(_, v)| Subvol {
            id,
            root: le64(v, 176),
            dir: match le64(v, 168) {
                0 => FIRST_DIR,
                d => d,
            },
        }))
    }

    /// The top-level subvolume (id 5).
    pub fn top(&mut self) -> Result<Option<Subvol>, String> {
        self.subvol(FS_TREE)
    }

    /// The default subvolume: what a mount without `subvol=` shows.
    pub fn default_subvol(&mut self) -> Result<Option<Subvol>, String> {
        let rt = self.root_tree;
        let h = name_hash(b"default") as u64;
        let found = self.items(rt, (ROOT_TREE_DIR, DIR_ITEM, h), (ROOT_TREE_DIR, DIR_ITEM, h))?;
        for (_, v) in found {
            for e in dir_entries(&v) {
                if e.name == b"default" && e.loc.1 == ROOT_ITEM {
                    return self.subvol(e.loc.0);
                }
            }
        }
        self.top()
    }

    fn lookup(&mut self, sv: &Subvol, dir: u64, name: &str) -> Result<Option<(Subvol, Loc)>, String> {
        let h = name_hash(name.as_bytes()) as u64;
        let found = self.items(sv.root, (dir, DIR_ITEM, h), (dir, DIR_ITEM, h))?;
        for (_, v) in found {
            for e in dir_entries(&v) {
                if e.name == name.as_bytes() {
                    return Ok(Some(match e.loc.1 {
                        ROOT_ITEM => match self.subvol(e.loc.0)? {
                            Some(s) => (s, Loc { inode: s.dir }),
                            None => return Ok(None),
                        },
                        _ => (*sv, Loc { inode: e.loc.0 }),
                    }));
                }
            }
        }
        Ok(None)
    }

    /// The file or directory at `path` (no leading slash; `.`, `..` and
    /// empty parts aren't accepted), entering subvolumes on the way.
    fn resolve(&mut self, sv: &Subvol, path: &str) -> Result<Option<(Subvol, Loc)>, String> {
        let mut cur = (*sv, Loc { inode: sv.dir });
        for part in path.split('/').filter(|p| !p.is_empty()) {
            let Some(next) = self.lookup(&cur.0, cur.1.inode, part)? else {
                return Ok(None);
            };
            cur = next;
        }
        Ok(Some(cur))
    }

    /// The entries of the directory at `path`.
    pub fn list_dir(&mut self, sv: &Subvol, path: &str) -> Result<Vec<DirEntry>, String> {
        let Some((s, l)) = self.resolve(sv, path)? else { return Ok(vec![]) };
        let found = self.items(s.root, (l.inode, DIR_INDEX, 0), (l.inode, DIR_INDEX, u64::MAX))?;
        let mut out = Vec::new();
        for (_, v) in found {
            for e in dir_entries(&v) {
                out.push(DirEntry {
                    name: String::from_utf8_lossy(&e.name).to_string(),
                    is_dir: e.loc.1 == ROOT_ITEM || e.ty == 2,
                    subvol: (e.loc.1 == ROOT_ITEM).then_some(e.loc.0),
                });
                if out.len() >= MAX_ENTRIES {
                    return Ok(out);
                }
            }
        }
        Ok(out)
    }

    /// The first `MAX_FILE` bytes of the regular file at `path`, following
    /// symbolic links (the link's target is looked up in the same
    /// subvolume's root); `None` where it isn't there.
    pub fn read_file(&mut self, sv: &Subvol, path: &str) -> Result<Option<Vec<u8>>, String> {
        let mut path = path.to_string();
        for _ in 0..MAX_LINKS {
            let Some((s, l)) = self.resolve(sv, &path)? else { return Ok(None) };
            let ino = self.items(s.root, (l.inode, INODE_ITEM, 0), (l.inode, INODE_ITEM, 0))?;
            let Some((_, i)) = ino.first() else { return Ok(None) };
            if i.len() < 56 {
                return Err("an inode is cut short".into());
            }
            let (size, mode) = (le64(i, 16), le32(i, 52) & 0o170000);
            let data = self.file_data(&s, l.inode, size)?;
            match mode {
                0o100000 => return Ok(Some(data)),
                0o120000 => {
                    let target = String::from_utf8_lossy(&data).to_string();
                    let base: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
                    let mut parts: Vec<String> = if target.starts_with('/') {
                        vec![]
                    } else {
                        base[..base.len().saturating_sub(1)].iter().map(|s| s.to_string()).collect()
                    };
                    for t in target.split('/').filter(|p| !p.is_empty() && *p != ".") {
                        if t == ".." {
                            parts.pop();
                        } else {
                            parts.push(t.into());
                        }
                    }
                    path = parts.join("/");
                }
                _ => return Ok(None),
            }
        }
        Err("too many symbolic links".into())
    }

    fn file_data(&mut self, sv: &Subvol, inode: u64, size: u64) -> Result<Vec<u8>, String> {
        let want = (size as usize).min(MAX_FILE);
        let exts = self.items(sv.root, (inode, EXTENT_DATA, 0), (inode, EXTENT_DATA, u64::MAX))?;
        let mut out = vec![0u8; want];
        for (k, v) in exts {
            let pos = k.2 as usize;
            if pos >= want {
                break;
            }
            if v.len() < 21 {
                return Err("a file extent is cut short".into());
            }
            let (ram, comp, ty) = (le64(&v, 8) as usize, v[16], v[20]);
            let bytes = match ty {
                0 => decompress(comp, &v[21..], ram)?,
                1 => {
                    if v.len() < 53 {
                        return Err("a file extent is cut short".into());
                    }
                    let (disk, disk_len, off, num) = (le64(&v, 21), le64(&v, 29) as usize, le64(&v, 37) as usize, le64(&v, 45) as usize);
                    if disk == 0 {
                        continue; // a hole
                    }
                    if disk_len > (4 << 20) || num > (4 << 20) || off > (4 << 20) {
                        return Err("a file extent is too large to read".into());
                    }
                    let raw = self.read_logical(disk, disk_len)?;
                    let whole = if comp == 0 { raw } else { decompress(comp, &raw, off + num)? };
                    whole.get(off..(off + num).min(whole.len())).unwrap_or_default().to_vec()
                }
                _ => continue,
            };
            let n = bytes.len().min(want - pos);
            out[pos..pos + n].copy_from_slice(&bytes[..n]);
        }
        Ok(out)
    }
}

fn decompress(kind: u8, data: &[u8], ram: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let cap = ram.clamp(1, 8 << 20);
    match kind {
        0 => Ok(data.to_vec()),
        1 => miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(data, cap).map_err(|e| format!("zlib: {e:?}")),
        3 => {
            let mut d = ruzstd::decoding::StreamingDecoder::new(data).map_err(|e| format!("zstd: {e}"))?;
            let mut out = Vec::new();
            (&mut d).take(cap as u64).read_to_end(&mut out).map_err(|e| format!("zstd: {e}"))?;
            Ok(out)
        }
        k => Err(format!("btrfs compression {k} (LZO) isn't read")),
    }
}

#[derive(Debug, Clone, Copy)]
struct Loc {
    inode: u64,
}

struct RawEntry {
    loc: Key,
    ty: u8,
    name: Vec<u8>,
}

fn dir_entries(v: &[u8]) -> Vec<RawEntry> {
    let mut out = Vec::new();
    let mut o = 0;
    while o + 30 <= v.len() {
        let (data, name) = (le16(v, o + 25) as usize, le16(v, o + 27) as usize);
        let end = o + 30 + name + data;
        if end > v.len() {
            break;
        }
        out.push(RawEntry {
            loc: key_at(v, o),
            ty: v[o + 29],
            name: v[o + 30..o + 30 + name].to_vec(),
        });
        o = end;
    }
    out
}
