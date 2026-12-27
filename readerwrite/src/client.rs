// SPDX-License-Identifier: GPL-2.0-or-later
//! The computer's side of the stream.

use crate::layout::{Layout, TableFields};
use crate::proto::{self, Error, ErrorKind, Identity, Request};
use std::io::{Read, Write};

pub struct Client<S> {
    stream: S,
}

impl<S: Read + Write> Client<S> {
    pub fn new(stream: S) -> Client<S> {
        Client { stream }
    }

    pub fn stream(&mut self) -> &mut S {
        &mut self.stream
    }

    pub fn into_stream(self) -> S {
        self.stream
    }

    fn ask(&mut self, request: Request) -> Result<Vec<u8>, Error> {
        let (op, body) = request.encode();
        if body.len() > proto::MAX_BODY {
            return Err(Error::protocol("a request too long to send"));
        }
        proto::send(&mut self.stream, op, &body).map_err(|e| Error::protocol(format!("the reader couldn't be reached: {e}")))?;
        let Some((status, body)) = proto::receive(&mut self.stream)? else {
            return Err(Error::protocol("the reader closed the connection"));
        };
        let kind = match status {
            proto::OK => return Ok(body),
            1 => ErrorKind::Refused,
            2 => ErrorKind::Failed,
            3 => ErrorKind::ReadBack,
            _ => ErrorKind::Protocol,
        };
        Err(Error {
            kind,
            message: String::from_utf8_lossy(&body).into_owned(),
        })
    }

    fn done(&mut self, request: Request) -> Result<(), Error> {
        self.ask(request).map(|_| ())
    }

    pub fn identify(&mut self) -> Result<Identity, Error> {
        let b = self.ask(Request::Identify)?;
        if b.len() != 8 + 4 + 512 {
            return Err(Error::protocol("a reply of the wrong length"));
        }
        Ok(Identity {
            sectors: u64::from_le_bytes(b[..8].try_into().expect("8 bytes")),
            sector_size: u32::from_le_bytes(b[8..12].try_into().expect("4 bytes")),
            first_sector: b[12..].try_into().expect("512 bytes"),
        })
    }

    pub fn read(&mut self, sector: u64, count: u32) -> Result<Vec<u8>, Error> {
        self.ask(Request::Read { sector, count })
    }

    pub fn hash(&mut self, sector: u64, count: u64) -> Result<[u8; 32], Error> {
        let b = self.ask(Request::Hash { sector, count })?;
        b.try_into().map_err(|_| Error::protocol("a reply of the wrong length"))
    }

    pub fn unlock(&mut self, first_sector: [u8; 32], layout: &Layout) -> Result<(), Error> {
        self.done(Request::Unlock {
            first_sector,
            layout: layout.clone(),
        })
    }

    pub fn unlock_restore(&mut self, first_sector: [u8; 32]) -> Result<(), Error> {
        self.done(Request::UnlockRestore { first_sector })
    }

    pub fn write(&mut self, sector: u64, data: &[u8]) -> Result<(), Error> {
        self.done(Request::Write { sector, data: data.to_vec() })
    }

    pub fn flush(&mut self) -> Result<(), Error> {
        self.done(Request::Flush)
    }

    pub fn write_table(&mut self, layout: &Layout) -> Result<(), Error> {
        self.done(Request::WriteTable { layout: layout.clone() })
    }

    pub fn restore_table(&mut self, fields: &TableFields) -> Result<(), Error> {
        self.done(Request::RestoreTable { fields: *fields })
    }

    /// The memory system's facts about the reader.
    pub fn facts(&mut self) -> Result<Vec<u8>, Error> {
        self.ask(Request::Facts)
    }

    pub fn quit(&mut self) -> Result<(), Error> {
        self.done(Request::Quit)
    }
}
