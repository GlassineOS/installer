// SPDX-License-Identifier: GPL-2.0-or-later
//! `restore-partition`: what one partition held before the installation, from
//! the verified backup, through the RAM environment: WRITEs of at most 16 MiB
//! each checked by the device's read-back, then the device's hash of every
//! range of the partition compared with the backup's bytes.

use super::{Evidence, Gpt, OpError, RangeHashes, check_ranges, hex, ram_err};
use crate::fastboot::Transport;
use crate::glassine_write::{WRITE_MAX, Writer};
use sha2::{Digest, Sha256};

/// Writes `bytes`, the backup's copy of `part`, to `part` of `gpt` on `disk`.
#[allow(clippy::too_many_arguments)]
pub async fn run<T: Transport>(
    w: &mut Writer<T>,
    disk: u32,
    gpt: &Gpt,
    part: &str,
    bytes: &[u8],
    max_hash: u64,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<Evidence, OpError> {
    let (start, size) = gpt.extent(part).ok_or_else(|| OpError::before(format!("the partition table has no {part}")))?;
    let n = bytes.len() as u64;
    if n != size {
        return Err(OpError::before(format!(
            "{part} is {n} bytes in the backup and {size} on the device: not put back"
        )));
    }
    let mut hashes = RangeHashes::new(max_hash);
    let mut at = 0u64;
    for b in bytes.chunks(WRITE_MAX.min(max_hash) as usize) {
        w.write(disk, start + at, b).await.map_err(|e| ram_err(e, true))?;
        hashes.feed(b);
        at += b.len() as u64;
        progress(at, n);
    }
    let want = hashes.finish();
    check_ranges(w, disk, start, n, max_hash, &want).await?;
    let mut ev = Evidence::new();
    ev.insert("partition".into(), part.into());
    ev.insert("from".into(), "the backup".into());
    ev.insert("bytes".into(), n.to_string());
    ev.insert("sha256".into(), hex(&Sha256::digest(bytes)));
    ev.insert("read-back".into(), format!("{} ranges of {max_hash} bytes match", want.len()));
    Ok(ev)
}
