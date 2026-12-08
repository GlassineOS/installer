// SPDX-License-Identifier: GPL-2.0-or-later
//! The PC executor on a simulated machine: sparse disks and a firmware
//! variable store, with a power cut after any write, a write that lands
//! otherwise than sent (the read-back catches it), and a cut at any save of
//! the record. The plan is the planner's, from facts the PC reader's parsers
//! make of the simulated disks. The description is the PC's, with its sizes
//! scaled down so the disks stay small (2 GiB → 40 MiB, 16 GiB → 64 MiB,
//! 8 GiB → 16 MiB).

mod common;

use common::img::{self, Part};
use common::*;
use glassine_installer::artifacts::{Artifacts, MemorySource};
use glassine_installer::efivar;
use glassine_installer::execute::{Outcome, Stopped};
use glassine_installer::facts::{Cpu, FACTS_FORMAT, GlassineFacts, InstallerDisk, RunsOn, Snapshot, Storage};
use glassine_installer::fat;
use glassine_installer::format1::Description;
use glassine_installer::lock::sha256_hex;
use glassine_installer::pc_boot;
use glassine_installer::pc_execute::{DiskId, Machine, PcEdge, PcJob, run};
use glassine_installer::pcfacts::{self, DiskInfo, EfiVars};
use glassine_installer::plan::{Input, plan};
use glassine_installer::recognize::recognize;
use glassine_installer::record::{Confirmation, Record, StepState};
use glassine_installer::table::{self, MIB, ReadAt};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const PAGE: u64 = 64 * 1024;
const DISK: u64 = 256 * MIB;
const STICK: u64 = 64 * MIB;

fn block<F: Future>(f: F) -> F::Output {
    pollster::block_on(f)
}

#[derive(Clone, Default)]
struct Disk {
    id: Option<DiskId>,
    pages: BTreeMap<u64, Vec<u8>>,
}

impl Disk {
    fn new(index: u32, size: u64, kind: &str) -> Disk {
        Disk {
            id: Some(DiskId {
                index,
                size,
                sector: 512,
                kind: kind.into(),
                model: Some("SIM".into()),
            }),
            pages: BTreeMap::new(),
        }
    }
    fn size(&self) -> u64 {
        self.id.as_ref().unwrap().size
    }
    fn put(&mut self, off: u64, data: &[u8]) {
        let mut at = 0usize;
        while at < data.len() {
            let o = off + at as u64;
            let (p, inside) = (o / PAGE, (o % PAGE) as usize);
            let n = (PAGE as usize - inside).min(data.len() - at);
            let page = self.pages.entry(p).or_insert_with(|| vec![0; PAGE as usize]);
            page[inside..inside + n].copy_from_slice(&data[at..at + n]);
            at += n;
        }
    }
    fn get(&self, off: u64, buf: &mut [u8]) {
        let mut at = 0usize;
        while at < buf.len() {
            let o = off + at as u64;
            let (p, inside) = (o / PAGE, (o % PAGE) as usize);
            let n = (PAGE as usize - inside).min(buf.len() - at);
            match self.pages.get(&p) {
                Some(page) => buf[at..at + n].copy_from_slice(&page[inside..inside + n]),
                None => buf[at..at + n].fill(0),
            }
            at += n;
        }
    }
    fn bytes(&self, off: u64, len: u64) -> Vec<u8> {
        let mut b = vec![0u8; len as usize];
        self.get(off, &mut b);
        b
    }
    /// The sha256 of a byte range.
    fn sha(&self, off: u64, len: u64) -> String {
        let mut h = Sha256::new();
        let mut at = 0;
        while at < len {
            let n = (len - at).min(4 * MIB);
            h.update(self.bytes(off + at, n));
            at += n;
        }
        glassine_installer::ops::hex(&h.finalize())
    }
}

impl ReadAt for Disk {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        if offset + buf.len() as u64 > self.size() {
            return Err("past the end".into());
        }
        self.get(offset, buf);
        Ok(())
    }
}

/// What goes wrong, if anything.
#[derive(Clone, Copy, Default)]
struct Faults {
    /// the power goes after the n-th write (disk or variable) is half done
    cut_at_write: Option<usize>,
    /// the n-th disk write lands with one byte flipped
    corrupt_write: Option<usize>,
}

#[derive(Clone)]
struct Sim {
    disks: Vec<Disk>,
    vars: BTreeMap<String, Vec<u8>>,
    faults: Faults,
    writes: usize,
    dead: bool,
    /// (disk, offset, len) of every disk write
    log: Vec<(u32, u64, usize)>,
}

impl Sim {
    fn alive(&self) -> Result<(), String> {
        if self.dead { Err("the power is off".into()) } else { Ok(()) }
    }
    fn disk(&mut self, i: u32) -> Result<&mut Disk, String> {
        self.disks.iter_mut().find(|d| d.id.as_ref().unwrap().index == i).ok_or("no such disk".into())
    }
    /// After a power cut: the same disks and store, on again.
    fn restarted(&self) -> Sim {
        Sim {
            faults: Faults::default(),
            dead: false,
            ..self.clone()
        }
    }
}

impl Machine for Sim {
    fn disks(&mut self) -> Result<Vec<DiskId>, String> {
        self.alive()?;
        Ok(self.disks.iter().map(|d| d.id.clone().unwrap()).collect())
    }
    fn read(&mut self, disk: u32, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        self.alive()?;
        self.disk(disk)?.read_at(offset, buf)
    }
    fn write(&mut self, disk: u32, offset: u64, data: &[u8]) -> Result<(), String> {
        self.alive()?;
        self.writes += 1;
        let n = self.writes;
        let (cut, corrupt) = (self.faults.cut_at_write == Some(n), self.faults.corrupt_write == Some(n));
        self.log.push((disk, offset, data.len()));
        let d = self.disk(disk)?;
        if offset + data.len() as u64 > d.size() {
            return Err("past the end".into());
        }
        if cut {
            d.put(offset, &data[..data.len() / 2]);
            self.dead = true;
            return Err("the power went".into());
        }
        if corrupt {
            let mut b = data.to_vec();
            let k = b.len() / 3;
            b[k] ^= 0x40;
            d.put(offset, &b);
        } else {
            d.put(offset, data);
        }
        Ok(())
    }
    fn flush(&mut self, _disk: u32) -> Result<(), String> {
        self.alive()
    }
    fn var_names(&mut self) -> Result<Vec<String>, String> {
        self.alive()?;
        Ok(self.vars.keys().cloned().collect())
    }
    fn var(&mut self, name: &str) -> Result<Option<Vec<u8>>, String> {
        self.alive()?;
        Ok(self.vars.get(name).cloned())
    }
    fn set_var(&mut self, name: &str, file: &[u8]) -> Result<(), String> {
        self.alive()?;
        self.writes += 1;
        if self.faults.cut_at_write == Some(self.writes) {
            self.dead = true;
            return Err("the power went".into());
        }
        self.vars.insert(name.into(), file.to_vec());
        Ok(())
    }
}

#[derive(Default)]
struct Edge {
    saved: Option<String>,
    saves: usize,
    cut_at_save: Option<usize>,
    kept: BTreeMap<String, Vec<u8>>,
    backup: Option<BTreeMap<String, Vec<u8>>>,
    open: Option<(String, Vec<u8>)>,
    /// flip a byte of the stored copy of this file when it is read back
    spoil_backup: Option<String>,
    rand: u8,
    notes: Vec<String>,
}

impl PcEdge for Edge {
    fn save(&mut self, record: &Record) -> Result<(), String> {
        self.saves += 1;
        if self.cut_at_save == Some(self.saves) {
            return Err("the computer went down".into());
        }
        self.saved = Some(record.to_json());
        Ok(())
    }
    fn keep(&mut self, name: &str, bytes: &[u8]) -> Result<(), String> {
        self.kept.insert(name.into(), bytes.to_vec());
        Ok(())
    }
    fn kept(&mut self, name: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.kept.get(name).cloned())
    }
    fn backup_location(&self) -> Option<String> {
        self.backup.as_ref().map(|_| "the stick".into())
    }
    fn backup_begin(&mut self, name: &str) -> Result<(), String> {
        self.open = Some((name.into(), vec![]));
        Ok(())
    }
    fn backup_append(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.open.as_mut().unwrap().1.extend_from_slice(bytes);
        Ok(())
    }
    fn backup_end(&mut self) -> Result<(), String> {
        let (n, b) = self.open.take().unwrap();
        self.backup.as_mut().ok_or("no backup place")?.insert(n, b);
        Ok(())
    }
    fn backup_read(&mut self, name: &str, each: &mut dyn FnMut(&[u8]) -> Result<(), String>) -> Result<(), String> {
        let mut b = self.backup.as_ref().and_then(|m| m.get(name)).cloned().ok_or("not stored")?;
        if self.spoil_backup.as_deref() == Some(name) {
            let k = b.len() / 2;
            b[k] ^= 1;
        }
        each(&b)
    }
    fn backup_put(&mut self, name: &str, bytes: &[u8]) -> Result<(), String> {
        self.backup.as_mut().ok_or("no backup place")?.insert(name.into(), bytes.to_vec());
        Ok(())
    }
    fn backup_get(&mut self, name: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.backup.as_ref().and_then(|m| m.get(name)).cloned())
    }
    fn random(&mut self) -> [u8; 16] {
        self.rand += 1;
        [self.rand; 16]
    }
    fn progress(&mut self, _: &str, _: u64, _: u64) {}
    fn note(&mut self, line: &str) {
        self.notes.push(line.into());
    }
    fn cancel_requested(&mut self) -> bool {
        false
    }
}

// ---- the machines ---------------------------------------------------------------

const GLOBAL: &str = efivar::GLOBAL;
/// The Windows ESP's unique GUID as `img::gpt` makes it (size 256 MiB, slot 1).
const WIN_ESP: &str = "00000100-0000-4000-8000-000000000001";

/// A firmware store with two entries of another system and a boot order.
fn firmware() -> BTreeMap<String, Vec<u8>> {
    let mut v = BTreeMap::new();
    v.insert(
        efivar::boot_name(0),
        img::load_option("Windows Boot Manager", Some(WIN_ESP), "\\EFI\\Microsoft\\Boot\\bootmgfw.efi"),
    );
    v.insert(efivar::boot_name(1), img::load_option("UEFI Shell", None, "\\shell.efi"));
    v.insert(efivar::global_name("BootOrder"), efivar::numbers_file(&[1, 0]));
    v.insert(format!("SecureBoot-{GLOBAL}"), vec![6, 0, 0, 0, 0]);
    v
}

fn stick() -> Disk {
    let mut s = Disk::new(1, STICK, "usb");
    s.put(0, b"the installer's stick");
    s
}

fn blank_machine() -> Sim {
    Sim {
        disks: vec![Disk::new(0, DISK, "nvme"), stick()],
        vars: firmware(),
        faults: Faults::default(),
        writes: 0,
        dead: false,
        log: vec![],
    }
}

/// A Windows-like disk: ESP (FAT32), MSR, NTFS, recovery; about 150 MiB free.
fn windows_machine() -> Sim {
    let mut d = Disk::new(0, DISK, "nvme");
    let parts = [
        Part {
            name: "EFI system partition",
            type_guid: img::ESP,
            first_lba: 2048,
            last_lba: 2048 + 40 * 2048 - 1,
        },
        Part {
            name: "Microsoft reserved partition",
            type_guid: img::MSR,
            first_lba: 41 * 2048,
            last_lba: 57 * 2048 - 1,
        },
        Part {
            name: "Basic data partition",
            type_guid: img::BASIC,
            first_lba: 57 * 2048,
            last_lba: 97 * 2048 - 1,
        },
        Part {
            name: "",
            type_guid: img::WINRE,
            first_lba: 97 * 2048,
            last_lba: 105 * 2048 - 1,
        },
    ];
    for (off, b) in img::gpt(DISK, 512, &parts) {
        d.put(off, &b);
    }
    let (esp, _) = img::fat32(40 * 2048, 100, None);
    for (off, b) in esp {
        d.put(MIB + off, &b);
    }
    d.put(MIB + 5 * MIB, b"Windows Boot Manager's files");
    for (p, size) in [(&parts[2], 40 * MIB), (&parts[3], 8 * MIB)] {
        for (off, b) in img::ntfs(size / 4096, 10, false) {
            d.put(p.first_lba * 512 + off, &b);
        }
        d.put(p.first_lba * 512 + MIB, b"the person's files");
    }
    Sim {
        disks: vec![d, stick()],
        ..blank_machine()
    }
}

// ---- facts, plan, record ------------------------------------------------------------

fn facts_of(m: &mut Sim) -> Snapshot {
    let mut disks = vec![];
    let mut layouts = vec![];
    for d in m.disks.clone() {
        let id = d.id.clone().unwrap();
        let info = DiskInfo {
            kind: id.kind.clone(),
            size: id.size,
            removable: id.kind == "usb",
            model: id.model.clone(),
            sector: 512,
        };
        let mut r = d.clone();
        let l = pcfacts::layout(&mut r, id.size, 512).ok();
        disks.push(pcfacts::disk(id.index, &info, l.as_ref()));
        layouts.push(l);
    }
    let ev = EfiVars {
        store: "readable".into(),
        vars: m.vars.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        unreadable: vec![],
    };
    let (fw, _) = pcfacts::firmware(true, &ev);
    let systems = pcfacts::systems(&disks, Some(1));
    Snapshot {
        facts_format: FACTS_FORMAT,
        mode: "local".into(),
        runs_on: Some(RunsOn {
            platform: "linux".into(),
            connections: vec!["local".into()],
        }),
        storage: Some(Storage {
            names: "user".into(),
            disks,
            installer_disk: Some(InstallerDisk {
                index: 1,
                by: "executable".into(),
            }),
        }),
        firmware: Some(fw),
        cpu: Some(Cpu {
            arch: "x86-64".into(),
            vendor: None,
        }),
        glassine: Some(GlassineFacts { installation: false }),
        systems,
        ..Default::default()
    }
}

/// The PC description with small sizes.
fn small_pc() -> String {
    let t = mutate(&pc(), "size = \"2GiB\"", "size = \"40MiB\"");
    let t = mutate(&t, "size = \"16GiB\"", "size = \"64MiB\"");
    mutate(&t, "at_least = \"8GiB\"", "at_least = \"16MiB\"")
}

fn image(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i as u32).wrapping_mul(2654435761).rotate_left(seed as u32) as u8).collect()
}

/// A default splash of 2 × 2 pixels, raw.
fn splash_file() -> Vec<u8> {
    let payload = [0x40u8; 16];
    let mut b = vec![0u8; 64];
    b[0..8].copy_from_slice(b"GLSPLASH");
    b[8..10].copy_from_slice(&1u16.to_le_bytes());
    b[12..16].copy_from_slice(&2u32.to_le_bytes());
    b[16..20].copy_from_slice(&2u32.to_le_bytes());
    b[28..32].copy_from_slice(&1u32.to_le_bytes());
    b[40..48].copy_from_slice(&16u64.to_le_bytes());
    b[48..52].copy_from_slice(&table::crc32(&payload).to_le_bytes());
    let c = table::crc32(&b[0..52]);
    b[52..56].copy_from_slice(&c.to_le_bytes());
    b.extend_from_slice(&payload);
    b
}

const BOARD_CONF: &[u8] = b"ROOT_LAYOUT=deployments\nCMDLINE=console=ttyS0\n";

/// The release: the step's three roles and every part of the boot
/// partition (two microcode archives, the board, boot modules, the
/// recovery image, the splash).
fn release() -> MemorySource {
    let files: Vec<(&str, &str, Vec<u8>, &str)> = vec![
        ("base", "base.img", image(3 * MIB as usize + 512, 3), "btrfs-pool-image"),
        ("kernel", "kernel.img", image(2 * MIB as usize + 77, 5), "efi-kernel"),
        ("initramfs", "initramfs.img", image(MIB as usize + 3, 7), "initramfs"),
        ("boot-loader", "boot-loader.img", image(70_000, 9), "efi-application"),
        ("microcode-intel", "ucode/intel-ucode.img", image(1001, 11), "cpio"),
        ("microcode-amd", "ucode/amd-ucode.img", image(502, 13), "cpio"),
        ("board", "board.conf", BOARD_CONF.to_vec(), "board-conf"),
        ("boot-modules", "boot-modules.cpio.gz", image(7777, 15), "cpio-gz"),
        ("recovery", "recovery.efi", image(300_001, 17), "efi-kernel"),
        ("recovery-initrd", "recovery-initrd.img", image(4097, 19), "initramfs"),
        ("splash", "default.gspl", splash_file(), "glassine-splash"),
    ];
    let mut m = serde_json::Map::new();
    let mut src = MemorySource {
        origin: "test release".into(),
        files: BTreeMap::new(),
    };
    for (role, file, b, kind) in files {
        let mut e = serde_json::json!({"file": file, "sha256": sha256_hex(&b), "size": b.len(), "kind": kind});
        if role == "base" {
            e["min_partition_bytes"] = serde_json::json!(32 * MIB);
        }
        if role == "kernel" {
            e["cmdline"] = serde_json::json!("console=ttyS0");
            e["release"] = serde_json::json!("6.18.63-0-lts");
            e["min_partition_bytes"] = serde_json::json!(20 * MIB);
        }
        if role == "initramfs" || role == "recovery-initrd" {
            e["identity"] = serde_json::json!("0123456789ab@00000000deadbeef");
        }
        if role == "recovery" {
            e["cmdline"] = serde_json::json!("console=ttyS0 quiet");
            e["release"] = serde_json::json!("6.18.63-0-lts");
        }
        m.insert(role.into(), e);
        src.files.insert(file.into(), b);
    }
    src.files.insert(
        "release.json".into(),
        serde_json::to_vec(&serde_json::json!({"release_format": 1, "artifacts": m})).unwrap(),
    );
    src
}

/// The kernel set's initrd as boot-partition.md assembles it, made here
/// independently of the installer: microcode by file name, the initramfs,
/// the board archive, the boot modules, each at a multiple of 4.
fn want_initrd(src: &MemorySource) -> Vec<u8> {
    let mut out: Vec<u8> = vec![];
    for f in ["ucode/amd-ucode.img", "ucode/intel-ucode.img", "initramfs.img"] {
        out.extend_from_slice(&src.files[f]);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    // the board archive, as glassine-bootimg-pack's newc() makes it
    let mut board = vec![];
    let conf = &src.files["board.conf"];
    for (ino, (name, mode, data)) in [
        ("etc", 0o40755u32, &b""[..]),
        ("etc/glassine-boot", 0o40755, b""),
        ("etc/glassine-boot/board.conf", 0o100644, conf.as_slice()),
        ("TRAILER!!!", 0, b""),
    ]
    .into_iter()
    .enumerate()
    {
        let f = [ino as u32 + 1, mode, 0, 0, 1, 0, data.len() as u32, 0, 0, 0, 0, name.len() as u32 + 1, 0];
        board.extend_from_slice(b"070701");
        board.extend(f.iter().flat_map(|x| format!("{x:08X}").into_bytes()));
        board.extend_from_slice(name.as_bytes());
        board.push(0);
        board.resize(board.len().next_multiple_of(4), 0);
        board.extend_from_slice(data);
        board.resize(board.len().next_multiple_of(4), 0);
    }
    out.extend_from_slice(&board);
    out.extend_from_slice(&src.files["boot-modules.cpio.gz"]);
    out
}

struct Case {
    d: Description,
    text: String,
    plan: String,
    src: MemorySource,
}

fn case(m: &mut Sim, choices: &[(&str, &str)]) -> Case {
    let text = small_pc();
    let d = valid(&text);
    let f = facts_of(m);
    let ds = [&d];
    let rec = recognize(&ds, &f);
    let src = release();
    let a = block(Artifacts::open(src.clone())).unwrap();
    let input = Input {
        choices: choices.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        developer: true,
        release: Some(a.manifest.clone()),
        ..Default::default()
    };
    let p = plan(&ds, &f, &rec, &input);
    let plan = serde_json::to_string_pretty(&p).unwrap();
    assert!(
        matches!(
            p.status,
            glassine_installer::plan::Status::DeveloperOnly | glassine_installer::plan::Status::Ready
        ),
        "{plan}"
    );
    Case { d, text, plan, src }
}

fn record(c: &Case) -> Record {
    let a = block(Artifacts::open(c.src.clone())).unwrap();
    let arts = a.roles().iter().map(|r| a.artifact(r).unwrap()).collect();
    Record::new(
        "test",
        &c.d.id,
        c.text.as_bytes(),
        &c.plan,
        Confirmation {
            text: "install".into(),
            at: None,
        },
        arts,
        None,
    )
    .unwrap()
}

fn go(c: &Case, rec: &mut Record, m: &mut Sim, e: &mut Edge) -> Result<Outcome, Stopped> {
    let job = PcJob {
        description: &c.d,
        description_sha256: sha256_hex(c.text.as_bytes()),
        developer: true,
    };
    let mut a = block(Artifacts::open(c.src.clone())).unwrap();
    block(run(&job, &c.plan, rec, &mut a, m, e))
}

fn with_backup() -> Edge {
    Edge {
        backup: Some(BTreeMap::new()),
        ..Default::default()
    }
}

// ---- what an install leaves -------------------------------------------------------

struct Installed {
    boot: (u64, u64, String),
    system: (u64, u64, String),
    userdata: (u64, u64, String),
}

fn installed(m: &Sim, c: &Case) -> Installed {
    let mut d = m.disks[0].clone();
    let t = table::read(&mut d, DISK, 512).unwrap();
    assert!(t.primary_ok);
    let find = |n: &str| {
        let e = t
            .entries
            .iter()
            .find(|e| e.name.as_deref() == Some(n))
            .unwrap_or_else(|| panic!("no {n}: {:?}", t.entries));
        (e.start, e.size, e.guid.clone().unwrap())
    };
    let (boot, system, userdata) = (find("glassine-boot"), find("glassine-system"), find("glassine-userdata"));
    let ty = |n: &str| t.entries.iter().find(|e| e.name.as_deref() == Some(n)).unwrap().type_id.clone();
    assert_eq!(ty("glassine-boot"), table::ESP_TYPE);
    assert_eq!(ty("glassine-system"), "4f68bce3-e8cd-4db1-96e7-fbcaf984b709");
    assert_eq!(ty("glassine-userdata"), "0fc63daf-8483-4772-8e79-3d69d8477de4");
    assert_eq!(boot.1, 40 * MIB);
    assert_eq!(system.1, 64 * MIB);
    assert!(userdata.1 >= 16 * MIB);
    // the base on the system partition, byte for byte
    let base = &c.src.files["base.img"];
    assert_eq!(d.bytes(system.0, base.len() as u64), *base);
    // the boot partition: the loader at both paths, the kernel set, the records
    let vol = d.bytes(boot.0, boot.1);
    let loader = &c.src.files["boot-loader.img"];
    assert_eq!(fat::read::file(&vol, "EFI/glassine/loader.efi").as_ref(), Some(loader));
    assert_eq!(fat::read::file(&vol, "EFI/BOOT/BOOTX64.EFI").as_ref(), Some(loader));
    // the loader record: both slots, the same record, seq=1
    let (sa, sb) = (
        fat::read::file(&vol, "glassine/loader.a").unwrap(),
        fat::read::file(&vol, "glassine/loader.b").unwrap(),
    );
    assert_eq!(sa.len(), pc_boot::SLOT_BYTES);
    assert_eq!(sa, sb);
    let (which, lr, both) = pc_boot::record_in_use(&sa, &sb).unwrap();
    assert!(which == 0 && both);
    assert_eq!(lr["seq"], "1");
    assert_eq!((lr["unmarked"].as_str(), lr["deploys"].as_str(), lr["request"].as_str()), ("0", "0", ""));
    assert_eq!((lr["previous"].as_str(), lr["trial"].as_str()), ("", ""));
    for gone in ["provisional", "default_record", "kernel", "initrd", "cmdline", "default_record_sha256"] {
        assert!(!lr.contains_key(gone), "{gone}");
    }
    let id = lr["default"].clone();
    let initrd = want_initrd(&c.src);
    let kernel = &c.src.files["kernel.img"];
    assert_eq!(
        id,
        sha256_hex(format!("{}\n{}\nconsole=ttyS0\n", sha256_hex(kernel), sha256_hex(&initrd)).as_bytes())[..16]
    );
    let dir = format!("glassine/sets/{id}");
    assert_eq!(fat::read::file(&vol, &format!("{dir}/vmlinuz")).as_ref(), Some(kernel));
    assert_eq!(fat::read::file(&vol, &format!("{dir}/initrd")).as_ref(), Some(&initrd));
    let kr = fat::read::file(&vol, &format!("{dir}/set.rec")).unwrap();
    assert_eq!(lr["default_rec"], sha256_hex(&kr));
    let k = pc_boot::parse_record(&kr).unwrap();
    assert_eq!(k["id"], id);
    assert_eq!(k["release"], "6.18.63-0-lts");
    assert_eq!(k["initrd_sha256"], sha256_hex(&initrd));
    assert_eq!(k["initrd_size"], initrd.len().to_string());
    assert_eq!(k["initramfs"], "0123456789ab@00000000deadbeef");
    assert!(!k.contains_key("seeded") && !k.contains_key("provisional"));
    assert_eq!(
        k["cmdline"],
        format!(
            "console=ttyS0 glassine.system=PARTUUID={} glassine.userdata=PARTUUID={} glassine.img={id}",
            system.2, userdata.2
        )
    );
    // the recovery image, in the form of a kernel set: its initrd whole,
    // nothing assembled, no initramfs identity
    let rid = lr["recovery"].clone();
    let rdir = format!("glassine/recovery/{rid}");
    assert_eq!(fat::read::file(&vol, &format!("{rdir}/vmlinuz")).as_ref(), Some(&c.src.files["recovery.efi"]));
    let ri = &c.src.files["recovery-initrd.img"];
    assert_eq!(fat::read::file(&vol, &format!("{rdir}/initrd")).as_ref(), Some(ri));
    assert_eq!(
        rid,
        sha256_hex(format!("{}\n{}\nconsole=ttyS0 quiet\n", sha256_hex(&c.src.files["recovery.efi"]), sha256_hex(ri)).as_bytes())[..16]
    );
    let rr = fat::read::file(&vol, &format!("{rdir}/set.rec")).unwrap();
    assert_eq!(lr["recovery_rec"], sha256_hex(&rr));
    let r = pc_boot::parse_record(&rr).unwrap();
    assert_eq!(r["initrd_sha256"], sha256_hex(ri));
    assert_eq!(r["initramfs"], "");
    assert!(r["cmdline"].starts_with("console=ttyS0 quiet glassine.system=PARTUUID=") && r["cmdline"].ends_with(&format!("glassine.img={rid}")));
    // the splash
    assert_eq!(fat::read::file(&vol, "glassine/splash/default.gspl"), Some(splash_file()));
    // the settings record: the plan's language and keyboard (001 FR-012d)
    let pj: serde_json::Value = serde_json::from_str(&c.plan).unwrap();
    let chosen: BTreeMap<String, String> = pj["choices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| (x["choice"].as_str().unwrap().to_string(), x["value"].as_str().unwrap().to_string()))
        .collect();
    let settings = fat::read::file(&vol, "glassine/settings.rec").expect("the settings record");
    assert_eq!(Some(String::from_utf8(settings.clone()).unwrap()), pc_boot::settings_record(&chosen));
    let sr = pc_boot::parse_record(&settings).unwrap();
    assert_eq!(
        (sr["language"].as_str(), sr["keyboard"].as_str()),
        (chosen["language"].as_str(), chosen["keyboard"].as_str())
    );
    // userdata: not formatted by the installer (boot 009)
    assert_eq!(d.sha(userdata.0, 4096), d.sha(DISK - 4096 * 2, 4096), "userdata's start is as it was: zero");
    // our entry: first, the others after it in their order and unchanged
    let order = efivar::number_list(&m.vars[&efivar::global_name("BootOrder")]);
    assert_eq!(&order[1..], &[1, 0]);
    let ours = efivar::load_option(&m.vars[&efivar::boot_name(order[0])]).unwrap();
    assert_eq!(ours.label, "GlassineOS");
    assert_eq!(ours.file.as_deref(), Some("\\EFI\\glassine\\loader.efi"));
    assert_eq!(ours.partition_guid.as_deref(), Some(boot.2.as_str()));
    let fw = firmware();
    for n in [0u16, 1] {
        assert_eq!(m.vars[&efivar::boot_name(n)], fw[&efivar::boot_name(n)], "Boot{n:04X} unchanged");
    }
    // the installer's stick: never written
    assert_eq!(m.disks[1].sha(0, STICK), stick().sha(0, STICK));
    Installed { boot, system, userdata }
}

/// Everything a run leaves: the disks' pages and the variables.
type State = (Vec<BTreeMap<u64, Vec<u8>>>, BTreeMap<String, Vec<u8>>);

fn state(m: &Sim) -> State {
    (m.disks.iter().map(|d| d.pages.clone()).collect(), m.vars.clone())
}

// ---- the tests ----------------------------------------------------------------------

#[test]
fn a_blank_disk_is_installed_with_a_verified_backup() {
    let mut m = blank_machine();
    let c = case(&mut m, &[]);
    let mut rec = record(&c);
    let mut e = with_backup();
    let r = go(&c, &mut rec, &mut m, &mut e);
    assert!(matches!(r, Ok(Outcome::WaitingForAcceptance { .. })), "{r:?}\n{:#?}", e.notes);
    installed(&m, &c);
    let b = e.backup.as_ref().unwrap();
    // a blank disk reads as zeros: its image records it so, storing no data
    let man: glassine_installer::pc_execute::BackupManifest = serde_json::from_slice(&b["manifest.json"]).unwrap();
    let im = man.disks[0].image.clone().unwrap();
    assert_eq!((im.data_bytes, im.zero_bytes), (0, DISK), "{im:?}");
    assert!(b["disk0.img"].len() < 4096);
    assert_eq!(
        rec.backup.as_ref().unwrap().manifest_sha256.as_deref(),
        Some(sha256_hex(&b["manifest.json"]).as_str())
    );
    // and the firmware's entries
    let vars: BTreeMap<String, String> = serde_json::from_slice(&b["efivars.json"]).unwrap();
    assert_eq!(vars.len(), 3);
    for s in rec.plan_steps().unwrap() {
        assert_eq!(rec.state(&s), StepState::Done, "{s}");
    }
    // only the target disk was written, and only where the steps may
    assert!(m.log.iter().all(|(d, _, _)| *d == 0));
}

#[test]
fn the_chosen_language_and_keyboard_go_to_the_settings_record() {
    let mut m = blank_machine();
    let c = case(&mut m, &[("language", "fr"), ("keyboard", "es")]);
    let mut rec = record(&c);
    let mut e = with_backup();
    let r = go(&c, &mut rec, &mut m, &mut e);
    assert!(matches!(r, Ok(Outcome::WaitingForAcceptance { .. })), "{r:?}");
    let i = installed(&m, &c);
    let vol = m.disks[0].clone().bytes(i.boot.0, i.boot.1);
    let sr = pc_boot::parse_record(&fat::read::file(&vol, "glassine/settings.rec").unwrap()).unwrap();
    assert_eq!((sr["language"].as_str(), sr["keyboard"].as_str()), ("fr", "es"));
}

#[test]
fn a_kept_windows_and_its_esp_stay_byte_for_byte() {
    let mut m = windows_machine();
    let before: Vec<String> = [(MIB, 40 * MIB), (41 * MIB, 16 * MIB), (57 * MIB, 40 * MIB), (97 * MIB, 8 * MIB)]
        .iter()
        .map(|(o, l)| m.disks[0].sha(*o, *l))
        .collect();
    let c = case(&mut m, &[("backup", "off")]);
    assert!(c.plan.contains("\"outcome\": \"kept and still startable\""), "{}", c.plan);
    let mut rec = record(&c);
    let mut e = Edge::default();
    let r = go(&c, &mut rec, &mut m, &mut e);
    assert!(matches!(r, Ok(Outcome::WaitingForAcceptance { .. })), "{r:?}");
    let i = installed(&m, &c);
    let after: Vec<String> = [(MIB, 40 * MIB), (41 * MIB, 16 * MIB), (57 * MIB, 40 * MIB), (97 * MIB, 8 * MIB)]
        .iter()
        .map(|(o, l)| m.disks[0].sha(*o, *l))
        .collect();
    assert_eq!(before, after, "the ESP and Windows' partitions are unchanged");
    assert!(i.boot.0 >= 105 * MIB, "GlassineOS is in the free space after Windows");
    let mut d = m.disks[0].clone();
    let t = table::read(&mut d, DISK, 512).unwrap();
    assert_eq!(t.entries.len(), 7);
    // with the backup off, the boot settings are kept beside the record
    assert!(e.kept.contains_key("efivars-before.json"));
    assert!(rec.backup.is_none());
    // no disk write outside the table's copies and GlassineOS's partitions
    for (_, off, len) in &m.log {
        let end = off + *len as u64;
        let inside = |(s, l, _): &(u64, u64, String)| *off >= *s && end <= s + l;
        assert!(
            end <= 34 * 512 || *off >= DISK - 33 * 512 || inside(&i.boot) || inside(&i.system) || inside(&i.userdata),
            "a write at {off}"
        );
    }
}

#[test]
fn a_replaced_windows_gives_its_space_and_the_esp_stays() {
    let mut m = windows_machine();
    let esp = m.disks[0].sha(MIB, 40 * MIB);
    let c = case(&mut m, &[("systems.1", "replace"), ("backup", "off")]);
    let mut rec = record(&c);
    let mut e = Edge::default();
    let r = go(&c, &mut rec, &mut m, &mut e);
    assert!(matches!(r, Ok(Outcome::WaitingForAcceptance { .. })), "{r:?}");
    let i = installed(&m, &c);
    assert_eq!(m.disks[0].sha(MIB, 40 * MIB), esp);
    assert_eq!(i.boot.0, 41 * MIB, "GlassineOS starts where Windows' partitions were");
    let mut d = m.disks[0].clone();
    let t = table::read(&mut d, DISK, 512).unwrap();
    let names: Vec<_> = t.entries.iter().map(|e| e.name.clone().unwrap_or_default()).collect();
    assert_eq!(names, ["EFI system partition", "glassine-boot", "glassine-system", "glassine-userdata"]);
}

/// 001 FR-012f: erasing the whole disk leaves a new table of GlassineOS's
/// partitions alone: the old ESP and every other partition are gone, and
/// GlassineOS's boot partition starts where the first partition was.
#[test]
fn an_erased_disk_holds_only_glassineos() {
    let mut m = windows_machine();
    let c = case(&mut m, &[("erase-disk", "erase"), ("backup", "off")]);
    assert!(c.plan.contains("\"erase\": {"), "{}", c.plan);
    let mut rec = record(&c);
    let mut e = Edge::default();
    let r = go(&c, &mut rec, &mut m, &mut e);
    assert!(matches!(r, Ok(Outcome::WaitingForAcceptance { .. })), "{r:?}");
    let i = installed(&m, &c);
    let mut d = m.disks[0].clone();
    let t = table::read(&mut d, DISK, 512).unwrap();
    let names: Vec<_> = t.entries.iter().map(|e| e.name.clone().unwrap_or_default()).collect();
    assert_eq!(names, ["glassine-boot", "glassine-system", "glassine-userdata"]);
    assert_eq!(i.boot.0, MIB);
}

/// Runs a whole install once, for the reference state.
fn reference(machine: fn() -> Sim, choices: &[(&str, &str)]) -> (Case, Sim) {
    let mut m = machine();
    let c = case(&mut m.clone(), choices);
    let mut rec = record(&c);
    let mut e = with_backup();
    go(&c, &mut rec, &mut m, &mut e).unwrap();
    (c, m)
}

/// A cut after `Boot####` and before the boot order is one of the cuts:
/// the resumed run finds that entry by the boot partition's GUID and adds
/// no second one (else the machine would differ from an uncut run's).
#[test]
fn a_power_cut_in_any_write_resumes_to_the_same_machine() {
    for (machine, choices) in [
        (blank_machine as fn() -> Sim, vec![]),
        (
            windows_machine as fn() -> Sim,
            vec![("systems.1", "replace"), ("language", "de"), ("keyboard", "de")],
        ),
    ] {
        let (c, done) = reference(machine, &choices);
        let want = state(&done);
        let writes = done.writes;
        assert!(writes > 15, "{writes} writes");
        for k in 1..=writes {
            let mut m = machine();
            m.faults.cut_at_write = Some(k);
            let mut rec = record(&c);
            let mut e = with_backup();
            let r = go(&c, &mut rec, &mut m, &mut e);
            let s = r.expect_err("the cut stops the run");
            assert!(s.step.is_some() && s.escape.is_some(), "{s:?}");
            // the machine comes back; the installer resumes from the saved record
            let mut m = m.restarted();
            let mut rec = Record::parse(e.saved.as_ref().unwrap()).unwrap();
            let r = go(&c, &mut rec, &mut m, &mut e);
            assert!(matches!(r, Ok(Outcome::WaitingForAcceptance { .. })), "cut at write {k}: {s:?} then {r:?}");
            installed(&m, &c);
            assert!(state(&m) == want, "cut at write {k} ({s}): another machine than an uncut run's");
        }
    }
}

/// A cut while slot b of the loader record is written: the volume is whole
/// and slot a is the one valid slot, the record in use; the resumed run
/// ends as an uncut one.
#[test]
fn a_cut_in_the_loader_records_second_slot_leaves_the_first_valid() {
    let (c, done) = reference(blank_machine, &[]);
    let want = state(&done);
    let boot = installed(&done, &c).boot;
    let k = done
        .log
        .iter()
        .rposition(|(d, o, l)| *d == 0 && *l == pc_boot::SLOT_BYTES && *o >= boot.0 && *o < boot.0 + boot.1)
        .unwrap()
        + 1;
    let mut m = blank_machine();
    m.faults.cut_at_write = Some(k);
    let mut rec = record(&c);
    let mut e = with_backup();
    go(&c, &mut rec, &mut m, &mut e).expect_err("the cut stops the run");
    let vol = m.disks[0].bytes(boot.0, boot.1);
    let a = fat::read::file(&vol, "glassine/loader.a").expect("the volume is whole");
    let b = fat::read::file(&vol, "glassine/loader.b").unwrap();
    assert!(pc_boot::read_slot(&a).is_some());
    assert!(pc_boot::read_slot(&b).is_none(), "half of slot b over zeros isn't valid");
    let (which, keys, both) = pc_boot::record_in_use(&a, &b).unwrap();
    assert!(which == 0 && !both && keys["seq"] == "1");
    let mut m = m.restarted();
    let mut rec = Record::parse(e.saved.as_ref().unwrap()).unwrap();
    assert!(matches!(go(&c, &mut rec, &mut m, &mut e), Ok(Outcome::WaitingForAcceptance { .. })));
    assert!(state(&m) == want);
}

/// An initrd the release hands over assembled is written byte for byte; the
/// base command line still comes from the board's CMDLINE alone, and the
/// set's record names no initramfs identity.
#[test]
fn an_assembled_initrd_is_written_whole_with_the_boards_command_line() {
    let mut m = blank_machine();
    let mut c = case(&mut m.clone(), &[]);
    let mut j: serde_json::Value = serde_json::from_slice(&c.src.files["release.json"]).unwrap();
    let a = j["artifacts"].as_object_mut().unwrap();
    a["initramfs"]["kind"] = "kernel-set-initrd".into();
    for r in ["microcode-amd", "microcode-intel", "boot-modules"] {
        a.remove(r);
    }
    // the kernel's cmdline isn't needed: the board's CMDLINE is the base
    a["kernel"].as_object_mut().unwrap().remove("cmdline");
    let conf = b"CMDLINE=\"console=ttyS0 quiet\"\n";
    a["board"]["sha256"] = sha256_hex(conf).into();
    a["board"]["size"] = conf.len().into();
    c.src.files.insert("board.conf".into(), conf.to_vec());
    c.src.files.insert("release.json".into(), serde_json::to_vec(&j).unwrap());
    let mut rec = record(&c);
    let mut e = with_backup();
    assert!(matches!(go(&c, &mut rec, &mut m, &mut e), Ok(Outcome::WaitingForAcceptance { .. })));
    let mut d = m.disks[0].clone();
    let t = table::read(&mut d, DISK, 512).unwrap();
    let b = t.entries.iter().find(|e| e.name.as_deref() == Some("glassine-boot")).unwrap();
    let vol = d.bytes(b.start, b.size);
    let lr = pc_boot::read_slot(&fat::read::file(&vol, "glassine/loader.a").unwrap()).unwrap().1;
    let id = &lr["default"];
    let initramfs = &c.src.files["initramfs.img"];
    assert_eq!(fat::read::file(&vol, &format!("glassine/sets/{id}/initrd")).as_ref(), Some(initramfs));
    assert_eq!(
        *id,
        sha256_hex(format!("{}\n{}\nconsole=ttyS0 quiet\n", sha256_hex(&c.src.files["kernel.img"]), sha256_hex(initramfs)).as_bytes())[..16]
    );
    let k = pc_boot::parse_record(&fat::read::file(&vol, &format!("glassine/sets/{id}/set.rec")).unwrap()).unwrap();
    assert!(k["cmdline"].starts_with("console=ttyS0 quiet glassine.system=PARTUUID="));
    assert_eq!(k["initramfs"], "");
}

/// A release without the board's configuration (and no assembled initrd),
/// or with a splash the loader would skip, stops the run before any write.
#[test]
fn a_release_that_cant_make_the_boot_partition_stops_before_any_write() {
    let board_conf = |c: &mut Case, j: &mut serde_json::Value, conf: &[u8]| {
        j["artifacts"]["board"]["sha256"] = sha256_hex(conf).into();
        j["artifacts"]["board"]["size"] = conf.len().into();
        c.src.files.insert("board.conf".into(), conf.to_vec());
    };
    for (spoil, why) in [
        ("board", "no board"),
        ("splash", "payload CRC"),
        ("cmdline", "names one command line"),
        ("cmdline-form", "isn't CMDLINE="),
        ("cmdline-spaces", "single spaces"),
        ("assembled-without-board", "no board"),
        ("assembled-with-microcode", "also names microcode"),
        ("recovery-clash", "are the same set"),
    ] {
        let mut m = blank_machine();
        let mut c = case(&mut m.clone(), &[]);
        let mut j: serde_json::Value = serde_json::from_slice(&c.src.files["release.json"]).unwrap();
        if spoil == "board" {
            j["artifacts"].as_object_mut().unwrap().remove("board");
        } else if spoil == "cmdline" {
            j["artifacts"]["kernel"]["cmdline"] = "console=ttyS0 quiet".into();
        } else if spoil == "cmdline-form" {
            board_conf(&mut c, &mut j, b"CMDLINE='console=ttyS0'\n");
            j["artifacts"]["kernel"].as_object_mut().unwrap().remove("cmdline");
        } else if spoil == "cmdline-spaces" {
            board_conf(&mut c, &mut j, b"CMDLINE=\"console=ttyS0  quiet\"\n");
            j["artifacts"]["kernel"].as_object_mut().unwrap().remove("cmdline");
        } else if spoil == "recovery-clash" {
            // a recovery image with the kernel set's kernel, initrd and base
            let a = j["artifacts"].as_object_mut().unwrap();
            a["initramfs"]["kind"] = "kernel-set-initrd".into();
            for r in ["microcode-amd", "microcode-intel", "boot-modules"] {
                a.remove(r);
            }
            a.insert("recovery".into(), a["kernel"].clone());
            a.insert("recovery-initrd".into(), a["initramfs"].clone());
        } else if spoil.starts_with("assembled") {
            let a = j["artifacts"].as_object_mut().unwrap();
            a["initramfs"]["kind"] = "kernel-set-initrd".into();
            a.remove("boot-modules");
            if spoil == "assembled-without-board" {
                a.remove("microcode-amd");
                a.remove("microcode-intel");
                a.remove("board");
            }
        } else {
            let mut b = splash_file();
            b[70] ^= 1;
            j["artifacts"]["splash"]["sha256"] = sha256_hex(&b).into();
            c.src.files.insert("default.gspl".into(), b);
        }
        c.src.files.insert("release.json".into(), serde_json::to_vec(&j).unwrap());
        let mut rec = record(&c);
        let mut e = with_backup();
        let s = go(&c, &mut rec, &mut m, &mut e).unwrap_err();
        assert!(s.why.contains(why), "{spoil}: {s}");
        assert!(m.log.is_empty(), "{spoil}: nothing is written");
    }
}

#[test]
fn a_cut_at_any_save_resumes_to_the_same_machine() {
    let (c, done) = reference(windows_machine, &[]);
    let want = state(&done);
    let mut k = 1;
    loop {
        let mut m = windows_machine();
        let mut rec = record(&c);
        let first = rec.clone();
        let mut e = with_backup();
        e.cut_at_save = Some(k);
        let Err(s) = go(&c, &mut rec, &mut m, &mut e) else {
            assert!(k > 8, "the run saves more than 8 times ({k})");
            break;
        };
        let mut rec = e.saved.as_ref().map(|t| Record::parse(t).unwrap()).unwrap_or(first);
        e.cut_at_save = None;
        let r = go(&c, &mut rec, &mut m, &mut e);
        assert!(matches!(r, Ok(Outcome::WaitingForAcceptance { .. })), "cut at save {k}: {s:?} then {r:?}");
        assert!(state(&m) == want, "cut at save {k}");
        k += 1;
    }
}

#[test]
fn a_write_that_reads_back_otherwise_stops_the_step_and_a_retry_finishes() {
    let (c, done) = reference(blank_machine, &[]);
    let want = state(&done);
    let disk_writes = done.log.len();
    let mut overwritten = 0;
    for k in 1..=disk_writes {
        let mut m = blank_machine();
        m.faults.corrupt_write = Some(k);
        let mut rec = record(&c);
        let mut e = with_backup();
        let s = match go(&c, &mut rec, &mut m, &mut e) {
            Err(s) => s,
            // a write a later one covers whole (the boot partition's
            // cleared boot sector and slot b, rewritten last): nothing
            // wrong is left
            Ok(_) => {
                assert!(state(&m) == want, "corrupt write {k} went unnoticed and stayed");
                overwritten += 1;
                continue;
            }
        };
        assert!(s.why.contains("read back otherwise"), "write {k}: {s}");
        assert!(s.may_have_changed);
        let st = s.step.clone().unwrap();
        assert_eq!(rec.state(&st), StepState::Failed);
        // the failed step's escape is the description's
        assert!(s.escape.is_some());
        let r = go(&c, &mut rec, &mut m, &mut e);
        assert!(matches!(r, Ok(Outcome::WaitingForAcceptance { .. })), "write {k}: {r:?}");
        assert!(state(&m) == want, "corrupt write {k}");
    }
    assert!(overwritten <= 3, "{overwritten} of {disk_writes} corrupt writes went unnoticed");
}

#[test]
fn a_backup_that_reads_back_otherwise_stops_before_any_write() {
    let mut m = blank_machine();
    let c = case(&mut m, &[]);
    let mut rec = record(&c);
    let mut e = with_backup();
    e.spoil_backup = Some("disk0.img".into());
    let s = go(&c, &mut rec, &mut m, &mut e).unwrap_err();
    assert_eq!(s.step.as_deref(), Some("back-up"));
    assert!(s.why.contains("not verified"), "{s}");
    assert!(m.log.is_empty() && m.vars == firmware(), "nothing written");
    assert!(rec.backup.is_none());
}

#[test]
fn a_disk_changed_after_the_backup_is_not_written() {
    let mut m = windows_machine();
    let c = case(&mut m, &[]);
    let mut rec = record(&c);
    let mut e = with_backup();
    m.faults.cut_at_write = Some(1);
    go(&c, &mut rec, &mut m, &mut e).unwrap_err();
    let mut m = m.restarted();
    // another system changes the table meanwhile (a partition renamed)
    let mut h = m.disks[0].bytes(0, 34 * 512);
    let mut rec = Record::parse(e.saved.as_ref().unwrap()).unwrap();
    // put the old table back first: the cut wrote half the new backup copy
    let mut d0 = windows_machine();
    let old_tail = d0.disks[0].bytes(DISK - 33 * 512, 33 * 512);
    m.disks[0].put(DISK - 33 * 512, &old_tail);
    h[1024 + 56] ^= 1; // a name in the first entry
    let crc = table::crc32(&h[1024..1024 + 128 * 128]);
    h[512 + 88..512 + 92].copy_from_slice(&crc.to_le_bytes());
    h[512 + 16..512 + 20].fill(0);
    let hc = table::crc32(&h[512..512 + 92]);
    h[512 + 16..512 + 20].copy_from_slice(&hc.to_le_bytes());
    m.disks[0].put(0, &h);
    let n = m.log.len();
    let s = go(&c, &mut rec, &mut m, &mut e).unwrap_err();
    assert!(s.why.contains("it changed"), "{s}");
    assert_eq!(m.log.len(), n, "nothing written");
    let _ = d0.disks.pop();
}

#[test]
fn a_resume_with_another_backup_is_refused() {
    let mut m = blank_machine();
    let c = case(&mut m, &[]);
    let mut rec = record(&c);
    let mut e = with_backup();
    m.faults.cut_at_write = Some(3);
    go(&c, &mut rec, &mut m, &mut e).unwrap_err();
    let mut m = m.restarted();
    let mut rec = Record::parse(e.saved.as_ref().unwrap()).unwrap();
    e.backup.as_mut().unwrap().insert("manifest.json".into(), b"{}".to_vec());
    let n = m.log.len();
    let s = go(&c, &mut rec, &mut m, &mut e).unwrap_err();
    assert!(s.why.contains("not the backup this installation rests on"), "{s}");
    assert_eq!(m.log.len(), n);
}

// ---- the backup image and its restore ----------------------------------------------

use glassine_installer::pc_execute::{BackupManifest, MANIFEST};
use glassine_installer::pc_image::{self, Restored};

/// The disk's bytes, hashed whole.
fn disk_sha(m: &Sim) -> String {
    m.disks[0].sha(0, DISK)
}

fn manifest_of(e: &mut Edge) -> BackupManifest {
    pc_image::manifest(e).unwrap().0
}

/// Restores the backup the edge holds onto disk 0: the disk, then the boot settings.
fn restore(m: &mut Sim, e: &mut Edge) -> Result<Restored, String> {
    let man = manifest_of(e);
    let mut out = pc_image::restore_disk(m, e, &man.disks[0], man.backup_format, 0)?;
    pc_image::restore_variables(m, e, &man, &mut out)?;
    Ok(out)
}

/// An install with the backup on, from `machine`; the machine afterwards.
fn installed_with_backup(machine: fn() -> Sim, choices: &[(&str, &str)]) -> (Sim, Edge) {
    let mut m = machine();
    let c = case(&mut m, choices);
    let mut rec = record(&c);
    let mut e = with_backup();
    go(&c, &mut rec, &mut m, &mut e).unwrap();
    m.log.clear();
    m.writes = 0;
    (m, e)
}

#[test]
fn the_image_keeps_only_what_is_in_use_and_a_restore_brings_the_machine_back() {
    for (machine, choices) in [
        (blank_machine as fn() -> Sim, vec![]),
        (windows_machine as fn() -> Sim, vec![]),
        (windows_machine as fn() -> Sim, vec![("systems.1", "replace")]),
    ] {
        let before = machine();
        let (mut m, mut e) = installed_with_backup(machine, &choices);
        let man = manifest_of(&mut e);
        assert_eq!(man.backup_format, 2);
        let im = man.disks[0].image.clone().unwrap();
        // a blank disk is all zeros: nothing stored as data
        if before.disks[0].pages.is_empty() {
            assert_eq!(im.data_bytes, 0, "{im:?}");
            assert_eq!(im.zero_bytes, DISK);
        }
        assert!(im.data_bytes + im.zero_bytes + im.free_bytes == DISK, "{im:?}");
        assert!(disk_sha(&m) != disk_sha(&before));
        let r = restore(&mut m, &mut e).unwrap();
        assert!(r.written_bytes > 0);
        // A kept or replaced Windows: the install wrote only outside the old
        // file systems' used blocks or over partitions the image keeps whole.
        assert_eq!(disk_sha(&m), disk_sha(&before), "{choices:?}: the disk as it was");
        assert_eq!(
            m.vars.get(&efivar::global_name("BootOrder")),
            before.vars.get(&efivar::global_name("BootOrder"))
        );
        for (k, v) in &before.vars {
            assert_eq!(m.vars.get(k), Some(v), "{k}");
        }
        assert!(m.log.iter().all(|(d, _, _)| *d == 0), "only the target disk was written");
        // a second restore finds everything in place and writes nothing
        let n = m.log.len();
        let r = restore(&mut m, &mut e).unwrap();
        assert_eq!((r.written_bytes, m.log.len()), (0, n), "{r:?}");
    }
}

#[test]
fn a_restore_cut_at_any_write_is_run_again_and_ends_the_same() {
    let (m0, e0) = installed_with_backup(windows_machine, &[]);
    let mut m = m0.clone();
    let mut e = Edge {
        backup: e0.backup.clone(),
        ..Default::default()
    };
    restore(&mut m, &mut e).unwrap();
    let (want, writes) = (state(&m), m.writes);
    assert!(writes > 3, "{writes} writes");
    for k in 1..=writes {
        let mut m = m0.clone();
        m.faults.cut_at_write = Some(k);
        let mut e = Edge {
            backup: e0.backup.clone(),
            ..Default::default()
        };
        restore(&mut m, &mut e).expect_err("the cut stops the restore");
        let mut m = m.restarted();
        restore(&mut m, &mut e).unwrap_or_else(|s| panic!("cut at write {k}, then: {s}"));
        assert!(
            disk_sha(&m) == windows_machine().disks[0].sha(0, DISK) && m.vars == want.1,
            "cut at write {k}: another machine than an uncut restore's"
        );
    }
}

#[test]
fn a_restore_write_that_reads_back_otherwise_stops_and_a_rerun_finishes() {
    let (m0, e0) = installed_with_backup(windows_machine, &[]);
    let want = windows_machine().disks[0].sha(0, DISK);
    let edge = || Edge {
        backup: e0.backup.clone(),
        ..Default::default()
    };
    let mut m = m0.clone();
    restore(&mut m, &mut edge()).unwrap();
    // the disk writes only (a variable write isn't corrupted by the fault)
    let (base, n) = (m0.writes, m.log.len() - m0.log.len());
    assert!(n > 3, "{n} restore writes");
    for k in 1..=n {
        let mut m = m0.clone();
        m.faults.corrupt_write = Some(base + k);
        let mut e = edge();
        let s = restore(&mut m, &mut e).unwrap_err();
        assert!(s.contains("read back otherwise"), "write {k}: {s}");
        m.faults = Faults::default();
        restore(&mut m, &mut e).unwrap_or_else(|s| panic!("write {k}, then: {s}"));
        assert_eq!(disk_sha(&m), want, "corrupt write {k}");
    }
}

#[test]
fn a_spoiled_backup_is_refused_before_any_write() {
    for spoil in ["image", "manifest"] {
        let (mut m, e0) = installed_with_backup(windows_machine, &[]);
        let mut e = Edge {
            backup: e0.backup.clone(),
            ..Default::default()
        };
        let b = e.backup.as_mut().unwrap();
        if spoil == "image" {
            let img = b.get_mut("disk0.img").unwrap();
            let k = img.len() / 2;
            img[k] ^= 1;
        } else {
            let mut man: BackupManifest = serde_json::from_slice(&b[MANIFEST]).unwrap();
            man.disks[0].sha256 = "00".repeat(32);
            b.insert(MANIFEST.into(), serde_json::to_vec(&man).unwrap());
        }
        let s = restore(&mut m, &mut e).unwrap_err();
        assert!(s.contains("nothing is written"), "{spoil}: {s}");
        assert!(m.log.is_empty(), "{spoil}: nothing written");
    }
}

#[test]
fn a_disk_of_another_size_is_refused() {
    let (mut m, mut e) = installed_with_backup(windows_machine, &[]);
    let mut man = manifest_of(&mut e);
    man.disks[0].disk.size += 512;
    let s = pc_image::restore_disk(&mut m, &mut e, &man.disks[0], 2, 0).unwrap_err();
    assert!(s.contains("nothing is written"), "{s}");
    assert!(m.log.is_empty());
}

#[test]
fn a_format_1_backup_is_restored_too() {
    let before = windows_machine();
    let (mut m, mut e) = installed_with_backup(windows_machine, &[]);
    // the backup as format 1 wrote it: the whole disk's bytes
    let raw = before.disks[0].bytes(0, DISK);
    let mut man = manifest_of(&mut e);
    man.backup_format = 1;
    man.disks[0].sha256 = sha256_hex(&raw);
    man.disks[0].image = None;
    let b = e.backup.as_mut().unwrap();
    b.insert("disk0.img".into(), raw);
    b.insert(MANIFEST.into(), serde_json::to_vec(&man).unwrap());
    let r = restore(&mut m, &mut e).unwrap();
    assert!(r.written_bytes > 0);
    assert_eq!(disk_sha(&m), disk_sha(&before));
}

#[test]
fn an_mbr_disk_keeps_its_boot_records_and_the_used_blocks_of_its_logical_partitions() {
    // a primary FAT16 at 1 MiB, an extended partition at 64 MiB with one
    // logical FAT16 (its boot record at the extended's start)
    let mut d = Disk::new(0, DISK, "sata");
    let (p1, ext, lrel) = (2048u32, 64 * 2048u32, 2048u32);
    let len = 32 * 2048u32;
    d.put(0, &img::mbr(&[(0x06, p1, len), (0x05, ext, 2 * len)]));
    d.put(ext as u64 * 512, &img::ebr(0x06, lrel, len, 0, 0));
    for base in [p1 as u64 * 512, (ext + lrel) as u64 * 512] {
        let (w, _) = img::fat16(len, 10);
        for (o, b) in w {
            d.put(base + o, &b);
        }
        // the boot sector's media byte, as the FAT's first entry has it
        d.put(base + 21, &[0xf8]);
    }
    let k = pc_image::keep(&mut d, DISK, 512);
    assert_eq!(k.whole, None);
    let parts: Vec<(u32, String)> = k.partitions.iter().map(|p| (p.partition, p.kept.clone())).collect();
    assert_eq!(parts, [(1, "used blocks".to_string()), (5, "used blocks".to_string())], "{:?}", k.partitions);
    let inside = |o: u64| k.ranges.iter().any(|(a, b)| o >= *a && o < *b);
    assert!(inside(0) && inside(ext as u64 * 512), "the MBR and the extended boot record are kept");
    // the free space of each FAT16 is left out
    for base in [p1 as u64 * 512, (ext + lrel) as u64 * 512] {
        assert!(!inside(base + 16 * MIB), "{:?}", k.ranges);
    }
}
