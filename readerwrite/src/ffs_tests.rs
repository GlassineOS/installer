// SPDX-License-Identifier: GPL-2.0-or-later
//! The descriptors as bytes, and the lifecycle over fake endpoints.

#[path = "../tests/common/mod.rs"]
mod sim;

use super::*;
use crate::proto::{self, Request};
use crate::{Layout, Partition};
use sha2::{Digest, Sha256};
use sim::{SimDisk, vendor_disk};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

#[test]
fn the_descriptors_are_these_bytes() {
    #[rustfmt::skip]
    let expected: &[u8] = &[
        // head: magic 3, length, full speed | high speed | MS OS descriptor
        3, 0, 0, 0, 105, 0, 0, 0, 11, 0, 0, 0,
        3, 0, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0,
        // full speed
        9, 4, 0, 0, 2, 0xff, 0x47, 0x57, 1,
        7, 5, 0x01, 2, 64, 0, 0,
        7, 5, 0x82, 2, 64, 0, 0,
        // high speed
        9, 4, 0, 0, 2, 0xff, 0x47, 0x57, 1,
        7, 5, 0x01, 2, 0, 2, 0,
        7, 5, 0x82, 2, 0, 2, 0,
        // OS descriptor header: interface 0, length 35, 1.00, index 4, one function
        0, 35, 0, 0, 0, 1, 0, 4, 0, 1, 0,
        // compat ID
        0, 1, b'W', b'I', b'N', b'U', b'S', b'B', 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    assert_eq!(descriptors(), expected);
    let s = strings();
    assert_eq!(s[..18], [2, 0, 0, 0, 48, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 9, 4]);
    assert_eq!(s[18..], *b"GlassineOS e-reader installer\0");
    assert_eq!(s.len(), 48);
}

#[test]
fn the_events_are_read() {
    let of = |kind: u8, request_type: u8| {
        let mut e = [0u8; 12];
        e[0] = request_type;
        e[8] = kind;
        event(&e)
    };
    assert_eq!(of(2, 0), Event::Enable);
    assert_eq!(of(3, 0), Event::Disable);
    assert_eq!(of(1, 0), Event::Disable);
    assert_eq!(of(4, 0xc1), Event::Setup { to_computer: true });
    assert_eq!(of(4, 0x41), Event::Setup { to_computer: false });
    for other in [0, 5, 6] {
        assert_eq!(of(other, 0), Event::Other);
    }
}

/// What the computer does next.
enum Do {
    Enable,
    Disable,
    /// sends these bytes
    Send(Vec<u8>),
    /// does nothing for good
    Silence,
}

#[derive(Default)]
struct Fake {
    computer: VecDeque<Do>,
    /// sent and not read yet
    data: VecDeque<u8>,
    pending: Option<Op>,
    cancelled: bool,
    received: Vec<u8>,
}

impl Endpoints for Fake {
    fn next(&mut self, wait: Duration) -> Option<Msg> {
        if std::mem::take(&mut self.cancelled) {
            return match self.pending.take()? {
                Op::Read(_) => Some(Msg::Read(Err(io::ErrorKind::Interrupted.into()))),
                Op::Write(_) => Some(Msg::Wrote(Err(io::ErrorKind::Interrupted.into()))),
            };
        }
        match &self.pending {
            Some(Op::Read(n)) if !self.data.is_empty() => {
                let n = (*n).min(self.data.len());
                self.pending = None;
                return Some(Msg::Read(Ok(self.data.drain(..n).collect())));
            }
            Some(Op::Write(b)) => {
                let n = b.len();
                self.received.extend_from_slice(b);
                self.pending = None;
                return Some(Msg::Wrote(Ok(n)));
            }
            _ => {}
        }
        // the computer acts when the writer waits for it
        if wait.is_zero() {
            return None;
        }
        match self.computer.pop_front() {
            Some(Do::Enable) => {
                self.data.clear();
                Some(Msg::Enable)
            }
            Some(Do::Disable) => {
                self.data.clear();
                Some(Msg::Disable)
            }
            Some(Do::Send(b)) => {
                self.data.extend(b);
                None
            }
            Some(Do::Silence) | None => {
                self.computer.push_front(Do::Silence);
                std::thread::sleep(wait.min(Duration::from_millis(20)));
                None
            }
        }
    }
    fn submit(&mut self, op: Op) {
        assert!(self.pending.is_none(), "one operation at a time");
        let n = match &op {
            Op::Read(n) => *n,
            Op::Write(b) => b.len(),
        };
        assert!(n <= 16 << 10, "the reader's USB driver refuses a transfer of {n} bytes");
        self.pending = Some(op);
    }
    fn cancel(&mut self) {
        self.cancelled = self.pending.is_some();
    }
}

fn message(r: Request) -> Vec<u8> {
    let (op, body) = r.encode();
    let mut m = vec![];
    proto::send(&mut m, op, &body).unwrap();
    m
}

fn replies(mut bytes: &[u8]) -> Vec<u8> {
    let mut v = vec![];
    while let Some((status, _)) = proto::receive(&mut bytes).unwrap() {
        v.push(status);
    }
    v
}

const FLOOR: u64 = 64;

fn unlock() -> Vec<u8> {
    let disk = vendor_disk(512);
    message(Request::Unlock {
        first_sector: Sha256::digest(&disk.data[..512]).into(),
        layout: Layout {
            signature: 1,
            partitions: vec![Partition {
                kind: 0x83,
                start: 72,
                sectors: 100,
            }],
        },
    })
}

fn write_one() -> Vec<u8> {
    message(Request::Write {
        sector: 72,
        data: vec![7; 512],
    })
}

/// A disk that several sessions open, one after the other.
struct Shared(Rc<RefCell<SimDisk>>);

impl Disk for Shared {
    fn size(&self) -> u64 {
        self.0.borrow().size()
    }
    fn sector_size(&self) -> u32 {
        512
    }
    fn read(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        self.0.borrow_mut().read(offset, buf)
    }
    fn allow_writes(&mut self) -> Result<(), String> {
        self.0.borrow_mut().allow_writes()
    }
    fn write(&mut self, offset: u64, data: &[u8]) -> Result<(), String> {
        self.0.borrow_mut().write(offset, data)
    }
    fn flush(&mut self) -> Result<(), String> {
        Ok(())
    }
}

/// The end, the replies, the writes and how often the storage was opened.
fn serve(computer: Vec<Do>, idle: u64) -> (Result<End, String>, Vec<u8>, usize, usize) {
    let mut fake = Fake {
        computer: computer.into(),
        ..Fake::default()
    };
    let disk = Rc::new(RefCell::new(vendor_disk(512)));
    let mut opened = 0;
    let end = run(
        &mut fake,
        Duration::from_millis(idle),
        || {
            opened += 1;
            disk.borrow_mut().writable = false;
            Ok(Shared(disk.clone()))
        },
        None,
        FLOOR,
    );
    let writes = disk.borrow().log.len();
    (end, replies(&fake.received), writes, opened)
}

#[test]
fn quit_ends_the_serving() {
    let (end, replies, writes, opened) = serve(
        vec![
            Do::Enable,
            Do::Send(message(Request::Identify)),
            Do::Send(unlock()),
            Do::Send(write_one()),
            Do::Send(message(Request::Quit)),
        ],
        5000,
    );
    assert_eq!(end, Ok(End::Quit));
    assert_eq!(replies, [0, 0, 0, 0]);
    assert_eq!((writes, opened), (1, 1));
}

#[test]
fn a_computer_that_comes_again_finds_the_storage_locked() {
    let (end, replies, writes, opened) = serve(
        vec![
            Do::Enable,
            Do::Send(unlock()),
            Do::Disable,
            Do::Enable,
            Do::Send(write_one()),
            Do::Send(message(Request::Quit)),
        ],
        5000,
    );
    assert_eq!(end, Ok(End::Quit));
    // unlocked; then the write is refused; then quit
    assert_eq!(replies, [0, 1, 0]);
    assert_eq!((writes, opened), (0, 2));
}

#[test]
fn an_interface_set_anew_locks_again_without_a_disable() {
    // while waiting for a message, and in the middle of one
    for before in [vec![], write_one()[..100].to_vec()] {
        let (end, replies, writes, opened) = serve(
            vec![
                Do::Enable,
                Do::Send(unlock()),
                Do::Send(before),
                Do::Enable,
                Do::Send(write_one()),
                Do::Send(message(Request::Quit)),
            ],
            5000,
        );
        assert_eq!(end, Ok(End::Quit));
        assert_eq!(replies, [0, 1, 0]);
        assert_eq!((writes, opened), (0, 2));
    }
}

#[test]
fn a_computer_lost_in_the_middle_of_a_request_leaves_nothing_of_it() {
    let half = write_one()[..100].to_vec();
    let (end, replies, writes, opened) = serve(
        vec![
            Do::Enable,
            Do::Send(unlock()),
            Do::Send(half),
            Do::Disable,
            Do::Enable,
            Do::Send(message(Request::Identify)),
            Do::Send(write_one()),
            Do::Send(message(Request::Quit)),
        ],
        5000,
    );
    assert_eq!(end, Ok(End::Quit));
    assert_eq!(replies, [0, 0, 1, 0]);
    assert_eq!((writes, opened), (0, 2));
}

#[test]
fn a_broken_stream_locks_again() {
    let (end, replies, writes, _) = serve(
        vec![
            Do::Enable,
            Do::Send(unlock()),
            Do::Send(b"not it!!!".to_vec()),
            Do::Send(write_one()),
            Do::Send(message(Request::Quit)),
        ],
        5000,
    );
    assert_eq!(end, Ok(End::Quit));
    assert_eq!(replies, [0, 4, 1, 0]);
    assert_eq!(writes, 0);
}

#[test]
fn long_messages_go_in_transfers_the_driver_takes() {
    // 50 KiB each way; the fake endpoints refuse what the driver would
    let read = Request::Read { sector: 72, count: 100 };
    let write = Request::Write {
        sector: 72,
        data: vec![7; 100 * 512],
    };
    let (end, replies, writes, _) = serve(
        vec![
            Do::Enable,
            Do::Send(message(read)),
            Do::Send(unlock()),
            Do::Send(message(write)),
            Do::Send(message(Request::Quit)),
        ],
        5000,
    );
    assert_eq!(end, Ok(End::Quit));
    assert_eq!(replies, [0, 0, 0, 0]);
    assert_eq!(writes, 1);
}

#[test]
fn nothing_asked_ends_with_idle() {
    // never connected, connected and silent, silent after a request
    let (end, ..) = serve(vec![], 30);
    assert_eq!(end, Ok(End::Idle));
    let (end, ..) = serve(vec![Do::Enable], 30);
    assert_eq!(end, Ok(End::Idle));
    let (end, replies, ..) = serve(vec![Do::Enable, Do::Send(message(Request::Identify))], 30);
    assert_eq!((end, replies), (Ok(End::Idle), vec![0]));
    // and in the middle of a message
    let (end, ..) = serve(vec![Do::Enable, Do::Send(write_one()[..20].to_vec())], 30);
    assert_eq!(end, Ok(End::Idle));
}

#[test]
fn a_signal_ends_a_blocked_read() {
    let (r, w) = {
        let mut fds = [0; 2];
        // SAFETY: two descriptors into an array of two.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        // SAFETY: both were just opened and are owned here.
        use std::os::fd::FromRawFd;
        unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) }
    };
    // SAFETY: as in `Ffs::open`.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = nothing as extern "C" fn(libc::c_int) as libc::sighandler_t;
        libc::sigemptyset(&mut action.sa_mask);
        assert_eq!(libc::sigaction(libc::SIGUSR1, &action, std::ptr::null_mut()), 0);
    }
    let (to, from) = channel();
    let thread = std::thread::spawn(move || to.send(transfer(&r, &r, Op::Read(16))).unwrap());
    let id = thread.as_pthread_t() as libc::pthread_t;
    let got = loop {
        // SAFETY: the handle is held.
        unsafe { libc::pthread_kill(id, libc::SIGUSR1) };
        if let Ok(m) = from.recv_timeout(CANCEL_EVERY) {
            break m;
        }
    };
    assert!(matches!(got, Msg::Read(Err(e)) if e.kind() == io::ErrorKind::Interrupted));
    drop(w);
}
