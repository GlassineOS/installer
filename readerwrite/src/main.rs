// SPDX-License-Identifier: GPL-2.0-or-later
//! `glassine-readerwrite`: the writer of an e-reader's memory system. With
//! `--ffs` it answers over USB (FunctionFS), without it over stdin and stdout
//! until told to quit or the stream ends (tests, emulator).

#[cfg(target_os = "linux")]
const USAGE: &str = "usage: glassine-readerwrite [--ffs DIR [--ready FILE] [--idle SECONDS]] [--facts FILE] DEVICE";

/// The idle time of the USB transport.
#[cfg(target_os = "linux")]
const IDLE: u64 = 1800;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    use glassine_installer_readerwrite::{Server, disk::FileDisk, ffs};
    use std::ffi::OsString;
    use std::io::{BufWriter, stdin, stdout};
    use std::path::PathBuf;
    use std::process::ExitCode;
    use std::time::Duration;

    let (mut ffs_dir, mut ready, mut idle, mut facts, mut device) = (None, None, None, None, None::<OsString>);
    let mut args = std::env::args_os().skip(1);
    let mut usage = false;
    while let Some(a) = args.next() {
        let mut value = || args.next().map(PathBuf::from);
        match a.to_str() {
            Some("--ffs") if ffs_dir.is_none() => ffs_dir = value().or_else(|| fail(&mut usage)),
            Some("--ready") if ready.is_none() => ready = value().or_else(|| fail(&mut usage)),
            Some("--facts") if facts.is_none() => facts = value().or_else(|| fail(&mut usage)),
            Some("--idle") if idle.is_none() => {
                idle = value()
                    .and_then(|v| v.to_str()?.parse::<u64>().ok())
                    .filter(|&s| s > 0)
                    .or_else(|| fail(&mut usage))
            }
            Some(s) if s.starts_with("--") => usage = true,
            _ if device.is_none() => device = Some(a),
            _ => usage = true,
        }
    }
    let Some(device) = device
        .map(PathBuf::from)
        .filter(|_| !usage && (ffs_dir.is_some() || (ready.is_none() && idle.is_none())))
    else {
        eprintln!("{USAGE}");
        return ExitCode::from(64);
    };
    let fail = |e: String| {
        eprintln!("glassine-readerwrite: {e}");
        ExitCode::FAILURE
    };
    // The storage is looked at first: without it there is nothing to serve.
    let disk = match FileDisk::open(&device) {
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    if let Some(dir) = ffs_dir {
        drop(disk);
        let idle = Duration::from_secs(idle.unwrap_or(IDLE));
        return match ffs::serve(&dir, ready.as_deref(), idle, || FileDisk::open(&device), facts) {
            Ok(ffs::End::Quit) => ExitCode::SUCCESS,
            Ok(ffs::End::Idle) => {
                eprintln!("glassine-readerwrite: nothing asked for {} s", idle.as_secs());
                ExitCode::from(3)
            }
            Err(e) => fail(e),
        };
    }
    let mut out = BufWriter::new(stdout().lock());
    match Server::new(disk).with_facts(facts).serve(&mut stdin().lock(), &mut out) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(e.to_string()),
    }
}

/// Notes that an option lacks its value.
#[cfg(target_os = "linux")]
fn fail<T>(usage: &mut bool) -> Option<T> {
    *usage = true;
    None
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("glassine-readerwrite runs on Linux only");
    std::process::exit(1);
}
