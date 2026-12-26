// SPDX-License-Identifier: GPL-2.0-or-later
//! `glassine-readerwrite DEVICE`: answers requests on stdin and stdout until
//! told to quit or the stream ends.

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    use glassine_installer_readerwrite::{Server, disk::FileDisk};
    use std::io::{BufWriter, stdin, stdout};
    use std::process::ExitCode;

    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [device] = &args[..] else {
        eprintln!("usage: glassine-readerwrite DEVICE");
        return ExitCode::from(64);
    };
    let disk = match FileDisk::open(std::path::Path::new(device)) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("glassine-readerwrite: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut out = BufWriter::new(stdout().lock());
    match Server::new(disk).serve(&mut stdin().lock(), &mut out) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("glassine-readerwrite: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("glassine-readerwrite runs on Linux only");
    std::process::exit(1);
}
