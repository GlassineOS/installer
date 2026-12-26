// SPDX-License-Identifier: GPL-2.0-or-later
//! The writer on an e-reader: the program that runs in the memory system and
//! holds the only open handle that writes the reader's storage. It takes
//! requests over a byte stream ([`proto`]) and is the last guard: whatever it
//! is asked,
//!
//! - the storage is read-only until an unlock that names the first sector as
//!   it is now;
//! - after it, data is written only inside the partitions of the unlocked
//!   layout, and never below sector [`FLOOR`];
//! - of the first sector only the partition entries and the disk's number are
//!   ever changed, from a layout, never from a sector sent to it.
//!
//! [`server`] holds these rules over a [`disk::Disk`]; [`client`] is the
//! computer's side of the stream.

pub mod client;
pub mod disk;
pub mod layout;
pub mod proto;
pub mod server;

pub use client::Client;
pub use layout::{Layout, Partition, TableFields};
pub use proto::{Error, ErrorKind, Identity};
pub use server::Server;

/// The only sector size the writer writes.
pub const SECTOR: u64 = 512;
/// The first sector that may ever be written: what lies before it (and the
/// rest of the first sector outside the table) is the protected area.
pub const FLOOR: u64 = 38912;
