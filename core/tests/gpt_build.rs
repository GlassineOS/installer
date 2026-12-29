// SPDX-License-Identifier: GPL-2.0-or-later
//! The GPT builder against the lab's builder (the A/B table of the Note Air).
//!
//! The fixtures: `noteair-stock.gpt` is a Note Air's stock primary table
//! (MBR, header, 48 entries) with its unit-unique GUIDs replaced (the disk
//! GUID by `6c617373-696e-652d-7465-73742d646973`, the partition in slot N by
//! `67707466-6978-7475-7265-0000NNNNNNNN`) and its CRCs recomputed.
//! `noteair-ab-primary.gpt` / `noteair-ab-backup.gpt` are what the lab's own
//! builder (a separate Python program) made from it; the new partitions' GUIDs
//! in the recipe are the ones it chose. Our code never made the expected bytes.
//!
//! (Both written as the raw bytes, not the text form of a GUID.)
//! `GLASSINE_LAB_GPT=<dir>` with the unscrubbed `gpt_main0.bin`,
//! `gpt_main_new.bin`, `gpt_backup_new.bin` and `ab_layout.json` runs the
//! same build on the real table (the bytes that went to the device).

mod common;
use common::root;
use glassine_installer::gpt_build::{Change, NewPartition, Recipe, Size, TypeOf, build};
use glassine_installer::lock::sha256_hex;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(root().join("core/tests/fixtures/gpt").join(name)).unwrap()
}

fn recipe() -> Recipe {
    serde_json::from_slice(&fixture("noteair-ab.recipe.json")).unwrap()
}

const DISK: u64 = 61_071_360 * 512;

/// `b` against the lab builder's copies: every byte the same but for where the
/// backup array is. The lab's builder moved it up to the header (sector end -
/// 17), 16 sectors past where the boot loader looks; the table on the device
/// was corrected later. So the headers' last usable sector, the backup
/// header's array sector and the CRCs differ, and the backup copy starts 16
/// zero sectors earlier.
fn same_but_for_the_backup_place(b: &glassine_installer::gpt_build::Built, primary: &[u8], backup: &[u8]) {
    let last = |h: &[u8]| glassine_installer::table::le64(h, 48);
    let common = |h: &[u8]| {
        let mut h = h.to_vec();
        h[16..20].fill(0);
        h[48..56].fill(0);
        h[72..80].fill(0);
        h
    };
    let array = 64 * 128;
    assert_eq!(b.primary[..512], primary[..512]);
    assert_eq!(b.primary[1024..], primary[1024..]);
    assert_eq!(common(&b.primary[512..1024]), common(&primary[512..1024]));
    assert_eq!((last(&b.primary[512..]), last(&primary[512..])), (61_071_326, 61_071_342));
    assert_eq!(b.backup_sector, 61_071_327);
    assert_eq!(b.backup[..array], backup[..array]);
    assert!(b.backup[array..32 * 512].iter().all(|x| *x == 0));
    assert_eq!(common(&b.backup[32 * 512..]), common(&backup[16 * 512..]));
}

#[test]
fn the_note_air_ab_table_equals_the_lab_builders_bytes() {
    let b = build(&fixture("noteair-stock.gpt"), Some(DISK), &recipe()).unwrap();
    same_but_for_the_backup_place(&b, &fixture("noteair-ab-primary.gpt"), &fixture("noteair-ab-backup.gpt"));
    assert_eq!(b.backup_offset() + b.backup.len() as u64, DISK, "the backup ends on the last sector");
    let lines = b.describe();
    assert_eq!(lines.len(), 8, "{lines:#?}");
    assert!(lines[0].contains("boot is renamed boot_a") && lines[0].contains("0x007f000000000000"));
    assert!(matches!(
        b.changes[3],
        Change::Shrunk {
            slot: 48,
            last_before: 61_071_326,
            last_after: 53_009_407,
            ..
        }
    ));
    let added: Vec<(u32, u64, u64)> = b
        .changes
        .iter()
        .filter_map(|c| match c {
            Change::Added { slot, first, last, .. } => Some((*slot, *first, *last)),
            _ => None,
        })
        .collect();
    // The positions the layout document derived (slots 49..51 = p49..p51).
    assert_eq!(
        added,
        vec![(49, 53_009_408, 53_140_479), (50, 53_140_480, 59_431_935), (51, 59_431_936, 61_070_335)]
    );
    assert!(matches!(
        b.changes[7],
        Change::EntryArray {
            entries_before: 48,
            entries_after: 64,
            last_usable_after: 61_071_326,
            ..
        }
    ));
}

#[test]
fn the_real_table_from_the_lab_byte_for_byte() {
    let Ok(dir) = std::env::var("GLASSINE_LAB_GPT") else {
        eprintln!("GLASSINE_LAB_GPT not set: skipped");
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let read = |n: &str| std::fs::read(dir.join(n)).unwrap_or_else(|e| panic!("{n}: {e}"));
    let layout: serde_json::Value = serde_json::from_slice(&read("ab_layout.json")).unwrap();
    let mut r = recipe();
    for n in &mut r.new {
        let p = layout["partitions"].as_array().unwrap().iter().find(|p| p["name"] == n.name.as_str()).unwrap();
        n.guid = p["partuuid"].as_str().unwrap().to_string();
    }
    let b = build(&read("gpt_main0.bin"), Some(DISK), &r).unwrap();
    let (primary, backup) = (read("gpt_main_new.bin"), read("gpt_backup_new.bin"));
    assert_eq!(sha256_hex(&primary), "268f0f35ad6a247557f23bac73b9f26f980b32f436f3aec326241916a610e72e");
    assert_eq!(sha256_hex(&backup), "6215658aadb2771696bba3226d6fe1f0816e0fa719413821275368fb9ce6d481");
    same_but_for_the_backup_place(&b, &primary, &backup);
}

fn refused(recipe: &Recipe) -> String {
    build(&fixture("noteair-stock.gpt"), Some(DISK), recipe).unwrap_err()
}

#[test]
fn a_damaged_or_foreign_source_is_refused() {
    let mut src = fixture("noteair-stock.gpt");
    src[1024 + 60] ^= 1; // an entry byte: the array CRC no longer matches
    assert!(build(&src, None, &recipe()).unwrap_err().contains("entry array CRC"));
    let mut src = fixture("noteair-stock.gpt");
    src[512 + 40] ^= 1; // the header
    assert!(build(&src, None, &recipe()).unwrap_err().contains("header CRC"));
    let e = build(&fixture("noteair-stock.gpt"), Some(DISK - 512 * 2048), &recipe()).unwrap_err();
    assert!(e.contains("not this disk's table"), "{e}");
}

#[test]
fn a_new_partitions_guid_already_in_the_table_is_refused() {
    let mut r = recipe();
    r.new[2].guid = r.new[0].guid.clone();
    assert!(refused(&r).contains("vendor_b: its unique GUID"));
    let mut r = recipe();
    // Slot 1's GUID in the fixture, in text form.
    r.new[0].guid = glassine_installer::table::guid(&fixture("noteair-stock.gpt")[1024 + 16..1024 + 32]);
    assert!(refused(&r).contains("already in the table"));
}

#[test]
fn a_header_with_nonsense_geometry_is_refused_cleanly() {
    let mut src = fixture("noteair-stock.gpt");
    src[512 + 32..512 + 40].copy_from_slice(&0u64.to_le_bytes()); // backup header at sector 0
    src[512 + 16..512 + 20].fill(0);
    let c = glassine_installer::table::crc32(&src[512..512 + 92]);
    src[512 + 16..512 + 20].copy_from_slice(&c.to_le_bytes());
    assert!(build(&src, None, &recipe()).unwrap_err().contains("geometry"));
}

#[test]
fn a_recipe_naming_a_missing_or_unknown_partition_is_refused() {
    let mut r = recipe();
    r.renames[1].from = "systen".into();
    assert!(refused(&r).contains("no partition systen"));
    let mut r = recipe();
    r.renames.push(r.renames[1].clone());
    assert!(refused(&r).contains("renamed twice"));
    let mut r = recipe();
    r.renames[2].to = "recovery".into();
    assert!(refused(&r).contains("two partitions would be named recovery"));
}

#[test]
fn shrinking_anything_but_the_last_partition_is_refused() {
    // Shrinking boot would leave userdata where the new partitions go.
    let mut r = recipe();
    r.shrink = Some("system".into());
    let e = refused(&r);
    assert!(e.contains("wouldn't shrink") || e.contains("overlap"), "{e}");
    let mut r = recipe();
    r.shrink = None;
    let e = refused(&r);
    assert!(e.contains("need a partition that shrinks"), "{e}");
}

#[test]
fn an_unaligned_or_oversized_new_partition_is_refused() {
    let mut r = recipe();
    r.new[0].size = glassine_installer::gpt_build::Size::Bytes(512 * 1000);
    assert!(refused(&r).contains("not a multiple of the alignment"));
    let mut r = recipe();
    r.new[1].size = glassine_installer::gpt_build::Size::Bytes(25 << 30);
    assert!(refused(&r).contains("too small to give up"));
}

#[test]
fn growing_the_array_past_the_first_usable_sector_is_refused() {
    let mut r = recipe();
    r.entries = 512; // 128 sectors of entries; the first usable sector is 34
    assert!(refused(&r).contains("past the first usable sector"));
    r.entries = 40;
    assert!(refused(&r).contains("fewer than the source's 48"));
}

#[test]
fn every_slot_the_recipe_does_not_name_is_byte_identical() {
    let src = fixture("noteair-stock.gpt");
    let b = build(&src, Some(DISK), &recipe()).unwrap();
    let named = [8usize, 10, 11, 48]; // boot, system, vendor, userdata (1-based)
    for i in 0..48 {
        let a = &src[1024 + i * 128..1024 + (i + 1) * 128];
        let o = &b.primary[1024 + i * 128..1024 + (i + 1) * 128];
        if named.contains(&(i + 1)) {
            // Renamed/shrunk ones keep type, GUID and start.
            assert_eq!(a[0..40], o[0..40], "slot {}", i + 1);
        } else {
            assert_eq!(a, o, "slot {}", i + 1);
        }
    }
    assert_eq!(b.primary[0..512], src[0..512], "the protective MBR is kept");
}

fn own_recovery(first: u64) -> NewPartition {
    NewPartition {
        name: "glassine-recovery".into(),
        size: Size::Bytes(130_048 * 512),
        type_guid: TypeOf::Guid("0fc63daf-8483-4772-8e79-3d69d8477de4".into()),
        attributes: "0x0".into(),
        guid: "11111111-2222-3333-4444-555555555555".into(),
        first_sector: Some(first),
    }
}

/// A partition put into free space of a table that already has slot B:
/// nothing shrinks, nothing else changes, and the backup copy stays where the
/// source had it.
fn added_alone(src: &[u8], disk: u64) -> glassine_installer::gpt_build::Built {
    let r = Recipe {
        sector: 512,
        entries: 64,
        align_sectors: 1024,
        renames: vec![],
        shrink: None,
        place: Default::default(),
        new: vec![own_recovery(10_486_784)],
    };
    let b = build(src, Some(disk), &r).unwrap();
    assert_eq!(b.changes.len(), 1, "{:#?}", b.describe());
    let Change::Added { slot, first, last, .. } = b.changes[0] else {
        panic!("{:?}", b.changes)
    };
    assert_eq!((first, last), (10_486_784, 10_616_831), "up to the sector before onyxconfig");
    let at = 1024 + (slot as usize - 1) * 128;
    assert!(src[at..at + 128].iter().all(|x| *x == 0), "an empty slot");
    let (mut a, mut n) = (src[1024..1024 + 64 * 128].to_vec(), b.primary[1024..1024 + 64 * 128].to_vec());
    a[at - 1024..at - 1024 + 128].fill(0);
    n[at - 1024..at - 1024 + 128].fill(0);
    assert_eq!(a, n, "every other entry byte for byte");
    // The header differs in its two CRCs only: the usable area is the source's.
    let (mut h, mut g) = (src[512..604].to_vec(), b.primary[512..604].to_vec());
    for x in [&mut h, &mut g] {
        x[16..20].fill(0);
        x[88..92].fill(0);
    }
    assert_eq!(h, g);
    assert_eq!(b.backup_offset() + b.backup.len() as u64, disk);
    b
}

#[test]
fn a_partition_in_free_space_needs_nothing_to_shrink() {
    added_alone(&fixture("noteair-ab-primary.gpt"), DISK);
}

/// A source whose backup array lies further from the disk's end than its
/// entries need (sector end - 33, where some boot loaders look for it) keeps
/// it there.
#[test]
fn the_backup_array_keeps_its_place_when_the_array_does_not_grow() {
    let mut src = fixture("noteair-ab-primary.gpt");
    let last = DISK / 512 - 34;
    src[512 + 48..512 + 56].copy_from_slice(&last.to_le_bytes());
    // The fixture's last partition ends below it.
    src[512 + 16..512 + 20].fill(0);
    let c = glassine_installer::table::crc32(&src[512..512 + 92]);
    src[512 + 16..512 + 20].copy_from_slice(&c.to_le_bytes());
    let b = added_alone(&src, DISK);
    assert_eq!(b.backup_sector, DISK / 512 - 33);
    assert_eq!(b.backup.len(), 33 * 512);
    assert_eq!(b.backup[..64 * 128], b.primary[1024..1024 + 64 * 128]);
    assert!(b.backup[64 * 128..32 * 512].iter().all(|x| *x == 0));
}

/// The table read off a device (`GLASSINE_LIVE_GPT=<primary>`, never in the
/// repository): the same build. `GLASSINE_LIVE_GPT_OUT=<dir>` keeps both copies.
#[test]
fn a_live_table_takes_the_recovery_partition() {
    let Ok(p) = std::env::var("GLASSINE_LIVE_GPT") else {
        eprintln!("GLASSINE_LIVE_GPT not set: skipped");
        return;
    };
    let b = added_alone(&std::fs::read(p).unwrap(), DISK);
    assert_eq!(b.backup_sector, DISK / 512 - 33);
    if let Ok(o) = std::env::var("GLASSINE_LIVE_GPT_OUT") {
        std::fs::write(format!("{o}/primary.bin"), &b.primary).unwrap();
        std::fs::write(format!("{o}/backup.bin"), &b.backup).unwrap();
    }
}

#[test]
fn a_placed_partition_that_overlaps_or_is_misplaced_is_refused() {
    let refused_at = |first: u64| {
        let mut r = recipe();
        r.new.push(own_recovery(first));
        refused(&r)
    };
    let e = refused_at(10_485_760); // vbmeta
    assert!(e.contains("overlap"), "{e}");
    let e = refused_at(10_487_808); // its end reaches into onyxconfig
    assert!(e.contains("overlap"), "{e}");
    let e = refused_at(10_485_888); // the free space's first sector
    assert!(e.contains("not a multiple of the alignment"), "{e}");
    let e = refused_at(61_071_360);
    assert!(e.contains("outside the usable sectors"), "{e}");
    let e = refused_at(u64::MAX - 1023);
    assert!(e.contains("outside the usable sectors"), "{e}");
}

/// With only placed partitions there is nothing to shrink for.
#[test]
fn shrinking_for_a_placed_partition_is_refused() {
    let mut r = recipe();
    r.new = vec![own_recovery(10_486_784)];
    assert!(refused(&r).contains("nothing to make room for"));
}

/// Where the Note Air's boot loader looks for the backup entry array, whatever
/// the header says: 33 sectors before the disk's end (`GlassineOS/abl`,
/// PartitionTableUpdate.c). It rewrites the table when it changes a slot flag.
const ABL_BACKUP_ARRAY: u64 = DISK / 512 - 33;

/// The table the installation writes (the stock one, its array grown) keeps
/// the backup array where the source had it.
#[test]
fn a_grown_array_keeps_the_backup_copy_where_the_boot_loader_looks() {
    let src = fixture("noteair-stock.gpt");
    let layout: Recipe = {
        let mut r: Recipe = serde_json::from_str(&common::text("layouts/onyx-noteair.json")).unwrap();
        for (i, n) in r.new.iter_mut().enumerate() {
            n.guid = format!("11111111-2222-3333-4444-{i:012}");
        }
        r
    };
    let b = build(&src, Some(DISK), &layout).unwrap();
    assert_eq!(b.backup_sector, ABL_BACKUP_ARRAY);
    let header = &b.backup[b.backup.len() - 512..];
    assert_eq!(glassine_installer::table::le64(header, 72), ABL_BACKUP_ARRAY, "the backup header names it");
    assert_eq!(b.backup[..64 * 128], b.primary[1024..1024 + 64 * 128]);
}

/// An array that needs the space the source left takes it.
#[test]
fn an_array_larger_than_the_space_left_moves_the_backup_copy_down() {
    // The lab's table: 64 entries, the backup array right before the header.
    let src = fixture("noteair-ab-primary.gpt");
    let r = Recipe {
        entries: 128,
        renames: vec![],
        shrink: None,
        new: vec![],
        ..recipe()
    };
    let b = build(&src, Some(DISK), &r).unwrap();
    assert_eq!(b.backup_sector, DISK / 512 - 33);
    assert_eq!(b.backup.len(), 33 * 512);
}
