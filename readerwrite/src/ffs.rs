// SPDX-License-Identifier: GPL-2.0-or-later
//! The stream over USB, through one FunctionFS interface: class ff/47/57,
//! one bulk OUT endpoint (`ep1`) and one bulk IN endpoint (`ep2`).
//!
//! Each computer gets a new [`Server`] over a newly opened storage, so a
//! computer that goes away leaves it read-only. That is the lifecycle in
//! [`run`], over [`Endpoints`] (a fake one in tests). A blocking read or write
//! of an endpoint runs in a thread of its own, which a signal interrupts when
//! the interface is disabled or nothing is asked for too long.

use crate::disk::Disk;
use crate::{Server, USB_CLASS, USB_PROTOCOL, USB_SUBCLASS};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::thread::JoinHandleExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// The most one read or write of an endpoint takes: the i.MX USB controllers'
/// driver (chipidea) refuses a longer one ("request length too big").
const CHUNK: usize = 16 << 10;
/// How often a cancel is repeated: a signal that arrives before the thread is
/// in its call does nothing.
const CANCEL_EVERY: Duration = Duration::from_millis(20);
/// The wait between one computer's end and the next one's start.
const PAUSE: Duration = Duration::from_millis(100);
/// How long a wait lasts when only an event can end it.
const FOREVER: Duration = Duration::from_secs(3600);

/// What a thread is asked to do with an endpoint.
#[derive(Debug, PartialEq, Eq)]
pub enum Op {
    /// Read at most this many bytes of `ep1`.
    Read(usize),
    /// Write these bytes to `ep2`.
    Write(Vec<u8>),
}

#[derive(Debug)]
pub enum Msg {
    /// The computer configured the interface.
    Enable,
    /// It is gone, or configures it anew.
    Disable,
    /// The end of the one operation submitted.
    Read(io::Result<Vec<u8>>),
    Wrote(io::Result<usize>),
    /// `ep0` failed: nothing more can be served.
    Broken(String),
}

/// What [`run`] works with: the events of `ep0` and one operation at a time on
/// `ep1` or `ep2`.
pub trait Endpoints {
    /// The next message, or `None` when `wait` passes first.
    fn next(&mut self, wait: Duration) -> Option<Msg>;
    fn submit(&mut self, op: Op);
    /// Interrupts the submitted operation. Its message still comes; asked
    /// again until it does.
    fn cancel(&mut self);
}

/// How the serving ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Quit,
    Idle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// The computer is gone.
    Gone,
    Idle,
    Broken,
}

struct Link<'a, E> {
    ep: &'a mut E,
    enabled: bool,
    /// when the last request came in, or the serving began
    last: Instant,
    idle: Duration,
    stop: Option<Stop>,
    broken: Option<String>,
}

impl<E: Endpoints> Link<'_, E> {
    fn event(&mut self, m: Msg) {
        match m {
            Msg::Enable => self.enabled = true,
            Msg::Disable => self.enabled = false,
            Msg::Broken(e) => {
                self.broken = Some(e);
                self.stop = Some(Stop::Broken);
            }
            // the end of an operation that was given up
            Msg::Read(_) | Msg::Wrote(_) => {}
        }
    }

    fn left(&self) -> Duration {
        self.idle.saturating_sub(self.last.elapsed())
    }

    /// An event during a session: whether the computer of it is still there.
    /// An enable while enabled is another computer too: on `SET_INTERFACE` the
    /// kernel posts only that, and a waiting disable can be dropped for it.
    fn during(&mut self, m: Msg) {
        if matches!(m, Msg::Disable) || (matches!(m, Msg::Enable) && self.enabled) {
            self.stop.get_or_insert(Stop::Gone);
        }
        self.event(m);
    }

    /// Takes the events that are waiting. A disable among them ends the
    /// session, even if an enable followed: that is another computer.
    fn drain(&mut self) {
        while let Some(m) = self.ep.next(Duration::ZERO) {
            self.during(m);
        }
    }

    /// Submits `op` and waits for its end, or gives it up.
    fn operate(&mut self, op: Op) -> Result<Msg, Stop> {
        self.drain();
        if let Some(s) = self.stop {
            return Err(s);
        }
        self.ep.submit(op);
        loop {
            let left = self.left();
            let got = self.ep.next(left.min(FOREVER));
            match got {
                Some(m @ (Msg::Read(_) | Msg::Wrote(_))) => return Ok(m),
                Some(m) => self.during(m),
                None if self.left().is_zero() => self.stop = Some(Stop::Idle),
                None => {}
            }
            if let Some(s) = self.stop {
                self.give_up();
                return Err(s);
            }
        }
    }

    /// A transfer that failed while the computer was there is said: it is
    /// taken for a computer that is gone, which waits for its answer in vain.
    fn failed(&self, r: &Result<Msg, Stop>) {
        if let Ok(Msg::Read(Err(e)) | Msg::Wrote(Err(e))) = r
            // the kernel's word for a computer that let go
            && e.raw_os_error() != Some(libc::ESHUTDOWN)
        {
            eprintln!("glassine-readerwrite: a USB transfer failed: {e}");
        }
    }

    /// Interrupts the operation until its end arrives.
    fn give_up(&mut self) {
        loop {
            self.ep.cancel();
            match self.ep.next(CANCEL_EVERY) {
                Some(Msg::Read(_) | Msg::Wrote(_)) => return,
                Some(m) => self.event(m),
                None => {}
            }
        }
    }

    /// Waits for a computer.
    fn connected(&mut self) -> Result<(), Stop> {
        loop {
            self.drain();
            if self.stop == Some(Stop::Broken) {
                return Err(Stop::Broken);
            }
            if self.left().is_zero() {
                self.stop = Some(Stop::Idle);
                return Err(Stop::Idle);
            }
            if self.enabled {
                self.stop = None;
                return Ok(());
            }
            let left = self.left();
            if let Some(m) = self.ep.next(left.min(FOREVER)) {
                self.event(m);
            }
        }
    }
}

fn gone() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "the computer is gone")
}

impl<E: Endpoints> Read for Link<'_, E> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let want = buf.len().min(CHUNK);
        if want == 0 {
            return Ok(0);
        }
        loop {
            match self.operate(Op::Read(want)) {
                // a zero-length packet says nothing
                Ok(Msg::Read(Ok(b))) if b.is_empty() => {}
                Ok(Msg::Read(Ok(b))) => {
                    let n = b.len().min(buf.len());
                    buf[..n].copy_from_slice(&b[..n]);
                    return Ok(n);
                }
                r => {
                    self.failed(&r);
                    self.stop.get_or_insert(Stop::Gone);
                    return Err(gone());
                }
            }
        }
    }
}

impl<E: Endpoints> Write for Link<'_, E> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        match self.operate(Op::Write(buf[..buf.len().min(CHUNK)].to_vec())) {
            Ok(Msg::Wrote(Ok(n))) if n > 0 => Ok(n),
            r => {
                self.failed(&r);
                self.stop.get_or_insert(Stop::Gone);
                Err(gone())
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Serves computer after computer until one says quit, or none asks anything
/// for `idle`. `open` gives the storage anew for each.
pub fn run<E: Endpoints, D: Disk>(
    ep: &mut E,
    idle: Duration,
    mut open: impl FnMut() -> Result<D, String>,
    facts: Option<PathBuf>,
    floor: u64,
) -> Result<End, String> {
    let mut link = Link {
        ep,
        enabled: false,
        last: Instant::now(),
        idle,
        stop: None,
        broken: None,
    };
    loop {
        if link.connected().is_ok() {
            // New: locked, and the storage open for reading only.
            let mut server = Server::with_floor(open()?, floor).with_facts(facts.clone());
            // The message is taken whole first, so that the reply can be
            // written through the same link.
            while let Some(request) = take_message(&mut link) {
                let mut reply = vec![];
                let served = server.serve_one(&mut &request[..], &mut reply);
                // the time a long request took isn't the computer's idle time
                link.last = Instant::now();
                let sent = link.write_all(&reply).is_ok();
                match served {
                    Ok(false) if sent => return Ok(End::Quit),
                    Ok(true) if sent => {}
                    // a broken stream or a lost computer
                    _ => break,
                }
            }
        }
        match link.stop {
            Some(Stop::Idle) => return Ok(End::Idle),
            Some(Stop::Broken) => return Err(link.broken.take().unwrap_or_default()),
            Some(Stop::Gone) | None => link.stop = None,
        }
        // never a busy loop, whatever keeps failing
        if let Some(m) = link.ep.next(PAUSE) {
            link.event(m);
        }
    }
}

/// One message's bytes. A head that isn't the protocol's is taken alone, for
/// the server to refuse.
fn take_message<E: Endpoints>(link: &mut Link<'_, E>) -> Option<Vec<u8>> {
    let mut head = [0u8; 9];
    link.read_exact(&mut head).ok()?;
    let mut message = head.to_vec();
    let len = u32::from_le_bytes([head[5], head[6], head[7], head[8]]) as usize;
    if head[..4] == crate::proto::MAGIC && len <= crate::proto::MAX_BODY {
        message.resize(9 + len, 0);
        link.read_exact(&mut message[9..]).ok()?;
    }
    link.last = Instant::now();
    Some(message)
}

const FUNCTIONFS_DESCRIPTORS_MAGIC_V2: u32 = 3;
const FUNCTIONFS_STRINGS_MAGIC: u32 = 2;
const HAS_FS_DESC: u32 = 1;
const HAS_HS_DESC: u32 = 2;
const HAS_MS_OS_DESC: u32 = 8;
const INTERFACE_NAME: &[u8] = b"GlassineOS e-reader installer";

/// The descriptors written to `ep0`: full speed, high speed and the Microsoft
/// OS descriptor that lets Windows bind WinUSB by itself.
pub fn descriptors() -> Vec<u8> {
    let speed = |packet: u16| {
        // interface: 2 endpoints, the class, subclass and protocol, string 1
        let mut d = vec![9, 4, 0, 0, 2, USB_CLASS, USB_SUBCLASS, USB_PROTOCOL, 1];
        // ep1 OUT, ep2 IN, both bulk
        for address in [0x01u8, 0x82] {
            d.extend([7, 5, address, 2]);
            d.extend(packet.to_le_bytes());
            d.push(0);
        }
        d
    };
    // usb_os_desc_header (11 bytes) and one extended compat ID (24)
    let mut os = vec![0u8];
    os.extend(35u32.to_le_bytes());
    os.extend(1u16.to_le_bytes());
    os.extend(4u16.to_le_bytes());
    os.extend([1, 0]);
    os.extend([0, 1]);
    os.extend(b"WINUSB\0\0");
    os.extend([0; 14]);
    let mut body = vec![];
    // the counts: full speed, high speed, OS descriptors
    for count in [3u32, 3, 1] {
        body.extend(count.to_le_bytes());
    }
    body.extend(speed(64));
    body.extend(speed(512));
    body.extend(os);
    let mut d = vec![];
    d.extend(FUNCTIONFS_DESCRIPTORS_MAGIC_V2.to_le_bytes());
    d.extend((12 + body.len() as u32).to_le_bytes());
    d.extend((HAS_FS_DESC | HAS_HS_DESC | HAS_MS_OS_DESC).to_le_bytes());
    d.extend(body);
    d
}

/// The strings written to `ep0` after the descriptors.
pub fn strings() -> Vec<u8> {
    let mut lang = 0x0409u16.to_le_bytes().to_vec();
    lang.extend(INTERFACE_NAME);
    lang.push(0);
    let mut s = vec![];
    s.extend(FUNCTIONFS_STRINGS_MAGIC.to_le_bytes());
    s.extend((16 + lang.len() as u32).to_le_bytes());
    // one string, one language
    s.extend(1u32.to_le_bytes());
    s.extend(1u32.to_le_bytes());
    s.extend(lang);
    s
}

const EVENT: usize = 12;
const EVENT_UNBIND: u8 = 1;
const EVENT_ENABLE: u8 = 2;
const EVENT_DISABLE: u8 = 3;
const EVENT_SETUP: u8 = 4;

/// What one event of `ep0` means here.
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Enable,
    Disable,
    /// A control request of our own: there are none, so it is stalled, by
    /// using `ep0` against its direction.
    Setup {
        to_computer: bool,
    },
    Other,
}

pub fn event(e: &[u8; EVENT]) -> Event {
    match e[8] {
        EVENT_ENABLE => Event::Enable,
        EVENT_DISABLE | EVENT_UNBIND => Event::Disable,
        EVENT_SETUP => Event::Setup { to_computer: e[0] & 0x80 != 0 },
        _ => Event::Other,
    }
}

fn events(mut ep0: File, to: Sender<Msg>) {
    let mut b = [0u8; 4 * EVENT];
    loop {
        let n = match ep0.read(&mut b) {
            Ok(0) => {
                let _ = to.send(Msg::Broken("ep0 ended".into()));
                return;
            }
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                let _ = to.send(Msg::Broken(format!("ep0: {e}")));
                return;
            }
        };
        for e in b[..n].as_chunks::<EVENT>().0 {
            let m = match event(e) {
                Event::Enable => Msg::Enable,
                Event::Disable => Msg::Disable,
                Event::Setup { to_computer } => {
                    // SAFETY: a call of length 0 touches no memory.
                    unsafe {
                        if to_computer {
                            libc::read(ep0.as_raw_fd(), std::ptr::null_mut(), 0);
                        } else {
                            libc::write(ep0.as_raw_fd(), std::ptr::null(), 0);
                        }
                    }
                    continue;
                }
                Event::Other => continue,
            };
            if to.send(m).is_err() {
                return;
            }
        }
    }
}

/// One plain call, so that a signal ends it.
fn transfer(out: &File, inp: &File, op: Op) -> Msg {
    match op {
        Op::Read(n) => {
            let mut b = vec![0u8; n];
            // SAFETY: the buffer is as long as said.
            let r = unsafe { libc::read(out.as_raw_fd(), b.as_mut_ptr().cast(), n) };
            Msg::Read(match r {
                r if r < 0 => Err(io::Error::last_os_error()),
                r => {
                    b.truncate(r as usize);
                    Ok(b)
                }
            })
        }
        Op::Write(b) => {
            // SAFETY: the buffer is as long as said.
            let r = unsafe { libc::write(inp.as_raw_fd(), b.as_ptr().cast(), b.len()) };
            Msg::Wrote(if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r as usize) })
        }
    }
}

extern "C" fn nothing(_: libc::c_int) {}

/// The endpoints of a mounted FunctionFS instance.
struct Ffs {
    ops: Sender<Op>,
    messages: Receiver<Msg>,
    worker: libc::pthread_t,
    /// keeps the thread's handle, and so `worker`, valid
    _thread: std::thread::JoinHandle<()>,
}

impl Endpoints for Ffs {
    fn next(&mut self, wait: Duration) -> Option<Msg> {
        match self.messages.recv_timeout(wait) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(Msg::Broken("the endpoints' threads ended".into())),
        }
    }

    fn submit(&mut self, op: Op) {
        // A thread that is gone is noticed by `next`.
        let _ = self.ops.send(op);
    }

    fn cancel(&mut self) {
        // SAFETY: the thread's handle is held, so the id is still its.
        unsafe { libc::pthread_kill(self.worker, libc::SIGUSR1) };
    }
}

impl Ffs {
    /// Writes the descriptors and strings, opens the endpoints, starts the
    /// threads.
    fn open(dir: &Path) -> Result<Ffs, String> {
        let open = |name: &str, read: bool, write: bool| {
            let p = dir.join(name);
            OpenOptions::new().read(read).write(write).open(&p).map_err(|e| format!("{}: {e}", p.display()))
        };
        let mut ep0 = open("ep0", true, true)?;
        for (what, bytes) in [("descriptors", descriptors()), ("strings", strings())] {
            match ep0.write(&bytes) {
                Ok(n) if n == bytes.len() => {}
                Ok(_) => return Err(format!("the {what} weren't taken whole")),
                Err(e) => return Err(format!("the {what}: {e}")),
            }
        }
        let out = Arc::new(open("ep1", true, false)?);
        let inp = Arc::new(open("ep2", false, true)?);
        // A handler that does nothing, without SA_RESTART: the signal only
        // ends a blocked call.
        // SAFETY: the action is zeroed and filled, the handler does nothing.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = nothing as extern "C" fn(libc::c_int) as libc::sighandler_t;
            libc::sigemptyset(&mut action.sa_mask);
            if libc::sigaction(libc::SIGUSR1, &action, std::ptr::null_mut()) != 0 {
                return Err(format!("no signal handler: {}", io::Error::last_os_error()));
            }
        }
        let (to, messages) = channel();
        let (ops, asked) = channel::<Op>();
        let events_to = to.clone();
        std::thread::spawn(move || events(ep0, events_to));
        let thread = std::thread::spawn(move || {
            for op in asked {
                if to.send(transfer(&out, &inp, op)).is_err() {
                    return;
                }
            }
        });
        Ok(Ffs {
            ops,
            messages,
            worker: thread.as_pthread_t() as libc::pthread_t,
            _thread: thread,
        })
    }
}

/// Serves on the FunctionFS instance mounted at `dir`. `ready` is created
/// once the descriptors are written, when the controller may be bound.
pub fn serve<D: Disk>(
    dir: &Path,
    ready: Option<&Path>,
    idle: Duration,
    open: impl FnMut() -> Result<D, String>,
    facts: Option<PathBuf>,
) -> Result<End, String> {
    let mut ffs = Ffs::open(dir)?;
    if let Some(p) = ready {
        File::create(p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    run(&mut ffs, idle, open, facts, crate::FLOOR)
}

#[cfg(test)]
#[path = "ffs_tests.rs"]
mod tests;
