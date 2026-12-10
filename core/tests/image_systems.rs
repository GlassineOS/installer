// SPDX-License-Identifier: GPL-2.0-or-later
//! Image-based systems on a PC's disks (001 FR-012e): a GPT with an ESP and
//! a btrfs root made by `mkfs.btrfs` (subvolumes, compression, symbolic
//! links) holding an image-based layout (a deployment per subvolume), a default-subvolume layout
//! and openSUSE's snapshots; boot entries on the ESP naming a partition by
//! its file system ID, its partition ID or a LUKS volume's ID; and the LUKS
//! volume itself. The files are made by the file systems' own tools and read
//! back without mounting.
//!
//! The tools are needed: without them the tests say so and pass, unless
//! `GLASSINE_FS_FIXTURES=require` (the CI image has them).

mod common;
use common::img::{self, MIB, Part};
use glassine_installer::pcfacts::{self, DiskInfo, ENCRYPTED};
use glassine_installer::plan::describe_partition;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;

const TOOLS: &[&str] = &["mkfs.btrfs", "mkfs.fat", "mcopy"];

fn have_tools() -> bool {
    let missing: Vec<_> = TOOLS
        .iter()
        .filter(|t| !std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).any(|d| d.join(t).is_file()))
        .collect();
    if missing.is_empty() {
        return true;
    }
    if std::env::var("GLASSINE_FS_FIXTURES").as_deref() == Ok("require") {
        panic!("the file-system tools are missing: {missing:?}");
    }
    eprintln!("skipped: the file-system tools are missing: {missing:?}");
    false
}

struct Work(PathBuf);
impl Work {
    fn new(name: &str) -> Work {
        let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("img-{name}"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Work(d)
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(cmd: &str, args: &[&str]) {
    let o = Command::new(cmd).args(args).output().unwrap_or_else(|e| panic!("{cmd}: {e}"));
    assert!(
        o.status.success(),
        "{cmd} {args:?}: {}\n{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
}

fn put(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn link(root: &Path, rel: &str, target: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(target, p).unwrap();
}

const BTRFS_UUID: &str = "0b8c1d46-5a4e-4c3f-9a61-7d2a1e3f5b90";

/// A btrfs file system of 256 MiB filled from `src`; `extra` are mkfs.btrfs's options.
fn btrfs(w: &Work, src: &Path, extra: &[&str]) -> Vec<u8> {
    let img = w.0.join("root.img");
    File::create(&img).unwrap().set_len(256 * MIB).unwrap();
    let mut args = vec!["-q", "-K", "-f", "-U", BTRFS_UUID, "-r", src.to_str().unwrap()];
    args.extend_from_slice(extra);
    args.push(img.to_str().unwrap());
    run("mkfs.btrfs", &args);
    fs::read(&img).unwrap()
}

/// A FAT32 EFI system partition of 64 MiB holding `files`.
fn esp(w: &Work, files: &[(&str, String)]) -> Vec<u8> {
    let src = w.0.join("esp");
    let _ = fs::remove_dir_all(&src);
    fs::create_dir_all(&src).unwrap();
    for (n, t) in files {
        put(&src, n, t);
    }
    let img = w.0.join("esp.img");
    let _ = fs::remove_file(&img);
    run("mkfs.fat", &["-F", "32", "-C", img.to_str().unwrap(), "65536"]);
    let tops: Vec<String> = fs::read_dir(&src).unwrap().map(|e| e.unwrap().path().display().to_string()).collect();
    if !tops.is_empty() {
        let mut args = vec!["-s", "-i", img.to_str().unwrap()];
        args.extend(tops.iter().map(String::as_str));
        args.push("::/");
        run("mcopy", &args);
    }
    fs::read(&img).unwrap()
}

/// A GPT disk: the ESP, then the root partition of type `root_type`.
fn disk(esp: &[u8], root: &[u8], root_type: &str) -> Vec<u8> {
    let (e0, r0) = (2048u64, 2048 + (esp.len() as u64).div_ceil(MIB) * 2048);
    let size = (r0 * 512 + root.len() as u64).div_ceil(MIB) * MIB + 2 * MIB;
    let parts = [
        Part {
            type_guid: img::ESP,
            first_lba: e0,
            last_lba: e0 + esp.len() as u64 / 512 - 1,
            name: "EFI system",
        },
        Part {
            type_guid: root_type,
            first_lba: r0,
            last_lba: r0 + root.len() as u64 / 512 - 1,
            name: "root",
        },
    ];
    let mut d = vec![0u8; size as usize];
    img::put(&mut d, 0, &img::gpt(size, 512, &parts));
    d[(e0 * 512) as usize..][..esp.len()].copy_from_slice(esp);
    d[(r0 * 512) as usize..][..root.len()].copy_from_slice(root);
    d
}

fn found(d: &[u8]) -> (glassine_installer::facts::Disk, Vec<glassine_installer::facts::SystemFound>) {
    let l = pcfacts::layout(&mut &d[..], d.len() as u64, 512).unwrap();
    let f = pcfacts::disk(
        0,
        &DiskInfo {
            kind: "nvme".into(),
            size: d.len() as u64,
            sector: 512,
            ..Default::default()
        },
        Some(&l),
    );
    let s = pcfacts::systems(std::slice::from_ref(&f), None);
    (f, s)
}

const ARKANE: &str = "NAME=\"Arkane Linux\"\nPRETTY_NAME=\"Arkane Linux\"\nID=arkane\n";

/// An arkdep root: a deployment's `rootfs` is a subvolume of the top level.
fn arkdep(os_release: Option<&str>, pad: usize) -> tempdir::T {
    let t = tempdir::T::new();
    let r = t.0.join("arkdep/deployments/20261201-1/rootfs");
    put(&r, "etc/hostname", "arkane\n");
    if let Some(o) = os_release {
        put(&r, "usr/lib/os-release", &format!("{o}{}", "# padding\n".repeat(pad)));
        link(&r, "etc/os-release", "../usr/lib/os-release");
    }
    put(&t.0, "arkdep/overlay/readme", "x\n");
    t
}

mod tempdir {
    use std::path::PathBuf;
    pub struct T(pub PathBuf);
    impl T {
        pub fn new() -> T {
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("src-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            T(d)
        }
    }
    impl Drop for T {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

const SUBVOL_ARK: &str = "rw:arkdep/deployments/20261201-1/rootfs";

fn entry(title: &str, options: &str) -> Vec<(&'static str, String)> {
    vec![("loader/entries/arkane.conf", format!("title {title}\nlinux /vmlinuz\noptions {options}\n"))]
}

/// A system that is a subvolume several levels below the top level, not the
/// default one (an image-based layout); its os-release names it, whether the file is stored plain,
/// zlib- or zstd-compressed, inline or in an extent, through a symbolic link.
#[test]
fn a_nested_subvolume_system_is_named_from_its_os_release() {
    if !have_tools() {
        return;
    }
    for (label, compress, pad) in [
        ("plain", "no", 0),
        ("zstd", "zstd", 0),
        ("zlib", "zlib", 0),
        ("extent-zstd", "zstd", 3000),
        ("extent", "no", 3000),
    ] {
        let w = Work::new(&format!("ark-{label}"));
        let src = arkdep(Some(ARKANE), pad);
        let root = btrfs(&w, &src.0, &["--subvol", SUBVOL_ARK, "--compress", compress]);
        let e = esp(
            &w,
            &entry(
                "Arkane Linux",
                &format!("root=UUID={BTRFS_UUID} rootflags=subvol=arkdep/deployments/20261201-1/rootfs"),
            ),
        );
        let (f, s) = found(&disk(&e, &root, img::LINUX));
        assert_eq!(f.partitions[1].fs.as_ref().unwrap().os.as_deref(), Some("Arkane Linux"), "{label}");
        assert_eq!(s.len(), 1, "{label}");
        assert_eq!(
            (s[0].kind.as_str(), s[0].name.as_deref(), s[0].partitions.clone()),
            ("linux", Some("Arkane Linux"), vec![2]),
            "{label}"
        );
        assert_eq!(f.partitions[1].boots, ["Arkane Linux"], "{label}");
        assert_eq!(describe_partition(&f.partitions[1]), "Arkane Linux (btrfs)");
    }
}

/// A btrfs whose os-release can't be read is a Linux system (by its file system) the plan
/// can still replace, with no name: the installer names no distribution it didn't read.
#[test]
fn a_btrfs_without_a_readable_os_release_is_a_linux_system_without_a_name() {
    if !have_tools() {
        return;
    }
    let w = Work::new("ark-bare");
    let src = arkdep(None, 0);
    let root = btrfs(&w, &src.0, &["--subvol", SUBVOL_ARK]);
    let e = esp(&w, &[]);
    let (f, s) = found(&disk(&e, &root, img::BASIC));
    assert_eq!(f.partitions[1].fs.as_ref().unwrap().os, None);
    assert_eq!((s.len(), s[0].kind.as_str(), s[0].name.clone()), (1, "linux", None));
    assert_eq!(describe_partition(&f.partitions[1]), "btrfs file system");
}

/// The search finds a system's root down to four directories below a subvolume's top, and
/// no further.
#[test]
fn the_search_for_a_root_stops_at_four_levels() {
    if !have_tools() {
        return;
    }
    for (dir, want) in [("one/two/three/four", Some("Four Deep")), ("one/two/three/four/five", None)] {
        let w = Work::new("depth");
        let t = tempdir::T::new();
        put(&t.0, &format!("{dir}/etc/os-release"), "PRETTY_NAME=\"Four Deep\"\n");
        let root = btrfs(&w, &t.0, &[]);
        let (f, _) = found(&disk(&esp(&w, &[]), &root, img::BASIC));
        assert_eq!(f.partitions[1].fs.as_ref().unwrap().os.as_deref(), want, "{dir}");
    }
}

/// Fedora-style: the default subvolume is the root and /etc/os-release is a link.
#[test]
fn the_default_subvolume_is_read() {
    if !have_tools() {
        return;
    }
    let w = Work::new("default");
    let t = tempdir::T::new();
    put(
        &t.0,
        "@/usr/lib/os-release",
        "NAME=\"Fedora Linux\"\nPRETTY_NAME=\"Fedora Linux 42 (Workstation Edition)\"\n",
    );
    link(&t.0, "@/etc/os-release", "../usr/lib/os-release");
    put(&t.0, "@home/x", "x\n");
    let root = btrfs(&w, &t.0, &["--subvol", "default:@", "--subvol", "rw:@home"]);
    let (f, s) = found(&disk(&esp(&w, &[]), &root, img::BASIC));
    assert_eq!(
        f.partitions[1].fs.as_ref().unwrap().os.as_deref(),
        Some("Fedora Linux 42 (Workstation Edition)")
    );
    assert_eq!(s[0].kind, "linux");
}

/// openSUSE: the default subvolume is a snapshot below `@/.snapshots`; and
/// without a default one, a subvolume named `@` or `root` at the top level.
#[test]
fn snapshot_and_conventional_subvolumes_are_read() {
    if !have_tools() {
        return;
    }
    let w = Work::new("suse");
    let t = tempdir::T::new();
    put(&t.0, "@/.snapshots/3/snapshot/usr/lib/os-release", "PRETTY_NAME=\"openSUSE Tumbleweed\"\n");
    let root = btrfs(&w, &t.0, &["--subvol", "rw:@", "--subvol", "rw:@/.snapshots/3/snapshot"]);
    let (_, s) = found(&disk(&esp(&w, &[]), &root, img::LINUX));
    assert_eq!(s[0].name.as_deref(), Some("openSUSE Tumbleweed"));

    let w = Work::new("root");
    let t = tempdir::T::new();
    put(&t.0, "root/etc/os-release", "NAME=\"Debian GNU/Linux\"\nPRETTY_NAME=\"Debian GNU/Linux 13\"\n");
    let root = btrfs(&w, &t.0, &["--subvol", "rw:root"]);
    let (_, s) = found(&disk(&esp(&w, &[]), &root, img::BASIC));
    assert_eq!(s[0].name.as_deref(), Some("Debian GNU/Linux 13"));

    // GlassineOS's own layout: bases/<id> at the top level.
    let w = Work::new("glassine");
    let t = tempdir::T::new();
    put(&t.0, "bases/20261201/usr/lib/os-release", "PRETTY_NAME=\"GlassineOS\"\n");
    let root = btrfs(&w, &t.0, &["--subvol", "ro:bases/20261201"]);
    let (_, s) = found(&disk(&esp(&w, &[]), &root, img::BASIC));
    assert_eq!(s[0].name.as_deref(), Some("GlassineOS"));
}

/// Boot entries tie a partition to a system by partition ID too, and GRUB's
/// configuration counts; a btrfs nothing can be read from takes its entry's title.
#[test]
fn boot_entries_name_the_partition_they_start() {
    if !have_tools() {
        return;
    }
    let w = Work::new("evidence");
    let t = tempdir::T::new();
    put(&t.0, "data/readme", "x\n");
    let root = btrfs(&w, &t.0, &[]);
    // The disk's size fixes the partition IDs img::gpt gives: build once to learn it.
    let probe = disk(&esp(&w, &[]), &root, img::BASIC);
    let partuuid = format!("{:08x}-0000-4000-8000-{:012x}", probe.len() as u64 >> 20, 2);
    let e = esp(&w, &entry("Some Linux", &format!("root=PARTUUID={}", partuuid.to_uppercase())));
    assert_eq!(e.len(), 64 * MIB as usize);
    let (f, s) = found(&disk(&e, &root, img::BASIC));
    assert_eq!(f.partitions[1].boots, ["Some Linux"]);
    assert_eq!((s[0].kind.as_str(), s[0].name.as_deref()), ("linux", Some("Some Linux")));

    let g = esp(
        &w,
        &[("EFI/fedora/grub.cfg", format!("search --no-floppy --fs-uuid --set=root {BTRFS_UUID}\n"))],
    );
    let (f, s) = found(&disk(&g, &root, img::BASIC));
    // (mcopy stores the short name in capitals.)
    assert_eq!(f.partitions[1].boots[0].to_lowercase(), "fedora (grub)");
    assert_eq!(s[0].name.as_deref().map(str::to_lowercase).as_deref(), Some("fedora (grub)"));

    // An entry that names nothing on this disk names no partition.
    let n = esp(&w, &entry("Elsewhere", "root=UUID=11111111-2222-4333-8444-555555555555"));
    let (f, s) = found(&disk(&n, &root, img::BASIC));
    assert!(f.partitions[1].boots.is_empty());
    // A btrfs file system is still Linux, only unnamed.
    assert_eq!((s[0].kind.as_str(), s[0].name.as_deref()), ("linux", None));
}

const LUKS_UUID: &str = "7f3c9a52-1b64-4d0e-8a77-c1d2e3f40516";

fn luks() -> Vec<u8> {
    let mut v = vec![0u8; 256 * MIB as usize];
    for (o, b) in img::luks() {
        v[o as usize..o as usize + b.len()].copy_from_slice(&b);
    }
    v[0xa8..0xa8 + 36].copy_from_slice(LUKS_UUID.as_bytes());
    v
}

/// A LUKS volume is an encrypted volume of unknown contents; a boot entry
/// that names it makes it a system the plan can replace.
#[test]
fn an_encrypted_volume_is_a_system_only_where_an_entry_names_it() {
    if !have_tools() {
        return;
    }
    let w = Work::new("luks");
    let e = esp(
        &w,
        &entry(
            "Arkane Linux",
            &format!("rd.luks.name={LUKS_UUID}=cryptroot root=/dev/mapper/cryptroot rootflags=subvol=arkdep/x"),
        ),
    );
    let (f, s) = found(&disk(&e, &luks(), img::BASIC));
    assert_eq!(f.partitions[1].fs.as_ref().unwrap().kind, "crypto_LUKS");
    assert_eq!(
        (s[0].kind.as_str(), s[0].name.as_deref(), s[0].partitions.clone()),
        ("linux", Some("Arkane Linux"), vec![2])
    );
    assert_eq!(describe_partition(&f.partitions[1]), "Arkane Linux, on an encrypted volume (LUKS)");

    let (f, s) = found(&disk(&esp(&w, &[]), &luks(), img::BASIC));
    assert!(s.is_empty(), "{s:?}");
    assert_eq!(describe_partition(&f.partitions[1]), format!("{ENCRYPTED} (LUKS)"));
    // A LUKS partition of the Linux type is a system, named only as encrypted.
    let (_, s) = found(&disk(&esp(&w, &[]), &luks(), img::LINUX));
    assert_eq!(s[0].name.as_deref(), Some(ENCRYPTED));
}
