// SPDX-License-Identifier: GPL-2.0-or-later
//! What the writer refuses, whatever it is sent: every case leaves the
//! storage as it was.

mod common;

use common::{Loop, SimDisk, Torn, client, disk_of, pattern, vendor_disk};
use glassine_installer_readerwrite::proto::{self, MAX_BODY, MAX_DATA, Request};
use glassine_installer_readerwrite::{Client, ErrorKind, FLOOR, Layout, Partition, Server};
use sha2::{Digest, Sha256};

const SECTORS: u64 = 512;
const F: u64 = 64;

fn part(start: u64, sectors: u64) -> Partition {
    Partition { kind: 0x83, start, sectors }
}

fn layout() -> Layout {
    Layout {
        signature: 0x1122_3344,
        partitions: vec![part(72, 32), part(104, 32), part(136, 128), part(264, 248)],
    }
}

fn first(c: &mut Client<Loop>) -> [u8; 32] {
    Sha256::digest(c.identify().unwrap().first_sector).into()
}

fn unlocked() -> Client<Loop> {
    let mut c = client(vendor_disk(SECTORS), F);
    let h = first(&mut c);
    c.unlock(h, &layout()).unwrap();
    c
}

fn restoring() -> Client<Loop> {
    let mut c = client(vendor_disk(SECTORS), F);
    let h = first(&mut c);
    c.unlock_restore(h).unwrap();
    c
}

fn nothing_written(c: Client<Loop>) -> SimDisk {
    let d = disk_of(c);
    assert!(d.log.is_empty(), "{:?}", d.log);
    assert!(d.data == vendor_disk(SECTORS).data);
    d
}

#[track_caller]
fn refused<T: std::fmt::Debug>(r: Result<T, glassine_installer_readerwrite::Error>) {
    let e = r.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Refused, "{e}");
}

#[test]
fn nothing_is_written_before_the_unlock() {
    let mut c = client(vendor_disk(SECTORS), F);
    refused(c.write(72, &[0; 512]));
    refused(c.write_table(&layout()));
    refused(c.restore_table(&layout().table_fields()));
    c.flush().unwrap();
    // an unlock that names another first sector
    refused(c.unlock([7; 32], &layout()));
    refused(c.unlock_restore([7; 32]));
    refused(c.write(72, &[0; 512]));
    assert!(!nothing_written(c).writable, "opened for writing before an unlock");
}

#[test]
fn a_malicious_layout_doesnt_unlock() {
    let with = |ps: Vec<Partition>| Layout { signature: 1, partitions: ps };
    let bad = [
        with(vec![]),
        with(vec![part(72, 1); 5]),
        with(vec![part(72, 1); 300]),
        with(vec![part(0, 100)]),
        with(vec![part(1, 100)]),
        with(vec![part(F - 1, 10)]),
        with(vec![part(72, 32), part(103, 10)]),
        with(vec![part(104, 10), part(72, 10)]),
        with(vec![part(72, 0)]),
        with(vec![part(72, SECTORS - 71)]),
        with(vec![part(72, u64::MAX)]),
        with(vec![part(u64::MAX, 2)]),
        with(vec![part(1 << 32, 2)]),
        with(vec![Partition { kind: 0, ..part(72, 8) }]),
        with(vec![Partition { kind: 0x05, ..part(72, 8) }]),
        Layout {
            signature: 0,
            partitions: layout().partitions,
        },
    ];
    for l in bad {
        let mut c = client(vendor_disk(SECTORS), F);
        let h = first(&mut c);
        refused(c.unlock(h, &l));
        refused(c.write(72, &[0; 512]));
        refused(c.write_table(&l));
        assert!(!nothing_written(c).writable, "{l:?}");
    }
}

#[test]
fn a_disk_without_512_byte_sectors_or_a_table_doesnt_unlock() {
    let mut d = vendor_disk(SECTORS);
    d.sector = 4096;
    let mut c = client(d, 8);
    let h = first(&mut c);
    refused(c.unlock_restore(h));
    nothing_written(c);
    let mut d = vendor_disk(SECTORS);
    d.data[511] = 0;
    let mut c = client(d, F);
    let h = first(&mut c);
    refused(c.unlock(h, &layout()));
    refused(c.unlock_restore(h));
    assert!(disk_of(c).log.is_empty());
}

#[test]
fn writes_stay_inside_the_partitions() {
    let mut c = unlocked();
    for (sector, sectors) in [
        (0, 1),
        (1, 1),
        (16, 16),
        (F - 1, 1),
        (F - 1, 16),
        // between the protected area and the first partition
        (F, 8),
        // across a partition's start, its end and into the next
        (71, 2),
        (103, 2),
        (135, 2),
        (SECTORS - 1, 2),
        (SECTORS, 1),
        (u64::MAX, 1),
        (u64::MAX - 3, 8),
        (u64::MAX / 512 + 72, 1),
    ] {
        refused(c.write(sector, &vec![0xee; sectors * 512]));
    }
    // not whole sectors, or nothing
    for len in [0, 1, 511, 513] {
        refused(c.write(72, &vec![0xee; len]));
    }
    refused(c.write(264, &vec![0; MAX_DATA + 8]));
    refused(c.restore_table(&layout().table_fields()));
    let mut other = layout();
    other.partitions[0].start -= 1;
    refused(c.write_table(&other));
    // and a second unlock can't widen it
    let h = first(&mut c);
    refused(c.unlock(h, &other));
    refused(c.unlock_restore(h));
    c.unlock(h, &layout()).unwrap();
    nothing_written(c);
}

#[test]
fn a_restore_writes_nothing_below_the_floor_either() {
    let mut c = restoring();
    for sector in [0, 1, F - 1, SECTORS, u64::MAX] {
        refused(c.write(sector, &[0xee; 512]));
    }
    refused(c.write(F - 1, &[0xee; 1024]));
    refused(c.write_table(&layout()));
    refused(c.restore_table(&[0; 68]));
    let h = first(&mut c);
    refused(c.unlock(h, &layout()));
    nothing_written(c);
}

/// The program's floor is the constant, whatever a layout says.
#[test]
fn the_floor_of_the_program_is_38912() {
    let size = FLOOR + 1024;
    let mut c = Client::new(Loop::new(Server::new(vendor_disk(size))));
    let h = first(&mut c);
    for start in [1, 512, FLOOR - 1] {
        refused(c.unlock(
            h,
            &Layout {
                signature: 1,
                partitions: vec![part(start, 64)],
            },
        ));
    }
    c.unlock_restore(h).unwrap();
    refused(c.write(FLOOR - 1, &[0; 512]));
    refused(c.write(FLOOR - 1, &[0; 1024]));
    c.write(FLOOR, &[0; 512]).unwrap();
    assert_eq!(disk_of(c).log, [(FLOOR * 512, 512)]);
}

fn message(r: &Request) -> Vec<u8> {
    let (op, body) = r.encode();
    let mut m = vec![];
    proto::send(&mut m, op, &body).unwrap();
    m
}

/// Sends raw bytes to an unlocked writer.
fn raw(bytes: &[u8]) -> (bool, Vec<u8>, SimDisk) {
    let mut c = unlocked();
    let mut reply = vec![];
    let server = &mut c.stream().server;
    let ok = server.serve(&mut &bytes[..], &mut reply).is_ok();
    (ok, reply, disk_of(c))
}

#[test]
fn truncated_oversized_and_broken_messages_write_nothing() {
    let write = message(&Request::Write {
        sector: 72,
        data: vec![0xee; 1024],
    });
    for cut in 1..write.len() {
        let (ok, _, d) = raw(&write[..cut]);
        assert!(!ok && d.log.is_empty(), "cut at {cut}");
    }
    assert_eq!(raw(&write).2.log.len(), 1);

    let mut long = write.clone();
    long[5..9].copy_from_slice(&(MAX_BODY as u32 + 1).to_le_bytes());
    let mut huge = write.clone();
    huge[5..9].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut magic = write.clone();
    magic[0] ^= 1;
    let mut version = write.clone();
    version[3] = 2;
    for mut m in [long, huge, magic, version] {
        // nothing after it is read either
        m.extend(&write);
        let (ok, reply, d) = raw(&m);
        assert!(!ok && d.log.is_empty());
        assert_eq!(reply[4], ErrorKind::Protocol as u8);
    }

    // framed well, but not a request: refused, and the next one is read
    let table = message(&Request::WriteTable { layout: layout() });
    let with_body = |m: &[u8], change: &dyn Fn(&mut Vec<u8>)| {
        let mut body = m[9..].to_vec();
        change(&mut body);
        let mut out = vec![];
        proto::send(&mut out, m[4], &body).unwrap();
        out
    };
    let mut unknown = write.clone();
    unknown[4] = 99;
    for mut m in [
        unknown,
        with_body(&write, &|b| b.truncate(7)),
        with_body(&write, &|b| b.truncate(8 + 100)),
        with_body(&table, &|b| b.push(0)),
        with_body(&table, &|b| b.truncate(b.len() - 1)),
        with_body(&table, &|b| b[4] = 200),
        with_body(&message(&Request::Flush), &|b| b.push(0)),
    ] {
        m.extend(message(&Request::Quit));
        let (ok, reply, d) = raw(&m);
        assert!(ok && d.log.is_empty());
        assert_ne!(reply[4], proto::OK);
        let next = 9 + u32::from_le_bytes(reply[5..9].try_into().unwrap()) as usize;
        assert_eq!(reply[next + 4], proto::OK);
    }
}

#[test]
fn the_table_write_changes_only_the_table() {
    let mut c = unlocked();
    c.write_table(&layout()).unwrap();
    let after = c.identify().unwrap().first_sector;
    let d = disk_of(c);
    assert_eq!(d.log, [(0, 512)]);
    let v = vendor_disk(SECTORS);
    assert!(d.data[512..] == v.data[512..]);
    assert!(after[..440] == v.data[..440] && after[444..446] == v.data[444..446]);
    assert_eq!(after[510..], [0x55, 0xaa]);
    assert_eq!(after[440..444], [0x44, 0x33, 0x22, 0x11]);
    assert_eq!(after[446..462], [0, 0xfe, 0xff, 0xff, 0x83, 0xfe, 0xff, 0xff, 72, 0, 0, 0, 32, 0, 0, 0]);
}

#[test]
fn a_first_sector_that_changed_since_the_unlock_isnt_written() {
    for byte in [3, 450] {
        let mut c = unlocked();
        let mut d = c.stream().server.disk().clone();
        d.data[byte] ^= 1;
        // the same session, over the changed storage
        c.stream().server.disk_mut().data = d.data.clone();
        refused(c.write_table(&layout()));
        let after = disk_of(c);
        assert!(after.log.is_empty() && after.data == d.data);
    }
}

#[test]
fn a_table_that_reads_back_otherwise_is_reported() {
    let mut d = vendor_disk(SECTORS);
    d.corrupt = Some(1);
    let mut c = client(d, F);
    let h = first(&mut c);
    c.unlock(h, &layout()).unwrap();
    assert_eq!(c.write_table(&layout()).unwrap_err().kind, ErrorKind::ReadBack);
}

#[test]
fn a_disk_error_is_reported_as_failed() {
    let mut d = vendor_disk(SECTORS);
    d.cut = Some((1, Torn::Half));
    let mut c = client(d, F);
    let h = first(&mut c);
    c.unlock(h, &layout()).unwrap();
    assert_eq!(c.write(72, &pattern(1024, 1)).unwrap_err().kind, ErrorKind::Failed);
    assert_eq!(c.flush().unwrap_err().kind, ErrorKind::Failed);
}

#[test]
fn reads_and_hashes_stay_on_the_storage() {
    let mut c = client(vendor_disk(SECTORS), F);
    for (s, n) in [(SECTORS, 1), (SECTORS - 1, 2), (u64::MAX, 1), (0, 0), (0, MAX_DATA as u32 / 512 + 1)] {
        refused(c.read(s, n));
    }
    for (s, n) in [(0, SECTORS + 1), (1, u64::MAX), (u64::MAX, 1), (0, 0)] {
        refused(c.hash(s, n));
    }
    let v = vendor_disk(SECTORS);
    assert!(c.read(3, 5).unwrap() == v.sectors(3, 8));
    assert_eq!(c.hash(0, SECTORS).unwrap()[..], Sha256::digest(&v.data)[..]);
    nothing_written(c);
}
