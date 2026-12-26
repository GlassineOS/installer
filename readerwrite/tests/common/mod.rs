// SPDX-License-Identifier: GPL-2.0-or-later
//! A simulated disk (also used by core/tests/reader_execute.rs): invented
//! content, a power cut at any write (whole or torn), a write that lands
//! otherwise than sent, a read that differs once, and the writer on a stream
//! in memory.

#![allow(dead_code)]

use glassine_installer_readerwrite::disk::Disk;
use glassine_installer_readerwrite::{Client, Server};
use std::collections::VecDeque;
use std::io::{Read, Write};

/// What of the write under way reaches the disk before the power goes.
#[derive(Clone, Copy, Debug)]
pub enum Torn {
    Nothing,
    Half,
    AllButOneSector,
    All,
    /// part of a sector, for the first one
    Bytes(usize),
}

#[derive(Clone)]
pub struct SimDisk {
    pub data: Vec<u8>,
    pub sector: u32,
    pub writable: bool,
    pub dead: bool,
    /// the power goes at the n-th write
    pub cut: Option<(usize, Torn)>,
    /// the n-th write lands with one byte flipped
    pub corrupt: Option<usize>,
    /// the n-th read of this byte returns it flipped
    pub flaky: Option<(u64, usize)>,
    /// (offset, length) of every write
    pub log: Vec<(u64, usize)>,
}

impl SimDisk {
    pub fn new(data: Vec<u8>) -> SimDisk {
        SimDisk {
            data,
            sector: 512,
            writable: false,
            dead: false,
            cut: None,
            corrupt: None,
            flaky: None,
            log: vec![],
        }
    }

    /// The same content after the power is back.
    pub fn restarted(&self) -> SimDisk {
        let mut d = SimDisk::new(self.data.clone());
        d.sector = self.sector;
        d
    }

    pub fn sectors(&self, from: u64, to: u64) -> &[u8] {
        &self.data[(from * 512) as usize..(to * 512) as usize]
    }
}

impl Disk for SimDisk {
    fn size(&self) -> u64 {
        self.data.len() as u64
    }
    fn sector_size(&self) -> u32 {
        self.sector
    }
    fn read(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        if self.dead {
            return Err("the power is off".into());
        }
        let at = offset as usize;
        buf.copy_from_slice(self.data.get(at..at + buf.len()).ok_or("past the end")?);
        if let Some((byte, n)) = &mut self.flaky
            && (offset..offset + buf.len() as u64).contains(byte)
        {
            if *n == 1 {
                buf[(*byte - offset) as usize] ^= 1;
            }
            *n = n.wrapping_sub(1);
        }
        Ok(())
    }
    fn allow_writes(&mut self) -> Result<(), String> {
        self.writable = true;
        Ok(())
    }
    fn write(&mut self, offset: u64, data: &[u8]) -> Result<(), String> {
        if self.dead {
            return Err("the power is off".into());
        }
        if !self.writable {
            return Err("open for reading only".into());
        }
        self.log.push((offset, data.len()));
        let n = self.log.len();
        let at = offset as usize;
        if at + data.len() > self.data.len() {
            return Err("past the end".into());
        }
        if let Some((_, torn)) = self.cut.filter(|c| c.0 == n) {
            let keep = match torn {
                Torn::Nothing => 0,
                Torn::Half => data.len() / 1024 * 512,
                Torn::AllButOneSector => data.len() - 512,
                Torn::All => data.len(),
                Torn::Bytes(b) => b.min(data.len()),
            };
            self.data[at..at + keep].copy_from_slice(&data[..keep]);
            self.dead = true;
            return Err("the power went".into());
        }
        self.data[at..at + data.len()].copy_from_slice(data);
        if self.corrupt == Some(n) {
            // in the table: inside the entries
            self.data[at + if offset == 0 { 450 } else { data.len() / 3 }] ^= 0x40;
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<(), String> {
        if self.dead { Err("the power is off".into()) } else { Ok(()) }
    }
}

/// The writer at the other end of a stream in memory.
pub struct Loop {
    pub server: Server<SimDisk>,
    input: Vec<u8>,
    output: VecDeque<u8>,
}

impl Loop {
    pub fn new(server: Server<SimDisk>) -> Loop {
        Loop {
            server,
            input: vec![],
            output: VecDeque::new(),
        }
    }
}

impl Write for Loop {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.input.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        let mut rest = &self.input[..];
        let mut reply = vec![];
        let _ = self.server.serve(&mut rest, &mut reply);
        self.input.clear();
        self.output.extend(reply);
        Ok(())
    }
}

impl Read for Loop {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        self.output.read(b)
    }
}

pub fn client(disk: SimDisk, floor: u64) -> Client<Loop> {
    Client::new(Loop::new(Server::with_floor(disk, floor)))
}

pub fn disk_of(client: Client<Loop>) -> SimDisk {
    client.into_stream().server.into_disk()
}

/// Bytes that differ from place to place, so that a misplaced write shows.
pub fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u32).wrapping_mul(2654435761).to_be_bytes()[0] ^ (i / 512) as u8 ^ seed)
        .collect()
}

pub fn entry(sector: &mut [u8], i: usize, kind: u8, start: u32, count: u32) {
    let e = &mut sector[446 + i * 16..462 + i * 16];
    e.fill(0);
    e[4] = kind;
    e[8..12].copy_from_slice(&start.to_le_bytes());
    e[12..16].copy_from_slice(&count.to_le_bytes());
}

/// A made-up maker's disk: something in the protected area, a main partition
/// inside it, and after it a partition and an extended one with a logical one.
pub fn vendor_disk(sectors: u64) -> SimDisk {
    let mut d = pattern((sectors * 512) as usize, 0x5a);
    let s = &mut d[..512];
    s[440..444].copy_from_slice(&0x0102_0304u32.to_le_bytes());
    entry(s, 0, 0x0c, 16, 16);
    entry(s, 1, 0x83, 80, 100);
    entry(s, 2, 0x05, 200, sectors as u32 - 200);
    entry(s, 3, 0, 0, 0);
    s[510..].copy_from_slice(&[0x55, 0xaa]);
    let ebr = &mut d[200 * 512..201 * 512];
    ebr.fill(0);
    entry(ebr, 0, 0x83, 2, 50);
    ebr[510..].copy_from_slice(&[0x55, 0xaa]);
    SimDisk::new(d)
}
