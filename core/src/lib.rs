// SPDX-License-Identifier: GPL-2.0-or-later
//! The GlassineOS installer's core: the device-description format and its
//! checks, the facts an inspection gathers, recognition, the dry-run plan and
//! the shareable report, live inspect over fastboot, the parsers a PC's
//! inspect reads its disks and firmware variables with, and the reader of the
//! RAM environment's disks (the backup's `glassine-read`) and the Sahara
//! protocol of a Qualcomm boot ROM's emergency mode. No files, processes,
//! clocks or USB here (those are the edges' business), so it builds for every
//! target the installer runs on, WebAssembly included. Everything is
//! synchronous but the fastboot and Sahara sessions and inspect, which are async only so
//! that the browser's USB can drive them; the transport is the edge's.

pub mod artifacts;
pub mod boot_patch;
pub mod btrfs;
pub mod derive;
pub mod efivar;
pub mod emergency_read;
pub mod execute;
pub mod facts;
pub mod fastboot;
pub mod fat;
pub mod fatread;
pub mod firehose;
pub mod format1;
pub mod fsprobe;
pub mod glassine_read;
pub mod glassine_write;
pub mod gpt_build;
pub mod host_setup;
pub mod inspect;
pub mod lock;
pub mod ops;
pub mod osid;
pub mod pc_boot;
pub mod pc_execute;
pub mod pc_image;
pub mod pc_table;
pub mod pcfacts;
pub mod plan;
pub mod ram_backup;
pub mod reader_execute;
pub mod reader_facts;
pub mod recognize;
pub mod record;
pub mod release;
pub mod report;
pub mod sahara;
pub mod shape;
pub mod slot_flags;
pub mod supplied;
pub mod table;
pub mod used;
pub mod validate;
pub mod vocab;
pub mod write_rules;
