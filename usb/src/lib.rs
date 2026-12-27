// SPDX-License-Identifier: GPL-2.0-or-later
//! The USB edge of the installer: the fastboot transport over nusb, the same
//! code natively and over WebUSB. It finds the device, claims its fastboot
//! interface (retrying while the host still reports it busy), reads the USB
//! ids from the device descriptor and bounds every transfer: natively a
//! transfer that runs out of time is cancelled; WebUSB can't cancel one, so
//! the interface is released, which aborts it, and the transport is dead.
//! The same transport reaches the RAM environment's read-only disk interface
//! (`glassine_read`) and the boot ROM's emergency download mode (`sahara`):
//! only the interface it claims differs. Fastboot and the RAM environment are
//! found by their interface's class, subclass and protocol; the emergency
//! mode by the device's USB ids, since its one interface is a plain vendor
//! class (ff) with a bulk pair.

use glassine_installer::fastboot::{FB_CLASS, FB_PROTOCOL, FB_SUBCLASS, FbError, REPLY_MAX, Transport};
use glassine_installer::glassine_read::{RR_CLASS, RR_PROTOCOL, RR_SUBCLASS};
use glassine_installer::inspect::UsbIds;
use glassine_installer::sahara::{EDL_PRODUCT_ID, EDL_VENDOR_ID};
use glassine_installer_readerwrite::{USB_CLASS, USB_PROTOCOL, USB_SUBCLASS};
use nusb::transfer::{Bulk, Direction, EndpointType, In, Out, TransferError};
use nusb::{Device, Interface};
use std::fmt;
use std::time::Duration;

/// The bound on every single transfer. A getvar answers in milliseconds; a
/// 64 KiB warm-up dummy in well under a second. The RAM environment's answers
/// take the device its read of up to 16 MiB or its hash of up to 64 MiB first,
/// about a second, and each transfer of a read carries at most 1 MiB.
pub const TRANSFER_TIMEOUT: Duration = Duration::from_secs(5);

/// How long opening keeps retrying an interface the host reports busy: right
/// after the device appears that lasts one or two seconds (the spike).
pub const CLAIM_RETRY_FOR: Duration = Duration::from_secs(5);
const CLAIM_RETRY_EVERY: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// No fastboot device is connected (or, in a browser, none was chosen).
    NoDevice,
    /// More than one is connected; the installer doesn't pick one.
    Several(usize),
    /// The host kept reporting the interface busy past the retries.
    Busy(String),
    /// Not allowed to open it (Linux: the host setup's udev rule; Windows:
    /// the WinUSB driver).
    Permission(String),
    Usb(String),
}

impl OpenError {
    pub fn kind(&self) -> &'static str {
        match self {
            OpenError::NoDevice => "no-device",
            OpenError::Several(_) => "several-devices",
            OpenError::Busy(_) => "busy",
            OpenError::Permission(_) => "permission",
            OpenError::Usb(_) => "usb",
        }
    }
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpenError::NoDevice => write!(f, "no device in fastboot mode is connected"),
            OpenError::Several(n) => write!(f, "{n} devices in fastboot mode are connected; connect only the one to inspect"),
            OpenError::Busy(e) => write!(
                f,
                "the device's interface is busy ({e}); close other programs that use it (fastboot, a browser tab) and try again"
            ),
            OpenError::Permission(e) => write!(f, "not allowed to open the device ({e})"),
            OpenError::Usb(e) => write!(f, "usb: {e}"),
        }
    }
}

impl std::error::Error for OpenError {}

fn open_error(e: nusb::Error) -> OpenError {
    match e.kind() {
        nusb::ErrorKind::Busy => OpenError::Busy(e.to_string()),
        nusb::ErrorKind::PermissionDenied => OpenError::Permission(e.to_string()),
        nusb::ErrorKind::NotFound | nusb::ErrorKind::Disconnected => OpenError::NoDevice,
        _ => OpenError::Usb(e.to_string()),
    }
}

/// Which interface a transport claims.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The boot loader's fastboot.
    Fastboot,
    /// The RAM environment's read-only disk reader.
    RamRead,
    /// The boot ROM's emergency download mode (Sahara), USB 05c6:9008: the
    /// first interface with a bulk IN and a bulk OUT endpoint, whatever its
    /// class.
    Emergency,
    /// The writer in an e-reader's memory system (`readerwrite/`), for
    /// [`blocking::BulkStream`].
    ReaderWrite,
}

impl Kind {
    /// The interface's class, subclass and protocol, for the kinds found by
    /// them.
    fn triple(self) -> Option<(u8, u8, u8)> {
        match self {
            Kind::Fastboot => Some((FB_CLASS, FB_SUBCLASS, FB_PROTOCOL)),
            Kind::RamRead => Some((RR_CLASS, RR_SUBCLASS, RR_PROTOCOL)),
            Kind::Emergency => None,
            Kind::ReaderWrite => Some((USB_CLASS, USB_SUBCLASS, USB_PROTOCOL)),
        }
    }
}

pub fn selector() -> nusb::DeviceSelector {
    kind_selector(Kind::Fastboot)
}

pub fn kind_selector(kind: Kind) -> nusb::DeviceSelector {
    match kind.triple() {
        Some((c, s, p)) => nusb::DeviceSelector::all().with_class_subclass_protocol(c, s, p),
        None => nusb::DeviceSelector::all().with_vid_pid(EDL_VENDOR_ID, EDL_PRODUCT_ID),
    }
}

/// The interface of `kind` and its two bulk endpoints.
fn bulk_interface(dev: &Device, kind: Kind) -> Option<(u8, u8, u8)> {
    let cfg = dev.active_configuration().ok()?;
    for alt in cfg.interface_alt_settings() {
        if kind.triple().is_some_and(|t| (alt.class(), alt.subclass(), alt.protocol()) != t) {
            continue;
        }
        let (mut out, mut inp) = (None, None);
        for ep in alt.endpoints() {
            if ep.transfer_type() != Bulk::TYPE {
                continue;
            }
            match ep.direction() {
                Direction::Out => out = out.or(Some(ep.address())),
                Direction::In => inp = inp.or(Some(ep.address())),
            }
        }
        if let (Some(o), Some(i)) = (out, inp) {
            return Some((alt.interface_number(), o, i));
        }
    }
    None
}

/// The ids and interfaces of the device descriptor and its active
/// configuration. Never the serial number.
pub fn usb_ids(dev: &Device) -> UsbIds {
    let d = dev.device_descriptor();
    let interfaces = dev
        .active_configuration()
        .map(|c| c.interface_alt_settings().map(|a| (a.class(), a.subclass(), a.protocol())).collect())
        .unwrap_or_default();
    UsbIds {
        vendor_id: d.vendor_id(),
        product_id: d.product_id(),
        interfaces,
    }
}

struct Open {
    out: nusb::Endpoint<Bulk, Out>,
    inp: nusb::Endpoint<Bulk, In>,
    _intf: Interface,
}

/// The fastboot transport. Dead after a timeout.
pub struct UsbTransport {
    open: Option<Open>,
    timeout: Duration,
    /// [`Transport::set_short_wait`]'s bound, while set (native only).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    short: Option<Duration>,
    /// In the browser: a bulk IN that timed out stays submitted and the next
    /// read waits for it, instead of the transport closing
    /// ([`UsbTransport::keep_after_timeout`]).
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    keep: bool,
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    in_pending: bool,
}

fn endpoints(intf: Interface, o: u8, i: u8) -> Result<UsbTransport, OpenError> {
    let out = intf.endpoint::<Bulk, Out>(o).map_err(|e| OpenError::Usb(e.to_string()))?;
    let inp = intf.endpoint::<Bulk, In>(i).map_err(|e| OpenError::Usb(e.to_string()))?;
    Ok(UsbTransport {
        open: Some(Open { out, inp, _intf: intf }),
        timeout: TRANSFER_TIMEOUT,
        short: None,
        keep: false,
        in_pending: false,
    })
}

fn usb(e: impl fmt::Display) -> FbError {
    FbError::Usb(e.to_string())
}

fn completed(status: Result<(), TransferError>, what: &str) -> Result<(), FbError> {
    match status {
        Ok(()) => Ok(()),
        Err(TransferError::Cancelled) => Err(FbError::Timeout(what.into())),
        Err(e) => Err(usb(e)),
    }
}

impl UsbTransport {
    /// Changes the bound on every single transfer: the RAM environment's
    /// device-side hashes may take longer than a getvar's
    /// [`TRANSFER_TIMEOUT`] on a slow disk.
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    fn dead() -> FbError {
        FbError::Usb("the connection was closed after a timeout".into())
    }
}

/// A transport as a blocking `Read + Write`, for a protocol that is a byte
/// stream (the e-reader's writer).
#[cfg(not(target_arch = "wasm32"))]
pub mod blocking {
    use std::io::{self, Read, Write};
    use std::time::Duration;

    /// The most one transfer carries.
    pub const TRANSFER: usize = 1 << 20;
    /// The bound on one transfer: the writer's answer waits for its flush, or
    /// its hash of up to 64 MiB, on a slow eMMC.
    pub const TIMEOUT: Duration = Duration::from_secs(120);

    /// One bulk transfer each way.
    pub trait BulkPipe {
        fn max_packet(&self) -> usize;
        fn bulk_out(&mut self, data: &[u8]) -> io::Result<()>;
        /// At most `len` bytes, `len` being a multiple of the packet size.
        fn bulk_in(&mut self, len: usize) -> io::Result<Vec<u8>>;
    }

    /// Reads exactly what is asked, whatever the transfers bring: what comes
    /// beyond it waits for the next read.
    pub struct BulkStream<P> {
        pipe: P,
        held: Vec<u8>,
        at: usize,
    }

    impl<P: BulkPipe> BulkStream<P> {
        pub fn new(pipe: P) -> BulkStream<P> {
            BulkStream { pipe, held: vec![], at: 0 }
        }

        pub fn into_pipe(self) -> P {
            self.pipe
        }
    }

    impl<P: BulkPipe> Read for BulkStream<P> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            // a zero-length packet says nothing; a device that sends only
            // those isn't answering
            for _ in 0..8 {
                if self.at < self.held.len() {
                    break;
                }
                let packet = self.pipe.max_packet().max(1);
                let want = buf.len().min(TRANSFER).div_ceil(packet) * packet;
                self.held = self.pipe.bulk_in(want)?;
                self.at = 0;
            }
            let n = buf.len().min(self.held.len() - self.at);
            if n == 0 {
                return Err(io::Error::other("the device sends nothing"));
            }
            buf[..n].copy_from_slice(&self.held[self.at..self.at + n]);
            self.at += n;
            Ok(n)
        }
    }

    impl<P: BulkPipe> Write for BulkStream<P> {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            let n = data.len().min(TRANSFER);
            if n > 0 {
                self.pipe.bulk_out(&data[..n])?;
            }
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use nusb::MaybeFuture;
    use std::io;

    /// The one connected fastboot device.
    pub fn find() -> Result<nusb::DeviceInfo, OpenError> {
        find_kind(Kind::Fastboot)
    }

    /// How many connected devices have these USB ids: looks at the bus only,
    /// never opens one (no other program's driver or server is involved).
    pub fn count_ids(vendor_id: u16, product_id: u16) -> Result<usize, OpenError> {
        Ok(nusb::list_devices()
            .wait()
            .map_err(open_error)?
            .filter(|d| d.vendor_id() == vendor_id && d.product_id() == product_id)
            .count())
    }

    /// The one connected device with an interface of `kind`.
    pub fn find_kind(kind: Kind) -> Result<nusb::DeviceInfo, OpenError> {
        let s = kind_selector(kind);
        let mut all: Vec<nusb::DeviceInfo> = nusb::list_devices().wait().map_err(open_error)?.filter(|d| d.matches(&s)).collect();
        match all.len() {
            0 => Err(OpenError::NoDevice),
            1 => Ok(all.remove(0)),
            n => Err(OpenError::Several(n)),
        }
    }

    /// Opens the device and claims its fastboot interface, retrying while the
    /// host reports it busy.
    pub fn open(info: &nusb::DeviceInfo) -> Result<(UsbTransport, UsbIds), OpenError> {
        open_kind(info, Kind::Fastboot)
    }

    /// Opens the device and claims its interface of `kind`, retrying while
    /// the host reports it busy.
    pub fn open_kind(info: &nusb::DeviceInfo, kind: Kind) -> Result<(UsbTransport, UsbIds), OpenError> {
        let start = std::time::Instant::now();
        loop {
            match try_open(info, kind) {
                Err(OpenError::Busy(_)) if start.elapsed() < CLAIM_RETRY_FOR => {
                    std::thread::sleep(CLAIM_RETRY_EVERY);
                }
                r => return r,
            }
        }
    }

    fn try_open(info: &nusb::DeviceInfo, kind: Kind) -> Result<(UsbTransport, UsbIds), OpenError> {
        let dev = info.open().wait().map_err(open_error)?;
        let ids = usb_ids(&dev);
        let (n, o, i) = bulk_interface(&dev, kind).ok_or(OpenError::NoDevice)?;
        // Linux's qcserial binds 05c6:9008 (as a Gobi QDL serial port) and
        // holds the interface: the emergency mode's interface is taken from
        // it (only on Linux; elsewhere this is the plain claim). The kinds
        // found by their interface keep the plain claim.
        let intf = match kind {
            Kind::Emergency => dev.detach_and_claim_interface(n).wait(),
            _ => dev.claim_interface(n).wait(),
        }
        .map_err(open_error)?;
        if kind == Kind::ReaderWrite {
            // Before the endpoints are opened: nusb refuses it (busy) while any is.
            intf.set_alt_setting(0).wait().map_err(open_error)?;
        }
        let mut t = endpoints(intf, o, i)?;
        if kind == Kind::ReaderWrite {
            t.start_in_step()?;
        }
        Ok((t, ids))
    }

    impl UsbTransport {
        /// A computer that was stopped in the middle of a message left the
        /// writer waiting for the rest of it: setting the interface anew (done
        /// before the endpoints are opened) and clearing both endpoints makes
        /// it start again, locked.
        fn start_in_step(&mut self) -> Result<(), OpenError> {
            let o = self.open.as_mut().ok_or(OpenError::NoDevice)?;
            o.out.clear_halt().wait().map_err(open_error)?;
            o.inp.clear_halt().wait().map_err(open_error)
        }
    }

    impl blocking::BulkPipe for UsbTransport {
        fn max_packet(&self) -> usize {
            self.open.as_ref().map_or(512, |o| o.inp.max_packet_size().max(1))
        }

        fn bulk_out(&mut self, data: &[u8]) -> io::Result<()> {
            let timeout = self.timeout;
            let o = self.open.as_mut().ok_or_else(closed)?;
            let c = o.out.transfer_blocking(data.to_vec().into(), timeout);
            let r = completed(c.status, "sending");
            trace("OUT", data, &r);
            r.map_err(to_io)?;
            match c.actual_len == data.len() {
                true => Ok(()),
                false => Err(io::Error::other("a transfer was sent only in part")),
            }
        }

        fn bulk_in(&mut self, len: usize) -> io::Result<Vec<u8>> {
            let timeout = self.timeout;
            let o = self.open.as_mut().ok_or_else(closed)?;
            let buf = o.inp.allocate(len);
            let c = o.inp.transfer_blocking(buf, timeout);
            let r = completed(c.status, "waiting for an answer");
            trace(" IN", &c.buffer[..c.actual_len], &r);
            r.map_err(to_io)?;
            Ok(c.buffer[..c.actual_len].to_vec())
        }
    }

    fn closed() -> io::Error {
        io::Error::other("the connection was closed")
    }

    fn to_io(e: FbError) -> io::Error {
        match e {
            FbError::Timeout(_) => io::Error::new(io::ErrorKind::TimedOut, e.to_string()),
            e => io::Error::other(e.to_string()),
        }
    }

    /// `GLASSINE_USB_TRACE=1`: every bulk transfer on stderr, for debugging
    /// any boot loader's (or boot ROM's) replies, whatever the interface's
    /// kind. Native only: a browser has no environment.
    fn trace(dir: &str, data: &[u8], r: &Result<(), FbError>) {
        use std::sync::OnceLock;
        use std::time::Instant;
        static ON: OnceLock<Option<Instant>> = OnceLock::new();
        let Some(t0) = ON.get_or_init(|| std::env::var_os("GLASSINE_USB_TRACE").filter(|v| v == "1").map(|_| Instant::now())) else {
            return;
        };
        eprintln!("{}", trace_line(t0.elapsed().as_secs_f64(), dir, data, r));
    }

    /// How many bytes of a transfer a trace line shows.
    const TRACE_HEAD: usize = 32;

    /// One trace line: time since the first transfer, direction, length,
    /// the length without trailing NULs, the result and the first bytes:
    /// as text when they are printable ASCII up to the NUL padding (fastboot
    /// answers), else as hex (Sahara packets, image data).
    pub(super) fn trace_line(at: f64, dir: &str, data: &[u8], r: &Result<(), FbError>) -> String {
        let nz = data.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        let head = &data[..data.len().min(TRACE_HEAD)];
        let text = &data[..nz.min(TRACE_HEAD)];
        let shown = if data.is_empty() {
            String::new()
        } else if !text.is_empty() && text.iter().all(|&b| b == b' ' || b.is_ascii_graphic()) {
            format!("{:?}{}", String::from_utf8_lossy(text), if nz > TRACE_HEAD { "..." } else { "" })
        } else {
            let hex: Vec<String> = head.iter().map(|b| format!("{b:02x}")).collect();
            format!("{}{}", hex.join(" "), if data.len() > TRACE_HEAD { " ..." } else { "" })
        };
        let res = match r {
            Ok(()) => "ok".to_string(),
            Err(e) => format!("ERR ({e})"),
        };
        format!("usb {at:>9.3} {dir} {:>7} B (non-NUL {nz:>7}) {res} {shown}", data.len())
    }

    impl Transport for UsbTransport {
        async fn send(&mut self, data: &[u8]) -> Result<(), FbError> {
            let timeout = self.short.unwrap_or(self.timeout);
            let o = self.open.as_mut().ok_or_else(UsbTransport::dead)?;
            // transfer_blocking cancels the transfer when the wait runs out.
            let c = o.out.transfer_blocking(data.to_vec().into(), timeout);
            let r = completed(c.status, "sending a command");
            trace("OUT", data, &r);
            r
        }

        async fn recv(&mut self) -> Result<Vec<u8>, FbError> {
            self.recv_max(REPLY_MAX).await
        }

        fn set_short_wait(&mut self, wait: Option<Duration>) {
            self.short = wait;
        }

        async fn recv_max(&mut self, max: usize) -> Result<Vec<u8>, FbError> {
            let timeout = self.short.unwrap_or(self.timeout);
            let o = self.open.as_mut().ok_or_else(UsbTransport::dead)?;
            let mps = o.inp.max_packet_size().max(1);
            let buf = o.inp.allocate(max.max(1).div_ceil(mps) * mps);
            let c = o.inp.transfer_blocking(buf, timeout);
            let r = completed(c.status, "waiting for an answer");
            trace(" IN", &c.buffer[..c.actual_len], &r);
            r?;
            Ok(c.buffer[..c.actual_len].to_vec())
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::{count_ids, find, find_kind, open, open_kind};

#[cfg(target_arch = "wasm32")]
mod web {
    use super::*;
    use std::future::poll_fn;
    use std::pin::pin;
    use std::task::Poll;
    use wasm_bindgen_futures::JsFuture;
    use wasm_bindgen_futures::wasm_bindgen::{JsCast, JsValue};
    use web_sys::UsbDevice;

    /// A promise that resolves after `d` (setTimeout, in a page or a worker).
    fn sleep(d: Duration) -> JsFuture {
        let ms = d.as_millis().min(i32::MAX as u128) as i32;
        let p = js_sys::Promise::new(&mut |resolve, _| {
            let g = js_sys::global();
            if let Ok(f) = js_sys::Reflect::get(&g, &JsValue::from_str("setTimeout")).and_then(|f| f.dyn_into::<js_sys::Function>()) {
                let _ = f.call2(&g, &resolve, &JsValue::from(ms));
            }
        });
        JsFuture::from(p)
    }

    /// `f`, or `None` when `d` passes first.
    async fn within<F: Future>(f: F, d: Duration) -> Option<F::Output> {
        let mut f = pin!(f);
        let mut s = pin!(sleep(d));
        poll_fn(|cx| {
            if let Poll::Ready(v) = f.as_mut().poll(cx) {
                return Poll::Ready(Some(v));
            }
            if s.as_mut().poll(cx).is_ready() {
                return Poll::Ready(None);
            }
            Poll::Pending
        })
        .await
    }

    /// Asks the browser for a fastboot device (the chooser; needs a user
    /// gesture), opens it and claims its interface, retrying while it is busy.
    pub async fn request() -> Result<(UsbTransport, UsbIds), OpenError> {
        request_kind(Kind::Fastboot).await
    }

    /// The same for a device with an interface of `kind`. The chooser and
    /// the opening are the page's own WebUSB calls, so their failure keeps the
    /// browser's reason (nusb logs it and answers only "WebUSB error"); the
    /// device is then handed to nusb.
    pub async fn request_kind(kind: Kind) -> Result<(UsbTransport, UsbIds), OpenError> {
        open_device(choose(kind).await?, kind).await
    }

    /// Opens a device the page got from the browser itself (its chooser, or
    /// `getDevices()` for one the person allowed before) and claims its
    /// interface of `kind`, retrying while it is busy.
    pub async fn open_device(device: UsbDevice, kind: Kind) -> Result<(UsbTransport, UsbIds), OpenError> {
        let mut waited = Duration::ZERO;
        loop {
            match try_open(&device, kind).await {
                Err(OpenError::Busy(_) | OpenError::Usb(_)) if waited < CLAIM_RETRY_FOR => {
                    sleep(CLAIM_RETRY_EVERY).await.ok();
                    waited += CLAIM_RETRY_EVERY;
                }
                r => return r,
            }
        }
    }

    fn get(o: &JsValue, k: &str) -> JsValue {
        js_sys::Reflect::get(o, &JsValue::from_str(k)).unwrap_or(JsValue::UNDEFINED)
    }

    fn set(o: &js_sys::Object, k: &str, v: u32) {
        let _ = js_sys::Reflect::set(o, &JsValue::from_str(k), &JsValue::from(v));
    }

    /// The browser's chooser, listing only devices of `kind` (the filter nusb
    /// would make: the interface's class, subclass and protocol, or the ids).
    async fn choose(kind: Kind) -> Result<UsbDevice, OpenError> {
        let usb = get(&get(&js_sys::global(), "navigator"), "usb");
        if usb.is_undefined() {
            return Err(OpenError::Usb("this browser has no WebUSB".into()));
        }
        let filter = js_sys::Object::new();
        match kind.triple() {
            Some((c, sc, p)) => {
                set(&filter, "classCode", c.into());
                set(&filter, "subclassCode", sc.into());
                set(&filter, "protocolCode", p.into());
            }
            None => {
                set(&filter, "vendorId", EDL_VENDOR_ID.into());
                set(&filter, "productId", EDL_PRODUCT_ID.into());
            }
        }
        let options = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&options, &JsValue::from_str("filters"), &js_sys::Array::of1(&filter));
        let f = get(&usb, "requestDevice")
            .dyn_into::<js_sys::Function>()
            .map_err(|_| OpenError::Usb("this browser has no WebUSB".into()))?;
        let p = f.call1(&usb, &options).map_err(|_| OpenError::NoDevice)?;
        // Closed without a device (NotFoundError), or no device listed.
        let d = JsFuture::from(js_sys::Promise::resolve(&p)).await.map_err(|_| OpenError::NoDevice)?;
        Ok(d.unchecked_into())
    }

    /// The browser's reason (a DOMException's name and message) as an
    /// [`OpenError`], by what Chromium rejects with (blink's usb_device.cc):
    /// open() with SecurityError "Access denied." when the system doesn't let
    /// it open the device (on Linux: no udev rule giving access);
    /// claimInterface() with NetworkError "Unable to claim interface." when
    /// the system refuses the claim: another program has it, or on Linux a
    /// kernel driver is bound to it (both are EBUSY there, so the two can't be
    /// told apart); NotFoundError once the device is gone.
    pub fn browser_error(e: &JsValue) -> OpenError {
        let name = get(e, "name").as_string().unwrap_or_default();
        let message = get(e, "message").as_string().unwrap_or_else(|| format!("{e:?}"));
        match name.as_str() {
            "SecurityError" => OpenError::Permission(message),
            "NetworkError" => OpenError::Busy(message),
            "NotFoundError" => OpenError::NoDevice,
            _ => OpenError::Usb(format!("{name}: {message}")),
        }
    }

    async fn try_open(device: &UsbDevice, kind: Kind) -> Result<(UsbTransport, UsbIds), OpenError> {
        // Resolves at once when it is open already (a retry).
        JsFuture::from(device.open()).await.map_err(|e| browser_error(&e))?;
        let dev = nusb::Device::from_js(device.clone()).await.map_err(open_error)?;
        let ids = usb_ids(&dev);
        let (n, o, i) = bulk_interface(&dev, kind).ok_or(OpenError::NoDevice)?;
        let intf = match dev.claim_interface(n).await {
            Ok(intf) => intf,
            // The browser refused the claim; nusb kept only "WebUSB error".
            // Asking again gives its reason (the same refusal), with `dev`
            // still held so nothing closes the device meanwhile.
            Err(e) if e.kind() == nusb::ErrorKind::Other => {
                return Err(match JsFuture::from(device.claim_interface(n)).await {
                    Err(e) => browser_error(&e),
                    Ok(_) => {
                        // Free by now: let go, and the caller tries again.
                        let _ = JsFuture::from(device.release_interface(n)).await;
                        OpenError::Busy("the interface was busy a moment ago".into())
                    }
                });
            }
            Err(e) => return Err(open_error(e)),
        };
        Ok((endpoints(intf, o, i)?, ids))
    }

    impl UsbTransport {
        /// Lets go of the interface and waits for the browser to do it. Its
        /// failure is ignored: a device that is gone (unplugged, or
        /// restarting) has no interface to let go of. Dropping the transport
        /// does the same without waiting, and the browser's rejection then
        /// goes unhandled.
        pub async fn close(mut self) {
            if let Some(Open { out, inp, _intf }) = self.open.take() {
                drop((out, inp));
                let _ = _intf.release().await;
            }
        }

        /// A bulk IN that runs out of time no longer closes the transport:
        /// WebUSB can't cancel it, so it stays submitted and the next read
        /// takes what it brings. A protocol that waits out a pause (Firehose's
        /// listening, `configure` resent, the size search's short wait) needs
        /// that. A send that runs out of time still closes it. The emergency
        /// read's route only; the fastboot route keeps closing.
        pub fn keep_after_timeout(&mut self) {
            self.keep = true;
        }

        /// After a timeout: WebUSB has no cancel, so release the interface
        /// (which aborts what is pending) and never use it again.
        fn kill(&mut self, what: &str) -> FbError {
            self.open = None;
            FbError::Timeout(what.into())
        }
    }

    impl Transport for UsbTransport {
        async fn send(&mut self, data: &[u8]) -> Result<(), FbError> {
            let timeout = self.timeout;
            let o = self.open.as_mut().ok_or_else(UsbTransport::dead)?;
            o.out.submit(data.to_vec().into());
            match within(o.out.next_complete(), timeout).await {
                Some(c) => completed(c.status, "sending a command"),
                None => Err(self.kill("sending a command")),
            }
        }

        async fn recv(&mut self) -> Result<Vec<u8>, FbError> {
            self.recv_max(REPLY_MAX).await
        }

        async fn recv_max(&mut self, max: usize) -> Result<Vec<u8>, FbError> {
            let timeout = self.timeout;
            let o = self.open.as_mut().ok_or_else(UsbTransport::dead)?;
            if !self.in_pending {
                let mps = o.inp.max_packet_size().max(1);
                let buf = o.inp.allocate(max.max(1).div_ceil(mps) * mps);
                o.inp.submit(buf);
            }
            match within(o.inp.next_complete(), timeout).await {
                Some(c) => {
                    self.in_pending = false;
                    completed(c.status, "waiting for an answer")?;
                    Ok(c.buffer[..c.actual_len].to_vec())
                }
                None if self.keep => {
                    self.in_pending = true;
                    Err(FbError::Timeout("waiting for an answer".into()))
                }
                None => Err(self.kill("waiting for an answer")),
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use web::{browser_error, open_device, request, request_kind};

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::native::trace_line;
    use super::*;

    #[test]
    fn a_fastboot_answer_is_text_without_its_padding() {
        let mut d = b"OKAY0x1000".to_vec();
        d.resize(64, 0);
        assert_eq!(
            trace_line(1.5, " IN", &d, &Ok(())),
            r#"usb     1.500  IN      64 B (non-NUL      10) ok "OKAY0x1000""#
        );
    }

    #[test]
    fn a_long_text_is_cut() {
        let d = vec![b'a'; 40];
        let l = trace_line(0.0, "OUT", &d, &Ok(()));
        assert!(l.ends_with(&format!("{:?}...", "a".repeat(32))), "{l}");
    }

    #[test]
    fn a_sahara_packet_is_hex() {
        // END_IMAGE_TX, image 0x0d, status 0x28.
        let d: Vec<u8> = [4u32, 0x10, 0x0d, 0x28].iter().flat_map(|w| w.to_le_bytes()).collect();
        let l = trace_line(0.25, " IN", &d, &Ok(()));
        assert!(l.ends_with("ok 04 00 00 00 10 00 00 00 0d 00 00 00 28 00 00 00"), "{l}");
        let big = vec![0xffu8; 100];
        assert!(trace_line(0.0, "OUT", &big, &Ok(())).ends_with(&format!("{} ...", ["ff"; 32].join(" "))));
    }

    #[test]
    fn errors_and_empty_transfers() {
        let l = trace_line(2.0, " IN", &[], &Err(FbError::Timeout("waiting for an answer".into())));
        assert_eq!(
            l,
            "usb     2.000  IN       0 B (non-NUL       0) ERR (the device didn't answer in time (waiting for an answer)) "
        );
        // All NULs: not text.
        assert!(trace_line(0.0, " IN", &[0; 4], &Ok(())).ends_with("ok 00 00 00 00"));
    }

    struct Pipe {
        replies: std::collections::VecDeque<Vec<u8>>,
        asked: Vec<usize>,
        sent: Vec<usize>,
    }

    impl blocking::BulkPipe for Pipe {
        fn max_packet(&self) -> usize {
            512
        }
        fn bulk_out(&mut self, data: &[u8]) -> std::io::Result<()> {
            self.sent.push(data.len());
            Ok(())
        }
        fn bulk_in(&mut self, len: usize) -> std::io::Result<Vec<u8>> {
            self.asked.push(len);
            self.replies.pop_front().ok_or_else(|| std::io::ErrorKind::TimedOut.into())
        }
    }

    #[test]
    fn a_stream_reads_what_is_asked_and_keeps_the_rest() {
        use std::io::{Read, Write};
        let mut pipe = Pipe {
            replies: Default::default(),
            asked: vec![],
            sent: vec![],
        };
        // a head and a body in one transfer, then a body in two with an empty one between
        pipe.replies.extend([vec![1; 20], vec![2; 1 << 20], vec![], vec![3; 7]]);
        let mut s = blocking::BulkStream::new(pipe);
        let mut head = [0; 9];
        s.read_exact(&mut head).unwrap();
        let mut rest = [0; 11];
        s.read_exact(&mut rest).unwrap();
        assert_eq!((head, rest), ([1; 9], [1; 11]));
        let mut body = vec![0; (1 << 20) + 7];
        s.read_exact(&mut body).unwrap();
        assert!(body[..1 << 20].iter().all(|&b| b == 2) && body[1 << 20..] == [3; 7]);
        assert_eq!(s.read(&mut head).unwrap_err().kind(), std::io::ErrorKind::TimedOut);
        s.write_all(&vec![0; (2 << 20) + 5]).unwrap();
        let pipe = s.into_pipe();
        assert_eq!(pipe.asked, [512, 1 << 20, 512, 512, 512]);
        assert_eq!(pipe.sent, [1 << 20, 1 << 20, 5]);
    }
}
