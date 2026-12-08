// SPDX-License-Identifier: GPL-2.0-or-later
//! Which operating system a partition holds, from what can be read without
//! mounting: the `os-release` of a btrfs file system whose system lives in
//! a subvolume (the default one, or a conventional one: `@`, `root`,
//! openSUSE's snapshots, Arkane Linux's arkdep deployments, GlassineOS's
//! bases), and the boot entries an EFI system partition keeps (systemd-boot's
//! `loader/entries`, GRUB's configuration) with the file system and partition
//! IDs they name, which tie an entry to the partition it starts.
//!
//! Evidence only: nothing here is certain. A partition no evidence names stays
//! what its type and file system say; the plan states what it doesn't know.

use crate::btrfs::{Btrfs, Subvol};
use crate::fatread::Fat;
use crate::table::ReadAt;

/// The name an `os-release` gives: `PRETTY_NAME`, else `NAME`, else `ID`.
pub fn parse_os_release(text: &str) -> Option<String> {
    let get = |key: &str| {
        text.lines().find_map(|l| {
            let v = l.trim().strip_prefix(key)?.strip_prefix('=')?;
            let v = v.trim().trim_matches(|c| c == '"' || c == '\'').trim();
            (!v.is_empty()).then(|| v.to_string())
        })
    };
    get("PRETTY_NAME").or_else(|| get("NAME")).or_else(|| get("ID"))
}

/// A system found in a btrfs file system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtrfsOs {
    pub name: String,
    /// The layout it was found in: `arkdep`, `snapshot`, `bases`,
    /// `subvolume`, or `plain` (the default subvolume).
    pub layout: &'static str,
}

fn os_release(fs: &mut Btrfs, sv: &Subvol, prefix: &str) -> Option<String> {
    for f in ["etc/os-release", "usr/lib/os-release"] {
        let p = if prefix.is_empty() { f.to_string() } else { format!("{prefix}/{f}") };
        if let Ok(Some(b)) = fs.read_file(sv, &p)
            && let Some(n) = parse_os_release(&String::from_utf8_lossy(&b))
        {
            return Some(n);
        }
    }
    None
}

fn newest(fs: &mut Btrfs, sv: &Subvol, dir: &str) -> Vec<String> {
    let mut v: Vec<String> = fs
        .list_dir(sv, dir)
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.is_dir)
        .map(|e| e.name)
        .collect();
    // The highest names first (snapshot numbers and dated ids sort by size; ties by text).
    v.sort_by(|a, b| match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(x), Ok(y)) => y.cmp(&x),
        _ => b.cmp(a),
    });
    v.truncate(4);
    v
}

/// The operating system in a btrfs file system, if one can be read.
pub fn btrfs_os(r: &mut dyn ReadAt) -> Option<BtrfsOs> {
    let mut fs = Btrfs::open(r).ok()?;
    let default = fs.default_subvol().ok().flatten();
    let top = fs.top().ok().flatten();
    let mut subvols: Vec<Subvol> = Vec::new();
    for s in default.into_iter().chain(top) {
        if !subvols.iter().any(|x| x.id == s.id) {
            subvols.push(s);
        }
    }
    // Arkane Linux (arkdep) puts a deployment's system in `arkdep/deployments/<id>/rootfs`.
    let mut arkdep = false;
    for sv in &subvols {
        if !fs.list_dir(sv, "arkdep").unwrap_or_default().is_empty() {
            arkdep = true;
            for id in newest(&mut fs, sv, "arkdep/deployments") {
                if let Some(n) = os_release(&mut fs, sv, &format!("arkdep/deployments/{id}/rootfs")) {
                    let name = if n.to_ascii_lowercase().contains("arkane") {
                        n
                    } else {
                        format!("{n} (arkdep)")
                    };
                    return Some(BtrfsOs { name, layout: "arkdep" });
                }
            }
        }
    }
    if arkdep {
        return Some(BtrfsOs {
            name: "Arkane Linux".into(),
            layout: "arkdep",
        });
    }
    for sv in &subvols {
        if let Some(name) = os_release(&mut fs, sv, "") {
            return Some(BtrfsOs { name, layout: "plain" });
        }
    }
    for sv in &subvols {
        for p in ["@", "@root", "root", "rootfs", "os"] {
            if let Some(name) = os_release(&mut fs, sv, p) {
                return Some(BtrfsOs { name, layout: "subvolume" });
            }
        }
        for dir in ["@/.snapshots", ".snapshots"] {
            for id in newest(&mut fs, sv, dir) {
                if let Some(name) = os_release(&mut fs, sv, &format!("{dir}/{id}/snapshot")) {
                    return Some(BtrfsOs { name, layout: "snapshot" });
                }
            }
        }
        for id in newest(&mut fs, sv, "bases") {
            if let Some(name) = os_release(&mut fs, sv, &format!("bases/{id}")) {
                return Some(BtrfsOs { name, layout: "bases" });
            }
        }
    }
    None
}

/// A boot entry an EFI system partition holds, and the IDs it names
/// (lower case): the unique partition IDs and file system IDs its
/// command line or configuration mentions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootEvidence {
    pub title: String,
    pub ids: Vec<String>,
}

/// Every `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx` in `text`, lower case.
pub fn uuids(text: &str) -> Vec<String> {
    let b = text.as_bytes();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i + 36 <= b.len() {
        let w = &b[i..i + 36];
        let ok = w
            .iter()
            .enumerate()
            .all(|(k, c)| if matches!(k, 8 | 13 | 18 | 23) { *c == b'-' } else { c.is_ascii_hexdigit() });
        let edge = |j: usize| b.get(j).is_none_or(|c| !(c.is_ascii_hexdigit() || *c == b'-'));
        if ok && (i == 0 || edge(i - 1)) && edge(i + 36) {
            let u = text[i..i + 36].to_ascii_lowercase();
            if !out.contains(&u) {
                out.push(u);
            }
            i += 36;
        } else {
            i += 1;
        }
    }
    out
}

fn text_of(b: Option<Vec<u8>>) -> String {
    b.map(|b| String::from_utf8_lossy(&b).to_string()).unwrap_or_default()
}

/// The boot entries on an EFI system partition.
pub fn esp_evidence(r: &mut dyn ReadAt) -> Vec<BootEvidence> {
    let Ok(mut fat) = Fat::open(r) else { return vec![] };
    let mut out = Vec::new();
    for e in fat.list("loader/entries").unwrap_or_default() {
        if e.dir || !e.name.to_ascii_lowercase().ends_with(".conf") {
            continue;
        }
        let t = text_of(fat.read(&format!("loader/entries/{}", e.name)).ok().flatten());
        let title = t
            .lines()
            .find_map(|l| l.trim().strip_prefix("title").map(|v| v.trim().to_string()))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| e.name.trim_end_matches(".conf").to_string());
        out.push(BootEvidence { title, ids: uuids(&t) });
    }
    for d in fat.list("EFI").unwrap_or_default() {
        if !d.dir {
            continue;
        }
        let t = text_of(fat.read(&format!("EFI/{}/grub.cfg", d.name)).ok().flatten());
        if !t.is_empty() {
            out.push(BootEvidence {
                title: format!("{} (GRUB)", d.name),
                ids: uuids(&t),
            });
        }
    }
    out
}
