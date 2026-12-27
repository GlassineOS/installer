// SPDX-License-Identifier: GPL-2.0-or-later
//! A small invented e-reader, for the tests of its recognition and of the
//! command line (cli/src/reader_tests.rs). Nothing here is copied from a
//! device: the bytes recognition looks at are made from its rules.

#![allow(dead_code)]

use glassine_installer::reader_execute::{CHUNK, Setup};
use glassine_installer::reader_facts::Device;
use glassine_installer_readerwrite::{FLOOR, Layout, Partition};

/// 32 MiB: the protected area and four small partitions.
pub const DEVICE_SECTORS: u64 = 65536;
pub const MODES: usize = 3;
pub const RANGES: usize = 4;

fn setup(sectors: u64) -> Setup {
    let p = |start, sectors| Partition { kind: 0x83, start, sectors };
    Setup {
        layout: Layout {
            signature: 0x474c_5352,
            partitions: vec![p(40960, 2048), p(43008, 2048), p(45056, 8192), p(53248, sectors - 53248)],
        },
        floor: FLOOR,
        chunk: CHUNK,
    }
}

/// The reader, made small.
pub fn small_device() -> Device {
    Device {
        model: "Tolino Vision 3 HD",
        sectors: DEVICE_SECTORS..=DEVICE_SECTORS,
        setup,
        data_zeros: 1 << 20,
    }
}

pub fn facts(change: &[(&str, &str)]) -> String {
    [
        ("format", "1"),
        ("model", "Tolino Vision 3 HD"),
        ("battery", "80"),
        ("charging", "no"),
        ("panel-power", "ok"),
    ]
    .iter()
    .map(|&(k, v)| format!("{k}={}\n", change.iter().find(|c| c.0 == k).map_or(v, |c| c.1)))
    .collect()
}

/// A waveform of 120 KiB with `kind` at 0x2a; `last` changes the last record
/// of its voltage offsets.
pub fn waveform(kind: u8, last: impl FnOnce(&mut [u8])) -> Vec<u8> {
    let mut w = vec![0u8; 120 << 10];
    w[0x25] = MODES as u8 - 1;
    w[0x26] = RANGES as u8 - 1;
    w[0x2a] = kind;
    let data = 0x30 + RANGES + 1;
    let offset = 1000usize;
    w[data + 8 * MODES..data + 8 * MODES + 8].copy_from_slice(&(offset as u64).to_le_bytes());
    let records = &mut w[data + offset..data + offset + MODES * RANGES * 16];
    for (i, r) in records.chunks_mut(16).enumerate() {
        r[0] = i as u8;
        r[1] = 200;
        r[15] = (i as u8).wrapping_add(200);
    }
    last(&mut records[(MODES * RANGES - 1) * 16..]);
    w
}

fn entry(sector: &mut [u8], i: usize, kind: u8, start: u32, count: u32) {
    let e = &mut sector[446 + i * 16..462 + i * 16];
    e.fill(0);
    e[4] = kind;
    e[8..12].copy_from_slice(&start.to_le_bytes());
    e[12..16].copy_from_slice(&count.to_le_bytes());
}

/// The maker's first sector: a partition inside the protected area and two
/// after it.
pub fn maker_sector() -> [u8; 512] {
    let mut s = [0x11u8; 512];
    s[440..444].copy_from_slice(&0x0102_0304u32.to_le_bytes());
    entry(&mut s, 0, 0x0c, 2048, 4096);
    entry(&mut s, 1, 0x83, 41000, 1000);
    entry(&mut s, 2, 0x83, 50000, 15000);
    entry(&mut s, 3, 0, 0, 0);
    s[510..].copy_from_slice(&[0x55, 0xaa]);
    s
}

/// The maker's storage: patterned, with the hardware description and the
/// waveform where the reader has them.
pub fn storage(waveform: &[u8]) -> Vec<u8> {
    let mut d: Vec<u8> = (0..DEVICE_SECTORS as usize * 512)
        .map(|i| (i as u32).wrapping_mul(2654435761).to_be_bytes()[0] ^ (i / 512) as u8)
        .collect();
    d[..512].copy_from_slice(&maker_sector());
    let hw = &mut d[0x8_0000..0x8_0000 + 512];
    hw.fill(0);
    hw[..15].copy_from_slice(b"HW CONFIG v0.0 ");
    hw[16] = 40;
    hw[26] = 6;
    hw[47] = 5;
    let head = &mut d[0x70_0000 - 16..0x70_0000];
    head[..8].copy_from_slice(&[0xff, 0xf5, 0xaf, 0xff, 0x78, 0x56, 0x34, 0x12]);
    head[8..12].copy_from_slice(&(waveform.len() as u32).to_le_bytes());
    d[0x70_0000..0x70_0000 + waveform.len()].copy_from_slice(waveform);
    d
}
