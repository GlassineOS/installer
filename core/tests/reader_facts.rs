// SPDX-License-Identifier: GPL-2.0-or-later
//! Recognition: every refusal, on invented data.

#[path = "common/reader.rs"]
mod made;
#[path = "../../readerwrite/tests/common/mod.rs"]
mod sim;

use glassine_installer::fastboot::{FbError, Transport};
use glassine_installer::reader_execute::vision_3_hd;
use glassine_installer::reader_facts::*;
use glassine_installer_readerwrite::{FLOOR, SECTOR};
use made::{DEVICE_SECTORS, facts, maker_sector, small_device, storage, waveform};
use sim::{SimDisk, client};

fn says<T: std::fmt::Debug>(r: Result<T, String>, what: &[&str]) {
    let e = r.expect_err(what[0]);
    for w in what {
        assert!(e.contains(w), "{e}");
    }
}

fn run(disk: Vec<u8>, facts: &str) -> Result<Recognised, String> {
    let mut c = client(SimDisk::new(disk), FLOOR);
    let r = recognise(&mut c, facts.as_bytes(), &small_device());
    let disk = sim::disk_of(c);
    assert!(disk.log.is_empty() && !disk.writable, "recognition wrote");
    r
}

#[test]
fn the_reader_it_knows_is_recognised() {
    let got = run(storage(&waveform(1, |_| {})), &facts(&[])).unwrap();
    assert_eq!(
        got,
        Recognised {
            sectors: DEVICE_SECTORS,
            battery: 80,
            charging: Some(false),
            table: Table::Makers
        }
    );
    // no offsets at all
    run(storage(&waveform(0, |_| {})), &facts(&[])).unwrap();
}

#[test]
fn facts_that_dont_fit_are_refused() {
    let disk = storage(&waveform(0, |_| {}));
    let no = |change: &[(&str, &str)], what: &[&str]| says(run(disk.clone(), &facts(change)), what);
    no(
        &[("model", "Tolino Shine 3")],
        &["found the model \"Tolino Shine 3\"", "expected \"Tolino Vision 3 HD\""],
    );
    no(&[("panel-power", "missing")], &["no panel voltage", "expected"]);
    no(&[("battery", "29")], &["found 29%", "at least 30%"]);
    no(&[("battery", "unknown")], &["found unknown", "at least 30%"]);
    no(&[("battery", "many")], &["facts", "0 to 100"]);
    no(&[("format", "2")], &["format"]);
    run(disk.clone(), &facts(&[("battery", "30"), ("charging", "unknown")])).unwrap();
    says(run(disk, "format=1\n"), &["model is missing"]);
}

#[test]
fn another_storage_size_is_refused() {
    let d = vision_3_hd_device();
    check_storage(7_000_000, 512, &d).unwrap();
    check_storage(8_000_000, 512, &d).unwrap();
    for (sectors, size) in [(6_999_999, 512), (8_000_001, 512), (7_500_000, 4096)] {
        says(check_storage(sectors, size, &d), &["found", "expected 7000000 to 8000000"]);
    }
}

#[test]
fn another_hardware_variant_is_refused() {
    for (at, what) in [(16, "board number 41"), (26, "panel kind 7"), (47, "resolution code 6")] {
        let mut disk = storage(&waveform(0, |_| {}));
        disk[0x8_0000 + at] += 1;
        says(run(disk, &facts(&[])), &["found", what, "expected"]);
    }
    let mut disk = storage(&waveform(0, |_| {}));
    disk[0x8_0000] = 0;
    says(run(disk, &facts(&[])), &["no hardware description"]);
}

#[test]
fn a_missing_or_odd_waveform_is_refused() {
    let good = storage(&waveform(1, |_| {}));
    let mut none = good.clone();
    none[0x70_0000 - 16] = 0;
    says(run(none, &facts(&[])), &["no panel waveform"]);
    for size in [100 * 1024 - 1, 0x130_0000 - 0x70_0000 + 1] {
        let mut disk = good.clone();
        disk[0x70_0000 - 8..0x70_0000 - 4].copy_from_slice(&u32::to_le_bytes(size));
        says(run(disk, &facts(&[])), &["stated size isn't between"]);
    }
    for size in [100 * 1024, 0x130_0000 - 0x70_0000] {
        waveform_size(&[&[0xff, 0xf5, 0xaf, 0xff, 0x78, 0x56, 0x34, 0x12][..], &u32::to_le_bytes(size), &[0; 4]].concat()).unwrap();
    }
}

#[test]
fn a_panel_that_needs_a_correction_is_refused() {
    let unknown = "needs a voltage correction the installer doesn't know yet";
    let no = |w: Vec<u8>, why: &str| says(check_waveform(&w), &[unknown, why, "nothing is written"]);
    no(waveform(2, |_| {}), "isn't known");
    // the checksum of the last record
    no(waveform(1, |r| r[15] ^= 1), "doesn't check out");
    // a voltage offset, its checksum right
    no(
        waveform(1, |r| {
            r[10] = 3;
            r[15] = r[15].wrapping_add(3);
        }),
        "voltage offset",
    );
    // a table that points outside the waveform
    let mut w = waveform(1, |_| {});
    let at = 0x30 + made::RANGES + 1 + 8 * made::MODES;
    w[at..at + 8].copy_from_slice(&u64::MAX.to_le_bytes());
    no(w.clone(), "doesn't check out");
    let near_the_end = w.len() as u64 - 100;
    w[at..at + 8].copy_from_slice(&near_the_end.to_le_bytes());
    no(w, "doesn't check out");
    no(vec![0; 0x20], "doesn't check out");
}

#[test]
fn an_unknown_table_is_refused_and_our_own_is_one_to_finish() {
    let d = small_device();
    let mut s = maker_sector();
    assert_eq!(check_table(&s, DEVICE_SECTORS, &d), Ok(Table::Makers));
    s[454..458].copy_from_slice(&(FLOOR as u32).to_le_bytes());
    says(check_table(&s, DEVICE_SECTORS, &d), &["partition table isn't known", "found", "maker's"]);
    let ours = glassine_installer_readerwrite::layout::with_fields(&s, &(d.setup)(DEVICE_SECTORS).layout.table_fields());
    assert_eq!(check_table(&ours, DEVICE_SECTORS, &d), Ok(Table::Ours));
    let mut none = maker_sector();
    none[510] = 0;
    says(check_table(&none, DEVICE_SECTORS, &d), &["isn't known"]);
    // the real device's own layout is recognised too
    let s = 7_700_000;
    let real = glassine_installer_readerwrite::layout::with_fields(&maker_sector(), &vision_3_hd(s).layout.table_fields());
    assert_eq!(check_table(&real, s, &vision_3_hd_device()), Ok(Table::Ours));
}

/// A boot loader that answers `getvar:product` and takes a download and a boot.
#[derive(Default)]
struct Loader {
    commands: Vec<String>,
    data: usize,
    left: usize,
    replies: std::collections::VecDeque<Vec<u8>>,
}

impl Transport for Loader {
    async fn send(&mut self, data: &[u8]) -> Result<(), FbError> {
        if self.left > 0 {
            self.left -= data.len();
            self.data += data.len();
            if self.left == 0 {
                self.replies.push_back(b"OKAY".to_vec());
            }
            return Ok(());
        }
        let command = String::from_utf8_lossy(data).into_owned();
        if let Some(n) = command.strip_prefix("download:") {
            self.left = usize::from_str_radix(n, 16).unwrap();
            self.replies.push_back(format!("DATA{n}").into_bytes());
        } else {
            self.replies.push_back(b"OKAYinvented".to_vec());
        }
        self.commands.push(command);
        Ok(())
    }
    async fn recv(&mut self) -> Result<Vec<u8>, FbError> {
        self.replies.pop_front().ok_or(FbError::Timeout("nothing".into()))
    }
}

#[test]
fn the_memory_system_is_started_with_download_and_boot_only() {
    let mut image = b"ANDROID!".to_vec();
    image.resize(3 << 20, 7);
    let mut loader = Loader::default();
    pollster::block_on(start_memory_system(&mut loader, &image)).unwrap();
    assert_eq!(loader.data, image.len());
    assert_eq!(
        loader.commands,
        ["getvar:product", "getvar:product", &format!("download:{:08x}", image.len()), "boot"]
    );
    let mut loader = Loader::default();
    let e = pollster::block_on(start_memory_system(&mut loader, &[0; 512 * SECTOR as usize])).unwrap_err();
    assert!(matches!(e, FbError::Refused(_)), "{e}");
    assert!(loader.commands.is_empty());
}
