// SPDX-License-Identifier: GPL-2.0-or-later
//! The program itself, on a plain file, driven through stdin and stdout.
#![cfg(target_os = "linux")]

use glassine_installer_readerwrite::{Client, ErrorKind, FLOOR, Layout, Partition};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const SECTORS: u64 = FLOOR + 4096;

struct Pipe(ChildStdin, ChildStdout);

impl Read for Pipe {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        self.1.read(b)
    }
}

impl Write for Pipe {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// A file standing for the storage, removed at the end.
struct Image(PathBuf);

impl Image {
    fn new(name: &str) -> Image {
        let path = std::env::temp_dir().join(format!("glassine-readerwrite-{}-{name}", std::process::id()));
        let f = std::fs::File::create(&path).unwrap();
        f.set_len(SECTORS * 512).unwrap();
        let mut first = [0x11u8; 512];
        first[440..510].fill(0);
        first[510..].copy_from_slice(&[0x55, 0xaa]);
        f.write_all_at(&first, 0).unwrap();
        f.write_all_at(&[0x22; 4096], 512).unwrap();
        Image(path)
    }
    fn bytes(&self) -> Vec<u8> {
        std::fs::read(&self.0).unwrap()
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn start(path: &Path) -> (Child, Client<Pipe>) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_glassine-readerwrite"))
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pipe = Pipe(child.stdin.take().unwrap(), child.stdout.take().unwrap());
    (child, Client::new(pipe))
}

/// Whether the program holds `path` open for writing.
fn writes(child: &Child, path: &Path) -> bool {
    let proc = PathBuf::from(format!("/proc/{}", child.id()));
    let mut open = 0;
    let mut writing = false;
    for fd in std::fs::read_dir(proc.join("fd")).unwrap().flatten() {
        if std::fs::read_link(fd.path()).is_ok_and(|p| p == path) {
            open += 1;
            let info = std::fs::read_to_string(proc.join("fdinfo").join(fd.file_name())).unwrap();
            let flags = info.lines().find_map(|l| l.strip_prefix("flags:")).unwrap().trim();
            writing |= u32::from_str_radix(flags, 8).unwrap() & 3 != 0;
        }
    }
    assert!(open > 0);
    writing
}

#[test]
fn the_program_writes_only_after_the_unlock_and_only_what_it_may() {
    let image = Image::new("write");
    let path = std::fs::canonicalize(&image.0).unwrap();
    let before = image.bytes();
    let (mut child, mut c) = start(&path);
    let id = c.identify().unwrap();
    assert_eq!((id.sectors, id.sector_size), (SECTORS, 512));
    assert_eq!(id.first_sector[..], before[..512]);
    assert_eq!(c.write(FLOOR, &[1; 512]).unwrap_err().kind, ErrorKind::Refused);
    assert!(!writes(&child, &path), "open for writing before the unlock");

    let layout = Layout {
        signature: 0x0a0b_0c0d,
        partitions: vec![Partition {
            kind: 0x83,
            start: FLOOR + 8,
            sectors: 4000,
        }],
    };
    c.unlock(Sha256::digest(id.first_sector).into(), &layout).unwrap();
    assert!(writes(&child, &path));
    for sector in [1, FLOOR - 1, FLOOR] {
        assert_eq!(c.write(sector, &[1; 512]).unwrap_err().kind, ErrorKind::Refused);
    }
    // one sector and many, at places that aren't 4 KiB ones
    c.write(FLOOR + 9, &[3; 512]).unwrap();
    let data: Vec<u8> = (0..1 << 20).map(|i: u32| (i % 251) as u8).collect();
    c.write(FLOOR + 11, &data).unwrap();
    c.flush().unwrap();
    assert!(c.read(FLOOR + 11, 2000).unwrap() == data[..2000 * 512]);
    assert_eq!(c.hash(FLOOR + 9, 1).unwrap()[..], Sha256::digest([3; 512])[..]);
    c.write_table(&layout).unwrap();
    c.quit().unwrap();
    assert!(child.wait().unwrap().success());

    let after = image.bytes();
    assert_eq!(after.len(), before.len());
    assert!(after[..440] == before[..440] && after[512..(FLOOR + 9) as usize * 512] == before[512..(FLOOR + 9) as usize * 512]);
    assert_eq!(after[440..444], [0x0d, 0x0c, 0x0b, 0x0a]);
    assert_eq!(after[446..510], layout.table_fields()[4..]);
    let at = (FLOOR + 11) as usize * 512;
    assert!(after[at..at + data.len()] == data[..]);
}

#[test]
fn a_cut_message_or_stream_ends_the_program_with_nothing_written() {
    let image = Image::new("cut");
    let before = image.bytes();
    // closed between messages: a normal end
    let (mut child, mut c) = start(&image.0);
    c.identify().unwrap();
    drop(c);
    assert!(child.wait().unwrap().success());
    // closed inside one, or bytes that aren't one
    for bytes in [&b"GRW\x01\x06\x00\x02\x00\x00abc"[..], b"not the protocol at all"] {
        let (mut child, c) = start(&image.0);
        let mut pipe = c.into_stream();
        pipe.write_all(bytes).unwrap();
        drop(pipe.0);
        assert!(!child.wait().unwrap().success());
    }
    assert!(image.bytes() == before);
}

#[test]
fn the_program_refuses_what_isnt_a_disk() {
    for path in ["/nonexistent", "/dev/null", "/"] {
        let (mut child, c) = start(Path::new(path));
        drop(c);
        assert!(!child.wait().unwrap().success(), "{path}");
    }
}

#[test]
fn the_program_passes_the_facts_on_as_the_file_holds_them_now() {
    let image = Image::new("facts");
    let facts = image.0.with_extension("facts");
    let _ = std::fs::remove_file(&facts);
    let ask = |args: &[&std::ffi::OsStr]| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_glassine-readerwrite"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let pipe = Pipe(child.stdin.take().unwrap(), child.stdout.take().unwrap());
        (child, Client::new(pipe))
    };
    let (mut child, mut c) = ask(&[image.0.as_os_str()]);
    assert_eq!(c.facts().unwrap_err().kind, ErrorKind::Refused);
    drop(c);
    child.wait().unwrap();

    let (mut child, mut c) = ask(&["--facts".as_ref(), facts.as_os_str(), image.0.as_os_str()]);
    assert_eq!(c.facts().unwrap_err().kind, ErrorKind::Failed);
    for text in [&b"battery=50\n"[..], b"battery=51\n"] {
        std::fs::write(&facts, text).unwrap();
        assert_eq!(c.facts().unwrap(), text);
    }
    std::fs::write(&facts, vec![b'x'; 4096]).unwrap();
    assert_eq!(c.facts().unwrap().len(), 4096);
    std::fs::write(&facts, vec![b'x'; 4097]).unwrap();
    assert_eq!(c.facts().unwrap_err().kind, ErrorKind::Failed);
    c.quit().unwrap();
    assert!(child.wait().unwrap().success());
    let _ = std::fs::remove_file(&facts);
}

#[test]
fn a_wrong_command_line_is_refused() {
    for args in [&[][..], &["a", "b"], &["--ffs"], &["--idle", "5", "x"], &["--ffs", "d", "--idle", "0", "x"]] {
        let status = Command::new(env!("CARGO_BIN_EXE_glassine-readerwrite"))
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(64), "{args:?}");
    }
}
