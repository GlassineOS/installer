// SPDX-License-Identifier: GPL-2.0-or-later
//! The stream between the computer and the writer. A message is
//! `"GRW"`, the version, one byte (the request's operation, or the reply's
//! status), the body's length (u32) and the body. Numbers are little-endian.
//! One reply follows each request.

use crate::layout::{Layout, Partition, TableFields};
use std::io::{self, Read, Write};

pub const MAGIC: [u8; 4] = *b"GRW\x01";
/// The most data one read or write carries.
pub const MAX_DATA: usize = 4 << 20;
/// The longest body either side accepts.
pub const MAX_BODY: usize = MAX_DATA + 64;

const IDENTIFY: u8 = 1;
const READ: u8 = 2;
const HASH: u8 = 3;
const UNLOCK: u8 = 4;
const UNLOCK_RESTORE: u8 = 5;
const WRITE: u8 = 6;
const FLUSH: u8 = 7;
const WRITE_TABLE: u8 = 8;
const RESTORE_TABLE: u8 = 9;
const QUIT: u8 = 10;
const FACTS: u8 = 11;

/// The longest facts text the writer passes on.
pub const MAX_FACTS: usize = 4096;

pub const OK: u8 = 0;

/// What the writer is, and the first sector as it is on the storage now.
#[derive(Clone, PartialEq, Eq)]
pub struct Identity {
    pub sectors: u64,
    pub sector_size: u32,
    pub first_sector: [u8; 512],
}

/// Without the first sector: it can hold what belongs to one unit, which is never printed (FR-008).
impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("sectors", &self.sectors)
            .field("sector_size", &self.sector_size)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// The writer won't do it; nothing was written.
    Refused = 1,
    /// The storage gave an error.
    Failed = 2,
    /// What was written reads back otherwise.
    ReadBack = 3,
    /// The stream or a message is broken.
    Protocol = 4,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
}

impl Error {
    pub fn refused(m: impl Into<String>) -> Error {
        Error {
            kind: ErrorKind::Refused,
            message: m.into(),
        }
    }
    pub fn failed(m: impl Into<String>) -> Error {
        Error {
            kind: ErrorKind::Failed,
            message: m.into(),
        }
    }
    pub fn protocol(m: impl Into<String>) -> Error {
        Error {
            kind: ErrorKind::Protocol,
            message: m.into(),
        }
    }
    pub fn read_back(m: impl Into<String>) -> Error {
        Error {
            kind: ErrorKind::ReadBack,
            message: m.into(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Identify,
    /// `count` sectors from `sector`.
    Read {
        sector: u64,
        count: u32,
    },
    /// The SHA-256 of `count` sectors from `sector`.
    Hash {
        sector: u64,
        count: u64,
    },
    /// Allows writes into the layout's partitions, if the first sector has this SHA-256.
    Unlock {
        first_sector: [u8; 32],
        layout: Layout,
    },
    /// Allows writes to everything after the protected area, and putting a table back.
    UnlockRestore {
        first_sector: [u8; 32],
    },
    Write {
        sector: u64,
        data: Vec<u8>,
    },
    Flush,
    WriteTable {
        layout: Layout,
    },
    RestoreTable {
        fields: TableFields,
    },
    Quit,
    /// What the memory system says about the reader, as `KEY=VALUE` lines.
    Facts,
}

struct Body<'a>(&'a [u8]);

impl<'a> Body<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        if n > self.0.len() {
            return Err(Error::protocol("a message is shorter than it should be"));
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        Ok(self.take(N)?.try_into().expect("the length asked for"))
    }
    fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.array::<1>()?[0])
    }
    fn u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from_le_bytes(self.array()?))
    }
    fn u64(&mut self) -> Result<u64, Error> {
        Ok(u64::from_le_bytes(self.array()?))
    }
    fn layout(&mut self) -> Result<Layout, Error> {
        let signature = self.u32()?;
        let n = self.u8()?;
        if n > 4 {
            return Err(Error::refused(format!("the layout has {n} partitions; it must have 1 to 4")));
        }
        let mut partitions = vec![];
        for _ in 0..n {
            partitions.push(Partition {
                kind: self.u8()?,
                start: self.u64()?,
                sectors: self.u64()?,
            });
        }
        Ok(Layout { signature, partitions })
    }
    fn end(&self) -> Result<(), Error> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(Error::protocol("a message is longer than it should be"))
        }
    }
}

fn put_layout(b: &mut Vec<u8>, l: &Layout) {
    b.extend(l.signature.to_le_bytes());
    // More than the count byte can say is still more than 4, and refused.
    b.push(l.partitions.len().min(255) as u8);
    for p in l.partitions.iter().take(255) {
        b.push(p.kind);
        b.extend(p.start.to_le_bytes());
        b.extend(p.sectors.to_le_bytes());
    }
}

impl Request {
    pub fn encode(&self) -> (u8, Vec<u8>) {
        let mut b = vec![];
        let op = match self {
            Request::Identify => IDENTIFY,
            Request::Read { sector, count } => {
                b.extend(sector.to_le_bytes());
                b.extend(count.to_le_bytes());
                READ
            }
            Request::Hash { sector, count } => {
                b.extend(sector.to_le_bytes());
                b.extend(count.to_le_bytes());
                HASH
            }
            Request::Unlock { first_sector, layout } => {
                b.extend(first_sector);
                put_layout(&mut b, layout);
                UNLOCK
            }
            Request::UnlockRestore { first_sector } => {
                b.extend(first_sector);
                UNLOCK_RESTORE
            }
            Request::Write { sector, data } => {
                b.extend(sector.to_le_bytes());
                b.extend(data);
                WRITE
            }
            Request::Flush => FLUSH,
            Request::WriteTable { layout } => {
                put_layout(&mut b, layout);
                WRITE_TABLE
            }
            Request::RestoreTable { fields } => {
                b.extend(fields);
                RESTORE_TABLE
            }
            Request::Quit => QUIT,
            Request::Facts => FACTS,
        };
        (op, b)
    }

    pub fn decode(op: u8, body: &[u8]) -> Result<Request, Error> {
        let mut b = Body(body);
        let r = match op {
            IDENTIFY => Request::Identify,
            READ => Request::Read {
                sector: b.u64()?,
                count: b.u32()?,
            },
            HASH => Request::Hash {
                sector: b.u64()?,
                count: b.u64()?,
            },
            UNLOCK => Request::Unlock {
                first_sector: b.array()?,
                layout: b.layout()?,
            },
            UNLOCK_RESTORE => Request::UnlockRestore { first_sector: b.array()? },
            WRITE => {
                let sector = b.u64()?;
                let data = b.take(b.0.len())?.to_vec();
                Request::Write { sector, data }
            }
            FLUSH => Request::Flush,
            WRITE_TABLE => Request::WriteTable { layout: b.layout()? },
            RESTORE_TABLE => Request::RestoreTable { fields: b.array()? },
            QUIT => Request::Quit,
            FACTS => Request::Facts,
            _ => return Err(Error::protocol(format!("the writer doesn't know request {op}"))),
        };
        b.end()?;
        Ok(r)
    }
}

/// Sends one message.
pub fn send(to: &mut impl Write, code: u8, body: &[u8]) -> io::Result<()> {
    let mut head = [0u8; 9];
    head[..4].copy_from_slice(&MAGIC);
    head[4] = code;
    head[5..].copy_from_slice(&(body.len() as u32).to_le_bytes());
    to.write_all(&head)?;
    to.write_all(body)?;
    to.flush()
}

/// The next message, or `None` when the stream ends between two. A message
/// that is cut, too long or not of this version is an error: nothing after it
/// can be trusted.
pub fn receive(from: &mut impl Read) -> Result<Option<(u8, Vec<u8>)>, Error> {
    let cut = |e: io::Error| Error::protocol(format!("the connection broke in a message: {e}"));
    let mut head = [0u8; 9];
    let mut got = 0;
    while got < head.len() {
        match from.read(&mut head[got..]) {
            Ok(0) if got == 0 => return Ok(None),
            Ok(0) => return Err(cut(io::ErrorKind::UnexpectedEof.into())),
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(cut(e)),
        }
    }
    if head[..4] != MAGIC {
        return Err(Error::protocol("not a message of this version of the protocol"));
    }
    let len = u32::from_le_bytes(head[5..].try_into().expect("4 bytes")) as usize;
    if len > MAX_BODY {
        return Err(Error::protocol(format!("a message of {len} bytes is too long")));
    }
    let mut body = vec![0; len];
    from.read_exact(&mut body).map_err(cut)?;
    Ok(Some((head[4], body)))
}
