// SPDX-License-Identifier: GPL-2.0-or-later
//! `glassine-install reader check|install|restore` (specs/007-reader-install):
//! an e-reader over USB, on Linux. The memory system is started from the boot
//! loader's memory if it isn't there; the core recognises the reader
//! (`reader_facts`) and installs or restores through the writer
//! (`reader_execute`); the backup and the record go into one private folder
//! (`reader_store`).
//!
//! Nothing printed holds a value that belongs to one unit (FR-008).

use super::install::DirSource;
use super::reader_store::ReaderFolder;
use super::{USAGE, opts};
use glassine_installer::artifacts::Artifacts;
use glassine_installer::reader_execute::{self as execute, BackupStore, Image, Journal, Stop};
use glassine_installer::reader_facts::{self as facts, Device, Recognised, Table};
use glassine_installer::table::ReadAt;
use glassine_installer_readerwrite::{Client, SECTOR};
use glassine_installer_usb as usb;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

/// How long the memory system may take to show up after `boot`.
const BOOT_WAIT: Duration = Duration::from_secs(90);
/// One transfer to the boot loader.
const LOADER_TIMEOUT: Duration = Duration::from_secs(30);
/// The boot loader's USB ids.
const LOADER: (u16, u16) = (0x18d1, 0x0d02);
/// The largest memory system image read into memory.
const LARGEST_RAM_IMAGE: u64 = 64 << 20;
/// What the person types before anything is erased.
const CONFIRM: &str = "ERASE";

pub trait Stream: Read + Write {}
impl<T: Read + Write> Stream for T {}

/// What became of the attempt to start the memory system.
pub enum Started {
    Yes,
    /// no reader in its boot loader mode is connected
    NoReader,
}

/// The way to the reader: USB, or a stand-in in tests.
pub trait Connect {
    /// The memory system, if it is connected.
    fn memory_system(&mut self) -> Result<Option<Box<dyn Stream>>, String>;
    /// Starts `image` from the boot loader's memory.
    fn start(&mut self, image: &[u8]) -> Result<Started, String>;
}

/// The person: what is shown, and what they type.
pub struct Console<'a> {
    pub out: &'a mut dyn Write,
    pub input: &'a mut dyn BufRead,
    pub terminal: bool,
}

impl Console<'_> {
    fn say(&mut self, text: &str) {
        // A closed output must not stop an installation half way.
        let _ = writeln!(self.out, "{text}");
        let _ = self.out.flush();
    }

    fn line(&mut self) -> Result<String, String> {
        let mut line = String::new();
        self.input.read_line(&mut line).map_err(|e| e.to_string())?;
        Ok(line.trim().to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Check,
    Install,
    Restore,
}

pub struct Job {
    pub command: Command,
    pub release: PathBuf,
    /// for install and restore
    pub backup: PathBuf,
    pub yes_erase: bool,
}

struct UsbConnect;

fn usb_error(e: usb::OpenError) -> String {
    match e {
        usb::OpenError::Permission(_) => format!("{e}: this computer has no access rule for the reader yet, so run the command with sudo"),
        usb::OpenError::Several(_) => "several devices in boot loader mode are connected: unplug all but the reader".into(),
        e => e.to_string(),
    }
}

impl Connect for UsbConnect {
    fn memory_system(&mut self) -> Result<Option<Box<dyn Stream>>, String> {
        let info = match usb::find_kind(usb::Kind::ReaderWrite) {
            Ok(info) => info,
            Err(usb::OpenError::NoDevice) => return Ok(None),
            Err(usb::OpenError::Several(_)) => return Err("two readers are connected: unplug one".into()),
            Err(e) => return Err(usb_error(e)),
        };
        let (mut t, _) = usb::open_kind(&info, usb::Kind::ReaderWrite).map_err(usb_error)?;
        t.set_timeout(usb::blocking::TIMEOUT);
        Ok(Some(Box::new(usb::blocking::BulkStream::new(t))))
    }

    fn start(&mut self, image: &[u8]) -> Result<Started, String> {
        let info = match usb::find_kind(usb::Kind::Fastboot) {
            Ok(info) => info,
            Err(usb::OpenError::NoDevice) => return Ok(Started::NoReader),
            Err(e) => return Err(usb_error(e)),
        };
        if (info.vendor_id(), info.product_id()) != LOADER {
            return Err(format!(
                "a device in another boot loader mode is connected (USB {:04x}:{:04x}, the reader is {:04x}:{:04x}): unplug it",
                info.vendor_id(),
                info.product_id(),
                LOADER.0,
                LOADER.1
            ));
        }
        let (mut t, _) = usb::open_kind(&info, usb::Kind::Fastboot).map_err(usb_error)?;
        t.set_timeout(LOADER_TIMEOUT);
        pollster::block_on(facts::start_memory_system(t, image)).map_err(|e| format!("the boot loader: {e}"))?;
        Ok(Started::Yes)
    }
}

/// The writer as a program on this computer, for trying the whole flow on a
/// file. Only in a build with the `stream-exec` feature; never touches USB.
#[cfg(feature = "stream-exec")]
mod exec {
    use super::{Connect, Started, Stream};
    use std::io::{self, Read, Write};
    use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

    pub struct Exec(pub Vec<String>);

    struct Program(Child, ChildStdin, ChildStdout);

    impl Read for Program {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.2.read(b)
        }
    }

    impl Write for Program {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.1.write(b)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.1.flush()
        }
    }

    impl Drop for Program {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    impl Connect for Exec {
        fn memory_system(&mut self) -> Result<Option<Box<dyn Stream>>, String> {
            let (program, args) = self.0.split_first().ok_or("--stream-exec names no program")?;
            let mut child = Command::new(program)
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .map_err(|e| format!("{program}: {e}"))?;
            let (input, output) = (child.stdin.take().expect("piped"), child.stdout.take().expect("piped"));
            Ok(Some(Box::new(Program(child, input, output))))
        }

        fn start(&mut self, _: &[u8]) -> Result<Started, String> {
            Ok(Started::NoReader)
        }
    }
}

pub(crate) fn reader_cmd(args: &[String]) -> Result<ExitCode, String> {
    let command = match args.first().map(String::as_str) {
        Some("check") => Command::Check,
        Some("install") => Command::Install,
        Some("restore") => Command::Restore,
        _ => return Err(format!("reader needs check, install or restore\n\n{USAGE}")),
    };
    let (flags, mut valued): (&[&str], Vec<&str>) = match command {
        Command::Check => (&[], vec!["--release-dir"]),
        _ => (&["--yes-erase"], vec!["--release-dir", "--backup"]),
    };
    if cfg!(feature = "stream-exec") {
        valued.push("--stream-exec");
    }
    let o = opts(&args[1..], flags, &valued)?;
    if !o.rest.is_empty() {
        return Err(format!("reader: unknown argument {}\n\n{USAGE}", o.rest[0]));
    }
    let need = |name: &str| o.one(name).map(PathBuf::from).ok_or(format!("reader needs {name} DIR\n\n{USAGE}"));
    let job = Job {
        command,
        release: need("--release-dir")?,
        backup: match command {
            Command::Check => PathBuf::new(),
            _ => need("--backup")?,
        },
        yes_erase: o.has("--yes-erase"),
    };
    #[allow(unused_mut)]
    let mut connect: Box<dyn Connect> = Box::new(UsbConnect);
    #[cfg(feature = "stream-exec")]
    if let Some(program) = o.one("--stream-exec") {
        connect = Box::new(exec::Exec(program.split_whitespace().map(String::from).collect()));
    }
    let stdin = io::stdin();
    let mut console = Console {
        terminal: stdin.is_terminal(),
        out: &mut io::stdout(),
        input: &mut stdin.lock(),
    };
    Ok(match run(&job, &mut *connect, &mut console, &facts::vision_3_hd_device()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(1)
        }
    })
}

const BOOT_LOADER_MODE: &str = "To reach the reader's boot loader mode:
  1. Switch the reader off and wait 10 seconds.
  2. Connect it with the cable.
  3. Hold the light button, then also hold power.
  4. Keep holding both until the Home light has gone on, off and on again.
If you let go too early, the maker's menu shows. Don't pick \"Wipe data\" or \"Recover the system\" there: both erase everything.
Then run the same command again.";

/// The release's file for `role`, open, with its size and hash checked
/// through that same handle.
fn release_file(release: &Path, role: &str, kind: &str) -> Result<(File, u64), String> {
    let artifacts = pollster::block_on(Artifacts::open(DirSource(release.to_path_buf())))?;
    let a = artifacts.artifact(role)?;
    if a.kind.as_deref() != Some(kind) {
        return Err(format!("the release's {role} isn't of kind {kind}: not a release for this reader"));
    }
    let path = release.join(&a.file);
    let fail = |e: io::Error| format!("{role} ({}): {e}", path.display());
    let mut file = File::open(&path).map_err(fail)?;
    let size = file.metadata().map_err(fail)?.len();
    if size != a.size {
        return Err(format!(
            "{role} ({}) is {size} bytes, the release states {}: not the release's file",
            path.display(),
            a.size
        ));
    }
    let mut hash = Sha256::new();
    let mut b = vec![0; 1 << 20];
    loop {
        match file.read(&mut b).map_err(fail)? {
            0 => break,
            n => hash.update(&b[..n]),
        }
    }
    let found: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if found != a.sha256 {
        return Err(format!(
            "{role} ({}) doesn't have the release's SHA-256: not the release's file",
            path.display()
        ));
    }
    Ok((file, size))
}

enum Content {
    File(File, u64),
    Zeros(u64),
}

impl ReadAt for Content {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        match self {
            Content::File(f, _) => f.read_exact_at(buf, offset).map_err(|e| format!("an image of the release can't be read: {e}")),
            Content::Zeros(_) => {
                buf.fill(0);
                Ok(())
            }
        }
    }
}

impl Image for Content {
    fn size(&self) -> u64 {
        match self {
            Content::File(_, n) | Content::Zeros(n) => *n,
        }
    }
}

/// boot, trial, system, data: all checked, and each fits its partition.
fn images(release: &Path, device: &Device, sectors: u64) -> Result<[Content; 4], String> {
    let kernel = || release_file(release, "kernel", "raw-image").map(|(f, n)| Content::File(f, n));
    let (base, size) = release_file(release, "base", "btrfs-pool-image")?;
    let images = [kernel()?, kernel()?, Content::File(base, size), Content::Zeros(device.data_zeros)];
    let layout = (device.setup)(sectors).layout;
    for (i, (image, p)) in images.iter().zip(&layout.partitions).enumerate() {
        if image.size() == 0 || image.size() > p.sectors * SECTOR {
            return Err(format!("the release's image for partition {} is empty or doesn't fit it", i + 1));
        }
    }
    Ok(images)
}

/// The writer of a connected memory system, starting it if needed.
fn reach(job: &Job, connect: &mut dyn Connect, console: &mut Console) -> Result<Client<Box<dyn Stream>>, String> {
    if let Some(stream) = connect.memory_system()? {
        console.say("The memory system is running on the reader.");
        return Ok(Client::new(stream));
    }
    let (mut file, size) = release_file(&job.release, "ram-environment", "raw-image")?;
    if size > LARGEST_RAM_IMAGE {
        return Err("the release's memory system image is too large".into());
    }
    let mut image = vec![];
    io::Seek::rewind(&mut file)
        .and_then(|_| file.read_to_end(&mut image))
        .map_err(|e| format!("the memory system's image: {e}"))?;
    if let Started::NoReader = connect.start(&image)? {
        return Err(format!("No reader is connected.\n{BOOT_LOADER_MODE}"));
    }
    console.say("Starting the memory system on the reader (nothing on its storage changes)...");
    let deadline = Instant::now() + BOOT_WAIT;
    let mut last = String::new();
    loop {
        match connect.memory_system() {
            Ok(Some(stream)) => return Ok(Client::new(stream)),
            Ok(None) => {}
            Err(e) => last = format!(" ({e})"),
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "the memory system didn't show up within {} seconds{last}. Nothing was written. Hold power for 20 seconds, then try again.\n{BOOT_LOADER_MODE}",
                BOOT_WAIT.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn facts_of(client: &mut Client<Box<dyn Stream>>) -> Result<Vec<u8>, String> {
    let fail = |e| format!("the reader: {e}. Hold power for 20 seconds, put it into boot loader mode again and run the same command");
    // the first request of a connection
    client.identify().map_err(fail)?;
    client.facts().map_err(fail)
}

/// Restarts the reader normally; says so, or how to do it by hand.
fn restart(client: &mut Client<Box<dyn Stream>>, console: &mut Console) {
    match client.quit() {
        Ok(()) => console.say("The reader restarts normally."),
        Err(_) => console.say("The reader didn't answer. Hold its power button for 20 seconds to restart it."),
    }
}

/// Lines of progress, at every tenth of each part.
fn progress<'a>(console: &'a mut Console<'_>) -> impl FnMut(&str, u64, u64) {
    let mut shown = (String::new(), 0);
    move |what, done, total| {
        let tenth = (done.saturating_mul(10) / total.max(1)).min(10);
        if shown.0 != what || tenth > shown.1 {
            shown = (what.to_string(), tenth);
            console.say(&format!("  {what}: {}% of {} MiB", tenth * 10, total.div_ceil(1 << 20)));
        }
    }
}

fn recognised(console: &mut Console, device: &Device, r: &Recognised) {
    let power = match r.charging {
        Some(true) => ", charging",
        Some(false) => ", not charging",
        None => "",
    };
    console.say(&format!(
        "Recognised: {}, storage {} MiB, battery {}%{power}.",
        device.model,
        (r.sectors * SECTOR) >> 20,
        r.battery
    ));
    if r.table == Table::Ours {
        console.say("The storage already has GlassineOS's partitions. Finishing an installation or installing anew needs the folder with the backup of the maker's system.");
    }
}

fn plan(console: &mut Console, sectors: u64, backup: Option<&Path>) {
    let size = (sectors * SECTOR).div_ceil(1 << 20);
    let place = backup.map_or("the folder you name with --backup".to_string(), |p| p.display().to_string());
    console.say(&format!(
        "
What the installation does:
  - GlassineOS takes the whole device: the maker's system, and the books and settings on the reader, go.
  - From the first write until the new partition table is written, the maker's system may no longer start completely.
  - Parts of the old books and settings can stay readable, with the right tools, in space GlassineOS hasn't used yet: the installation doesn't overwrite all of it.
  - Kept, and never written: the boot loader, the serial number, the hardware description, the panel's waveform and its voltage (everything before sector 38912).
  - Backed up first: the whole storage, {size} MiB, read twice and compared, into {place}. Keep that folder private: it holds the reader's serial number and your books.
  - Then written and read back, in this order: the data, system, trial and boot partitions, and last the partition table.
  - It takes a while, mostly the backup. Leave the reader connected.
"
    ));
}

fn plan_again(console: &mut Console, backup: &Path) {
    console.say(&format!(
        "
GlassineOS is already installed on this reader. What a new installation does:
  - The installed GlassineOS goes, with everything saved in it: books, settings and Wi-Fi passwords.
  - Kept, and never written: the boot loader, the serial number, the hardware description, the panel's waveform and its voltage.
  - The backup in {} stays as it is: it holds the maker's system. What is on the reader now isn't backed up.
  - Written and read back, in this order: the data, system, trial and boot partitions, and last the partition table.
",
        backup.display()
    ));
}

/// Whether the person wants it: the word typed on a terminal, or `--yes-erase`.
fn confirmed(job: &Job, console: &mut Console) -> Result<bool, String> {
    if job.yes_erase {
        return Ok(true);
    }
    if !console.terminal {
        console.say("This needs a terminal to type the confirmation into (or --yes-erase).");
        return Ok(false);
    }
    console.say(&format!("Type {CONFIRM} to erase the reader and go on:"));
    Ok(console.line()? == CONFIRM)
}

/// The folder of this reader's backup: a new one, or an earlier run's.
fn folder(path: &Path) -> Result<ReaderFolder, String> {
    match path.join("backup.img").symlink_metadata() {
        Ok(_) => ReaderFolder::open(path),
        Err(_) => ReaderFolder::create(path),
    }
}

pub fn run(job: &Job, connect: &mut dyn Connect, console: &mut Console, device: &Device) -> Result<(), String> {
    let mut client = reach(job, connect, console)?;
    let text = facts_of(&mut client)?;
    match job.command {
        Command::Check => check(job, &mut client, &text, console, device),
        Command::Install => install(job, &mut client, &text, console, device),
        Command::Restore => restore(job, &mut client, &text, console, device),
    }
}

/// Says why, restarts the reader and passes the reason on.
fn refuse(client: &mut Client<Box<dyn Stream>>, console: &mut Console, why: String) -> String {
    restart(client, console);
    format!("{why}\nNothing was written to the reader.")
}

fn check(job: &Job, client: &mut Client<Box<dyn Stream>>, text: &[u8], console: &mut Console, device: &Device) -> Result<(), String> {
    let found = facts::recognise(client, text, device).and_then(|r| images(&job.release, device, r.sectors).map(|_| r));
    let r = match found {
        Ok(r) => r,
        Err(e) => return Err(refuse(client, console, e)),
    };
    recognised(console, device, &r);
    plan(console, r.sectors, None);
    console.say("This was a check: nothing was written.");
    if console.terminal {
        console.say("Type r and press Enter to restart the reader normally, or just press Enter to leave it ready for the installation:");
        if console.line()? == "r" {
            restart(client, console);
            return Ok(());
        }
    }
    console.say("The memory system stays on the reader. It restarts normally after 30 minutes without the installer, or when you hold power for 20 seconds.");
    Ok(())
}

fn install(job: &Job, client: &mut Client<Box<dyn Stream>>, text: &[u8], console: &mut Console, device: &Device) -> Result<(), String> {
    const NOTHING: &str = "Nothing was written to the reader. Run the same command again; an unfinished backup is taken again.";
    let found = facts::recognise(client, text, device).and_then(|r| images(&job.release, device, r.sectors).map(|i| (r, i)));
    let (r, mut images) = match found {
        Ok(f) => f,
        Err(e) => return Err(refuse(client, console, e)),
    };
    recognised(console, device, &r);
    if r.table == Table::Ours && !job.backup.join("record.json").exists() {
        let why = "the storage already has GlassineOS's partitions, and this --backup folder has no record of that installation. Give the folder that holds the backup of the maker's system".to_string();
        return Err(refuse(client, console, why));
    }
    let setup = (device.setup)(r.sectors);
    let mut folder = folder(&job.backup).map_err(|e| refuse(client, console, e))?;
    let (store, journal) = folder.parts();

    let taken = store.manifest().map_err(|e| format!("{e}\n{NOTHING}"))?.is_some();
    console.say(match taken {
        true => "Checking the backup taken before...",
        false => "Backing up the whole storage...",
    });
    let backup = {
        let mut shown = progress(console);
        match taken {
            true => execute::reopen_backup(store, setup.chunk),
            false => execute::take_backup(client, store, setup.floor, setup.chunk, &mut shown),
        }
    };
    let backup = backup.map_err(|e| format!("{e}\n{NOTHING}"))?;
    console.say(&format!("The backup in {} is complete and verified.", job.backup.display()));

    let finished = journal.load()?.is_some_and(|r| r.finished && !r.restoring);
    let again = finished && r.table == Table::Ours;
    match again {
        true => plan_again(console, &job.backup),
        false => plan(console, r.sectors, Some(&job.backup)),
    }
    if !confirmed(job, console)? {
        restart(client, console);
        return Err("Not confirmed: nothing was written to the reader.".into());
    }
    let [boot, trial, system, data] = &mut images;
    let result = execute::install(
        client,
        journal,
        &backup,
        &setup,
        &mut [boot, trial, system, data],
        again,
        &mut progress(console),
    );
    if let Err(stop) = result {
        let begun = journal.load().ok().flatten().is_none_or(|r| r.begun || r.restoring);
        return Err(format!("{stop}\n{}", install_stopped(&stop, begun, &job.backup)));
    }
    console.say("The storage is written and verified: every part was read back and matched.");
    restart(client, console);
    console.say(&format!(
        "On its first start GlassineOS prepares itself; a second restart is normal. This program can't see whether it comes up.
If nothing appears after 5 minutes, hold power for 20 seconds. The boot loader mode (light button and power) always works.
From there, `reader restore` with {} puts the maker's system back. `reader install` with that folder installs anew.",
        job.backup.display()
    ));
    Ok(())
}

fn install_stopped(stop: &Stop, begun: bool, backup: &Path) -> String {
    let mut text = match begun {
        true => format!(
            "The installation isn't finished. Put the reader into boot loader mode (hold power for 20 seconds first) and run the same command again with --backup {}: it goes on where it stopped. `reader restore` with that folder puts the maker's system back.",
            backup.display()
        ),
        false => "Nothing was written to the reader. Keep the backup folder, and run the same command again.".into(),
    };
    if matches!(stop, Stop::ReadBack(_)) {
        text.push_str(" If the same part reads back otherwise again, stop: the storage may be failing.");
    }
    text
}

fn restore(job: &Job, client: &mut Client<Box<dyn Stream>>, text: &[u8], console: &mut Console, device: &Device) -> Result<(), String> {
    let (_, sectors) = match facts::recognise_loosely(client, text, device) {
        Ok(f) => f,
        Err(e) => return Err(refuse(client, console, e)),
    };
    let chunk = (device.setup)(sectors).chunk;
    let mut folder = ReaderFolder::open(&job.backup).map_err(|e| refuse(client, console, e))?;
    let (store, journal) = folder.parts();
    console.say("Checking the backup...");
    let backup = execute::reopen_backup(store, chunk).map_err(|e| refuse(client, console, e.to_string()))?;
    console.say(&format!(
        "
What the restore does:
  - Everything after the protected area (from sector 38912 on) is written back from {}, then the maker's partition table.
  - What is on the reader now, GlassineOS and everything saved in it, goes.
  - The boot loader, serial number, waveform and voltage are never written.
",
        job.backup.display()
    ));
    if !confirmed(job, console)? {
        restart(client, console);
        return Err("Not confirmed: nothing was written to the reader.".into());
    }
    let result = execute::restore(client, journal, store, &backup, chunk, &mut progress(console));
    if let Err(stop) = result {
        let begun = journal.load().ok().flatten().is_none_or(|r| r.restoring);
        let next = match begun {
            true => {
                "The restore isn't finished. Put the reader into boot loader mode (hold power for 20 seconds first) and run the same restore again. Until it has run to its end, no installation starts."
            }
            false => "Nothing was written to the reader.",
        };
        return Err(format!("{stop}\n{next}"));
    }
    console.say("The backup is written back and verified: every part was read back and matched.");
    restart(client, console);
    console.say("The reader should now start the maker's system. This program can't see whether it does.");
    Ok(())
}

#[cfg(test)]
#[path = "reader_tests.rs"]
mod tests;
