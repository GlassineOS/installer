// SPDX-License-Identifier: GPL-2.0-or-later
//! The writer on a real block device that the kernel marks read-only, as the
//! memory system leaves the storage. Needs root and a scratch device of at
//! least 32 MiB, marked read-only, in GLASSINE_TEST_BLOCK; what it holds at
//! 20 MiB is overwritten. `readerwrite/test-block.sh` makes one from a file.

#![cfg(target_os = "linux")]

use glassine_installer_readerwrite::disk::{Disk, FileDisk};
use std::path::Path;

/// 1 when marked read-only.
fn mark(device: &str) -> String {
    let name = Path::new(device).file_name().unwrap().to_str().unwrap();
    std::fs::read_to_string(format!("/sys/class/block/{name}/ro")).unwrap().trim().to_string()
}

#[test]
fn a_marked_disk_is_written_only_while_unlocked() {
    let Ok(device) = std::env::var("GLASSINE_TEST_BLOCK") else {
        println!("skipped: no GLASSINE_TEST_BLOCK");
        return;
    };
    assert_eq!(mark(&device), "1", "mark the device read-only first");
    let data = vec![0xa5; 64 << 10];
    let at = 20 << 20;

    let mut d = FileDisk::open(Path::new(&device)).unwrap();
    assert!(d.write(at, &data).is_err());
    assert_eq!(mark(&device), "1", "opening alone takes the mark away");
    d.allow_writes().unwrap();
    d.write(at, &data).unwrap();
    d.flush().unwrap();
    let mut back = vec![0; data.len()];
    d.read(at, &mut back).unwrap();
    assert!(back == data);
    drop(d);

    assert_eq!(mark(&device), "1", "the mark isn't back");
    let mut d = FileDisk::open(Path::new(&device)).unwrap();
    d.read(at, &mut back).unwrap();
    assert!(back == data, "the write didn't stay");
}
