// SPDX-License-Identifier: GPL-2.0-or-later
//! Recognising an e-reader in its memory system (specs/007-reader-install,
//! FR-001, FR-003, FR-004): from what the memory system says (the facts text)
//! and what the writer reads from the storage. Every part must fit; a near
//! match is refused with what was found and what was expected. No message
//! holds a value that belongs to one unit (FR-008): no serial number, no
//! voltage, no byte of the waveform.
//!
//! Also the one step before the memory system is there: starting it from the
//! boot loader's memory.

use crate::fastboot::{FbError, Framing, Reply, Session, Transport, opening};
use crate::reader_execute::{Reader, Setup, vision_3_hd};
use glassine_installer_readerwrite::layout::fields_of;
use glassine_installer_readerwrite::{FLOOR, SECTOR};
use std::ops::RangeInclusive;

/// One supported reader.
#[derive(Debug, Clone)]
pub struct Device {
    pub model: &'static str,
    /// the sizes of its storage, in sectors
    pub sectors: RangeInclusive<u64>,
    /// where and how to install, for a storage of this many sectors
    pub setup: fn(u64) -> Setup,
    /// zeros written to the data partition: the first start formats it
    pub data_zeros: u64,
}

pub fn vision_3_hd_device() -> Device {
    Device {
        model: "Tolino Vision 3 HD",
        sectors: 7_000_000..=8_000_000,
        setup: vision_3_hd,
        data_zeros: 8 << 20,
    }
}

/// The least battery level an installation starts with.
pub const MIN_BATTERY: u8 = 30;

/// The hardware description's place on the storage.
const HW_CONFIG_AT: u64 = 0x8_0000;
const BOARD: (usize, u8) = (16, 40);
const PANEL: (usize, u8) = (16 + 10, 6);
const RESOLUTION: (usize, u8) = (16 + 31, 5);

/// The waveform's place, and the header just before it.
const WAVEFORM_AT: u64 = 0x70_0000;
const WAVEFORM_HEAD: [u8; 8] = [0xff, 0xf5, 0xaf, 0xff, 0x78, 0x56, 0x34, 0x12];
const WAVEFORM_MIN: u64 = 100 << 10;
/// It ends before the protected area does (sector 38912).
const WAVEFORM_MAX: u64 = FLOOR * SECTOR - WAVEFORM_AT;

/// What the memory system's init says about the reader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub model: String,
    pub battery: Option<u8>,
    pub charging: Option<bool>,
    /// the panel power chip's driver took this unit's stored voltage
    pub panel_power: bool,
}

pub fn parse_facts(text: &[u8]) -> Result<Facts, String> {
    let bad = |what: &str| format!("the memory system's facts about the reader are wrong: {what}. Use the memory system of this installer's release");
    let text = std::str::from_utf8(text).map_err(|_| bad("they aren't text"))?;
    let get = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).map(str::trim);
    if get("format") != Some("1") {
        return Err(bad("their format isn't 1"));
    }
    let need = |key: &str| get(key).ok_or_else(|| bad(&format!("{key} is missing")));
    Ok(Facts {
        model: need("model")?.to_string(),
        battery: match need("battery")? {
            "unknown" => None,
            v => Some(v.parse::<u8>().ok().filter(|&v| v <= 100).ok_or_else(|| bad("battery isn't 0 to 100"))?),
        },
        charging: match need("charging")? {
            "yes" => Some(true),
            "no" => Some(false),
            "unknown" => None,
            _ => return Err(bad("charging isn't yes, no or unknown")),
        },
        panel_power: match need("panel-power")? {
            "ok" => true,
            "missing" => false,
            _ => return Err(bad("panel-power isn't ok or missing")),
        },
    })
}

pub fn check_model(found: &str, device: &Device) -> Result<(), String> {
    if found == device.model {
        return Ok(());
    }
    let shown: String = found.chars().filter(|c| c.is_ascii_graphic() || *c == ' ').take(64).collect();
    Err(format!(
        "this isn't a supported reader: found the model \"{shown}\", expected \"{}\"",
        device.model
    ))
}

pub fn check_storage(sectors: u64, sector_size: u32, device: &Device) -> Result<(), String> {
    if sector_size as u64 == SECTOR && device.sectors.contains(&sectors) {
        return Ok(());
    }
    Err(format!(
        "the storage isn't the expected one: found {sectors} sectors of {sector_size} bytes, expected {} to {} sectors of 512 bytes",
        device.sectors.start(),
        device.sectors.end()
    ))
}

/// The hardware description, from byte 0x80000 on.
pub fn check_hardware(b: &[u8]) -> Result<(), String> {
    if b.len() <= RESOLUTION.0 || !b.starts_with(b"HW CONFIG v") {
        return Err("no hardware description found on the storage where this model has it (byte 0x80000)".into());
    }
    for (name, (at, want)) in [("board number", BOARD), ("panel kind", PANEL), ("panel resolution code", RESOLUTION)] {
        if b[at] != want {
            return Err(format!(
                "another variant of the reader: found {name} {}, expected {want}. Only this exact variant is supported",
                b[at]
            ));
        }
    }
    Ok(())
}

/// The waveform's size, from the 16 bytes before it.
pub fn waveform_size(head: &[u8]) -> Result<u64, String> {
    if head.len() < 12 || head[..8] != WAVEFORM_HEAD {
        return Err("no panel waveform found on the storage where this model has it (byte 0x700000)".into());
    }
    let size = u32::from_le_bytes([head[8], head[9], head[10], head[11]]) as u64;
    if !(WAVEFORM_MIN..=WAVEFORM_MAX).contains(&size) {
        return Err(format!(
            "the panel waveform on the storage isn't usable: its stated size isn't between {} and {} KiB",
            WAVEFORM_MIN >> 10,
            WAVEFORM_MAX >> 10
        ));
    }
    Ok(size)
}

/// Whether the panel needs no voltage correction from the waveform. `w` is the
/// waveform whole. No message repeats a byte of it.
pub fn check_waveform(w: &[u8]) -> Result<(), String> {
    let unknown = |why: &str| format!("this panel needs a voltage correction the installer doesn't know yet ({why}): nothing is written");
    let broken = || unknown("its table in the waveform doesn't check out");
    let byte = |at: usize| w.get(at).copied().ok_or_else(broken);
    let modes = byte(0x25)? as usize + 1;
    let ranges = byte(0x26)? as usize + 1;
    match byte(0x2a)? {
        0 => return Ok(()),
        1 => {}
        _ => return Err(unknown("a kind of correction that isn't known")),
    }
    let data = 0x30 + ranges + 1;
    let at = data + 8 * modes;
    let offset = w.get(at..at + 8).ok_or_else(broken)?;
    let offset = u64::from_le_bytes(offset.try_into().expect("8 bytes"));
    let start = usize::try_from(offset).ok().and_then(|o| data.checked_add(o)).ok_or_else(broken)?;
    let records = start.checked_add(modes * ranges * 16).and_then(|end| w.get(start..end)).ok_or_else(broken)?;
    for r in records.as_chunks::<16>().0 {
        if r[..15].iter().fold(0u8, |s, &b| s.wrapping_add(b)) != r[15] {
            return Err(broken());
        }
        if r[10..12] != [0, 0] {
            return Err(unknown("it asks for a voltage offset"));
        }
    }
    Ok(())
}

pub fn check_panel_power(ok: bool) -> Result<(), String> {
    if ok {
        return Ok(());
    }
    Err("no panel voltage found: the panel power chip holds no stored voltage or didn't answer, expected the one stored in this reader. Without it the screen stays off, so nothing is installed".into())
}

pub fn check_battery(level: Option<u8>) -> Result<u8, String> {
    let after = format!("expected at least {MIN_BATTERY}%. Charge the reader, then run this again");
    match level {
        Some(l) if l >= MIN_BATTERY => Ok(l),
        Some(l) => Err(format!("the battery is too low: found {l}%, {after}")),
        None => Err(format!("the battery level can't be read: found unknown, {after}")),
    }
}

/// What the storage's partition table is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Table {
    /// the maker's: its first entry starts inside the protected area
    Makers,
    /// GlassineOS's own: an installation to finish
    Ours,
}

pub fn check_table(first: &[u8; 512], sectors: u64, device: &Device) -> Result<Table, String> {
    if first[510..] == [0x55, 0xaa] {
        if fields_of(first) == (device.setup)(sectors).layout.table_fields() {
            return Ok(Table::Ours);
        }
        let start = u32::from_le_bytes(first[454..458].try_into().expect("4 bytes")) as u64;
        if first[450] != 0 && start > 0 && start < FLOOR {
            return Ok(Table::Makers);
        }
    }
    Err(format!(
        "the partition table isn't known: found neither the maker's (its first partition starting below sector {FLOOR}) nor GlassineOS's"
    ))
}

/// What was recognised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recognised {
    pub sectors: u64,
    pub battery: u8,
    pub charging: Option<bool>,
    pub table: Table,
}

fn read(reader: &mut dyn Reader, sector: u64, count: u32) -> Result<Vec<u8>, String> {
    let b = reader.read(sector, count).map_err(|e| format!("the reader: {e}"))?;
    if b.len() as u64 != count as u64 * SECTOR {
        return Err("the reader sent less than asked for".into());
    }
    Ok(b)
}

/// The model and the storage only: enough to put a backup back, which is
/// compared with the storage's protected area before anything is written.
pub fn recognise_loosely(reader: &mut dyn Reader, facts: &[u8], device: &Device) -> Result<(Facts, u64), String> {
    let facts = parse_facts(facts)?;
    check_model(&facts.model, device)?;
    let id = reader.identify().map_err(|e| format!("the reader: {e}"))?;
    check_storage(id.sectors, id.sector_size, device)?;
    Ok((facts, id.sectors))
}

/// Everything that must fit before an installation. Reads only.
pub fn recognise(reader: &mut dyn Reader, facts: &[u8], device: &Device) -> Result<Recognised, String> {
    let (facts, sectors) = recognise_loosely(reader, facts, device)?;
    check_hardware(&read(reader, HW_CONFIG_AT / SECTOR, 1)?)?;
    let head = read(reader, WAVEFORM_AT / SECTOR - 1, 1)?;
    let size = waveform_size(&head[SECTOR as usize - 16..])?;
    let count = size.div_ceil(SECTOR) as u32;
    let mut waveform = Vec::with_capacity(count as usize * SECTOR as usize);
    for at in (0..count).step_by(2048) {
        waveform.extend(read(reader, WAVEFORM_AT / SECTOR + at as u64, (count - at).min(2048))?);
    }
    check_waveform(&waveform[..size as usize])?;
    check_panel_power(facts.panel_power)?;
    let battery = check_battery(facts.battery)?;
    let id = reader.identify().map_err(|e| format!("the reader: {e}"))?;
    Ok(Recognised {
        sectors,
        battery,
        charging: facts.charging,
        table: check_table(&id.first_sector, sectors, device)?,
    })
}

/// Starts the memory system from the boot loader's memory: `download` and
/// `boot` of an Android boot image, and nothing else that could change the
/// reader.
pub async fn start_memory_system<T: Transport>(mut t: T, image: &[u8]) -> Result<(), FbError> {
    if !image.starts_with(b"ANDROID!") {
        return Err(FbError::Refused("the memory system's image isn't a boot image".into()));
    }
    let product = match opening(&mut t).await? {
        Reply::Okay(p) => Some(p),
        Reply::Fail(_) => None,
        r => return Err(FbError::Fail(format!("the opening question got {r:?}"))),
    };
    let mut session = Session::start(t, Framing::Plain, product).await?;
    session.download_and_boot(image).await
}
