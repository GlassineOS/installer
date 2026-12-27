// SPDX-License-Identifier: GPL-2.0-or-later
//! The command line's flow against the real `glassine-readerwrite` program on
//! a file that stands for an invented reader's storage. No USB anywhere.

#[path = "../../core/tests/common/reader.rs"]
mod made;

use super::*;
use made::{DEVICE_SECTORS, facts, small_device, storage, waveform};
use std::cell::RefCell;
use std::io::Cursor;
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::rc::Rc;
use std::sync::OnceLock;

fn program() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        let status = std::process::Command::new(env!("CARGO"))
            .args(["build", "-q", "-p", "glassine-installer-readerwrite"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .status()
            .unwrap();
        assert!(status.success());
        // target/debug/deps/<this test> -> target/debug/
        let exe = std::env::current_exe().unwrap();
        exe.parent().unwrap().parent().unwrap().join("glassine-readerwrite")
    })
}

/// The messages' operations, as the writer numbers them.
const WRITE: u8 = 6;
const WRITE_TABLE: u8 = 8;

#[derive(Default)]
struct Sim {
    connected: bool,
    started: Vec<Vec<u8>>,
    /// the writer is killed when this many writes of the storage were sent
    cut: Option<usize>,
    writes: usize,
    ops: Vec<u8>,
}

struct Pipe {
    child: Child,
    input: ChildStdin,
    output: ChildStdout,
    sim: Rc<RefCell<Sim>>,
}

impl Read for Pipe {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.output.read(b)
    }
}

impl Write for Pipe {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if b.len() == 9 && b.starts_with(b"GRW\x01") {
            let mut sim = self.sim.borrow_mut();
            sim.ops.push(b[4]);
            if b[4] == WRITE || b[4] == WRITE_TABLE {
                sim.writes += 1;
                if sim.cut == Some(sim.writes) {
                    self.child.kill()?;
                    self.child.wait()?;
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
            }
        }
        self.input.write_all(b)?;
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.input.flush()
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct SimConnect {
    sim: Rc<RefCell<Sim>>,
    disk: PathBuf,
    facts: PathBuf,
    plugged: bool,
}

impl Connect for SimConnect {
    fn memory_system(&mut self) -> Result<Option<Box<dyn Stream>>, String> {
        if !self.sim.borrow().connected {
            return Ok(None);
        }
        let mut child = std::process::Command::new(program())
            .arg("--facts")
            .arg(&self.facts)
            .arg(&self.disk)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(Some(Box::new(Pipe {
            input: child.stdin.take().unwrap(),
            output: child.stdout.take().unwrap(),
            child,
            sim: self.sim.clone(),
        })))
    }

    fn start(&mut self, image: &[u8]) -> Result<Started, String> {
        if !self.plugged {
            return Ok(Started::NoReader);
        }
        let mut sim = self.sim.borrow_mut();
        sim.started.push(image.to_vec());
        sim.connected = true;
        Ok(Started::Yes)
    }
}

/// An invented reader, its release and a place for its backup.
struct Bench {
    root: PathBuf,
    before: Vec<u8>,
    sim: Rc<RefCell<Sim>>,
    plugged: bool,
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn hex_of(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|b| format!("{b:02x}")).collect()
}

fn kernel() -> Vec<u8> {
    (0..700_000u32).map(|i| (i % 241) as u8).collect()
}

fn base() -> Vec<u8> {
    (0..(3u32 << 20) + 100).map(|i| (i % 239) as u8).collect()
}

fn ram() -> Vec<u8> {
    let mut v = b"ANDROID!".to_vec();
    v.resize(8192, 9);
    v
}

impl Bench {
    fn new(name: &str) -> Bench {
        let root = std::env::temp_dir().join(format!("glassine-reader-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("release")).unwrap();
        let before = storage(&waveform(1, |_| {}));
        std::fs::write(root.join("disk"), &before).unwrap();
        std::fs::write(root.join("facts"), facts(&[])).unwrap();
        let mut roles = vec![];
        for (role, kind, data) in [
            ("base", "btrfs-pool-image", base()),
            ("kernel", "raw-image", kernel()),
            ("ram-environment", "raw-image", ram()),
        ] {
            std::fs::write(root.join("release").join(role), &data).unwrap();
            roles.push(format!(
                r#""{role}":{{"file":"{role}","kind":"{kind}","size":{},"sha256":"{}"}}"#,
                data.len(),
                hex_of(&data)
            ));
        }
        std::fs::write(
            root.join("release/release.json"),
            format!(r#"{{"release_format":1,"artifacts":{{{}}}}}"#, roles.join(",")),
        )
        .unwrap();
        Bench {
            root,
            before,
            sim: Rc::default(),
            plugged: true,
        }
    }

    fn disk(&self) -> Vec<u8> {
        std::fs::read(self.root.join("disk")).unwrap()
    }

    fn backup(&self) -> PathBuf {
        self.root.join("backup")
    }

    /// One run of the program: what it printed, and how it ended.
    fn run(&self, command: Command, typed: Option<&str>, yes_erase: bool) -> (String, Result<(), String>) {
        let job = Job {
            command,
            release: self.root.join("release"),
            backup: self.backup(),
            yes_erase,
        };
        let mut connect = SimConnect {
            sim: self.sim.clone(),
            disk: self.root.join("disk"),
            facts: self.root.join("facts"),
            plugged: self.plugged,
        };
        let mut out = vec![];
        let mut input = Cursor::new(typed.unwrap_or("").as_bytes().to_vec());
        let mut console = Console {
            out: &mut out,
            input: &mut input,
            terminal: typed.is_some(),
        };
        let result = run(&job, &mut connect, &mut console, &small_device());
        (String::from_utf8(out).unwrap(), result)
    }

    /// The disk holds the images and the new table, and the protected area as
    /// before.
    fn installed(&self) {
        let d = self.disk();
        let protected = 38912 * 512;
        assert!(d[512..protected] == self.before[512..protected], "the protected area changed");
        assert!(d[..440] == self.before[..440]);
        let layout = (small_device().setup)(DEVICE_SECTORS).layout;
        assert_eq!(d[446..510], layout.table_fields()[4..]);
        for (p, image) in layout.partitions.iter().zip([kernel(), kernel(), base(), vec![0; 1 << 20]]) {
            let at = p.start as usize * 512;
            assert!(d[at..at + image.len()] == image[..], "partition at {} is wrong", p.start);
        }
    }

    fn untouched(&self) {
        assert!(self.disk() == self.before, "the storage changed");
    }

    fn wrote_nothing(&self) -> bool {
        self.sim.borrow().writes == 0
    }
}

#[test]
fn check_starts_the_memory_system_and_writes_nothing() {
    let bench = Bench::new("check");
    let (out, result) = bench.run(Command::Check, None, false);
    result.unwrap();
    bench.untouched();
    assert!(bench.wrote_nothing() && !bench.backup().exists());
    assert_eq!(bench.sim.borrow().started, [ram()]);
    for says in [
        "Recognised: Tolino Vision 3 HD, storage 32 MiB, battery 80%, not charging.",
        "the maker's system, and the books and settings on the reader, go",
        "may no longer start completely",
        "can stay readable, with the right tools",
        "nothing was written",
    ] {
        assert!(out.contains(says), "{out}");
    }
    // connected already: nothing is started again; on a terminal, restart is offered
    let (out, result) = bench.run(Command::Check, Some("r\n"), false);
    result.unwrap();
    assert!(out.contains("restarts normally"), "{out}");
    assert_eq!(bench.sim.borrow().started.len(), 1);
    bench.untouched();
}

#[test]
fn without_a_reader_it_says_how_to_reach_the_boot_loader_mode() {
    let mut bench = Bench::new("none");
    bench.plugged = false;
    let (_, result) = bench.run(Command::Install, None, true);
    let e = result.unwrap_err();
    for says in ["No reader", "Hold the light button", "Home light", "Wipe data", "Recover the system"] {
        assert!(e.contains(says), "{e}");
    }
    bench.untouched();
    assert!(!bench.backup().exists());
}

#[test]
fn a_release_that_isnt_its_own_starts_and_writes_nothing() {
    for (role, command) in [("ram-environment", Command::Install), ("base", Command::Install), ("kernel", Command::Check)] {
        let bench = Bench::new(&format!("release-{role}"));
        let file = bench.root.join("release").join(role);
        let mut data = std::fs::read(&file).unwrap();
        data[100] ^= 1;
        std::fs::write(&file, data).unwrap();
        let (_, result) = bench.run(command, None, true);
        let e = result.unwrap_err();
        assert!(e.contains(role) && e.contains("not the release's file"), "{e}");
        assert_eq!(bench.sim.borrow().started.is_empty(), role == "ram-environment");
        bench.untouched();
        assert!(bench.wrote_nothing() && !bench.backup().exists());
    }
}

#[test]
fn a_reader_that_doesnt_fit_is_refused_and_restarted() {
    let bench = Bench::new("refused");
    std::fs::write(bench.root.join("facts"), facts(&[("battery", "12")])).unwrap();
    let (out, result) = bench.run(Command::Install, None, true);
    let e = result.unwrap_err();
    assert!(e.contains("found 12%") && e.contains("Nothing was written"), "{e}");
    assert!(out.contains("restarts normally"), "{out}");
    bench.untouched();
    assert!(!bench.backup().exists());
}

#[test]
fn without_the_word_nothing_is_written() {
    let bench = Bench::new("confirm");
    for typed in [None, Some("erase\n"), Some("\n")] {
        let (out, result) = bench.run(Command::Install, typed, false);
        let e = result.unwrap_err();
        assert!(e.contains("nothing was written"), "{e}\n{out}");
        bench.untouched();
        assert!(bench.wrote_nothing());
    }
    let (_, result) = bench.run(Command::Install, Some("ERASE\n"), false);
    result.unwrap();
    bench.installed();
}

/// The writer is killed at each write of the storage in turn; the same command
/// finishes, and restore puts the maker's storage back.
#[test]
fn an_installation_cut_at_any_write_is_finished_and_restored() {
    // data 1, system 4, trial 1, boot 1, the table
    let writes = 8;
    for cut in 1..=writes {
        let bench = Bench::new(&format!("cut-{cut}"));
        bench.sim.borrow_mut().cut = Some(cut);
        let (out, result) = bench.run(Command::Install, None, true);
        let e = result.unwrap_err();
        assert!(e.contains("isn't finished") && e.contains("run the same command again"), "{cut}: {e}\n{out}");
        assert_eq!(bench.sim.borrow().writes, cut);
        let last = if cut == writes { WRITE_TABLE } else { WRITE };
        assert_eq!(bench.sim.borrow().ops.last(), Some(&last));

        let (out, result) = bench.run(Command::Install, None, true);
        result.unwrap_or_else(|e| panic!("{cut}: {e}\n{out}"));
        assert!(out.contains("written and verified") && out.contains("Checking the backup"), "{out}");
        bench.installed();

        // a finished one: nothing more without the word, and with it a new one
        let before = bench.sim.borrow().writes;
        let (out, result) = bench.run(Command::Install, Some("no\n"), false);
        assert!(result.is_err() && out.contains("already installed") && out.contains("isn't backed up"), "{out}");
        assert_eq!(bench.sim.borrow().writes, before);
        let (out, result) = bench.run(Command::Install, Some("ERASE\n"), false);
        result.unwrap_or_else(|e| panic!("{cut}: {e}\n{out}"));
        assert_eq!(bench.sim.borrow().writes, before + writes);
        bench.installed();

        // restore, cut and run again
        let next = bench.sim.borrow().writes + 2;
        bench.sim.borrow_mut().cut = Some(next);
        let (_, result) = bench.run(Command::Restore, None, true);
        let e = result.unwrap_err();
        assert!(e.contains("restore isn't finished"), "{e}");
        let (_, result) = bench.run(Command::Install, None, true);
        assert!(result.unwrap_err().contains("restore"));
        let (out, result) = bench.run(Command::Restore, Some("ERASE\n"), false);
        result.unwrap_or_else(|e| panic!("{cut}: {e}\n{out}"));
        assert!(out.contains("written back and verified"), "{out}");
        bench.untouched();
        assert!(!bench.backup().join("record.json").exists());
    }
}

#[test]
fn restore_needs_a_backup_and_the_word() {
    let bench = Bench::new("restore");
    let (_, result) = bench.run(Command::Restore, None, true);
    assert!(result.unwrap_err().contains("Nothing was written"));
    bench.run(Command::Install, None, true).1.unwrap();
    let before = bench.disk();
    let (_, result) = bench.run(Command::Restore, Some("no\n"), false);
    assert!(result.unwrap_err().contains("nothing was written"));
    assert!(bench.disk() == before);
}
