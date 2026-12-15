//! The local link to an outside program, and the threads that carry its lines.
//!
//! The door (`Door`) exists only after the person pressed Connect: a pipe on
//! this PC that only this user's own programs can open (never over the
//! network, never from a boxed or low-rights program). Whoever comes has a
//! few seconds to say the one-time code shown in Tiephoid; one program gets in
//! and the door is gone. Too many wrong codes, or too long a wait: gone too.

use super::json::{obj, s, Json};
use super::rules::{clean, one_line, MAX_LINE};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long the door stays open for the code.
pub const DOOR_SECS: u64 = 300;
/// Wrong codes before the door shuts.
const TRIES: u32 = 5;
/// How long someone at the door has to say the code.
const HELLO_SECS: u64 = 5;

/// Both directions of a connection. `shut` ends it, waking a waiting read or write.
pub trait Duplex: Send + Sync {
    fn read(&self, buf: &mut [u8], until: Option<Instant>) -> io::Result<usize>;
    fn write_all(&self, data: &[u8]) -> io::Result<()>;
    fn shut(&self);
}

pub enum In {
    Line(String),
    /// The connection ended (why).
    Closed(String),
}

/// A connection with its lines coming in and going out on threads of their own,
/// so a program that hangs never holds up the editor.
pub struct Wire {
    rx: Receiver<In>,
    tx: SyncSender<String>,
    stream: Arc<dyn Duplex>,
}

impl Wire {
    pub fn start(stream: Arc<dyn Duplex>) -> Wire {
        // (Short queues: a flood waits in the other program, not in memory here.)
        let (in_tx, rx) = sync_channel(32);
        let (tx, out_rx) = sync_channel::<String>(32);
        let st = stream.clone();
        std::thread::spawn(move || {
            let mut lines = Lines::default();
            loop {
                let m = match lines.next(&*st, None) {
                    Ok(l) => In::Line(l),
                    Err(e) => In::Closed(e.to_string()),
                };
                let last = matches!(m, In::Closed(_));
                if in_tx.send(m).is_err() || last {
                    st.shut();
                    return;
                }
            }
        });
        let st = stream.clone();
        std::thread::spawn(move || {
            while let Ok(mut l) = out_rx.recv() {
                l.push('\n');
                if st.write_all(l.as_bytes()).is_err() {
                    st.shut();
                    return;
                }
            }
        });
        Wire { rx, tx, stream }
    }

    /// What came in, if anything (never waits).
    pub fn poll(&self) -> Option<In> {
        match self.rx.try_recv() {
            Ok(m) => Some(m),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(In::Closed("it ended".into())),
        }
    }

    /// Sends a message (never waits). A program that doesn't take its answers is let go.
    pub fn send(&self, m: &Json) {
        if self.tx.try_send(m.text()).is_err() {
            self.stream.shut();
        }
    }
}

impl Drop for Wire {
    fn drop(&mut self) {
        self.stream.shut();
    }
}

/// Puts lines together from what a stream gives, up to the longest one allowed.
#[derive(Default)]
pub struct Lines {
    buf: Vec<u8>,
    /// How far `buf` was looked through.
    seen: usize,
}

impl Lines {
    pub fn next(&mut self, st: &dyn Duplex, until: Option<Instant>) -> io::Result<String> {
        let bad = |t: &str| io::Error::new(io::ErrorKind::InvalidData, t.to_string());
        loop {
            if let Some(i) = self.buf[self.seen..].iter().position(|b| *b == b'\n') {
                let rest = self.buf.split_off(self.seen + i + 1);
                let mut line = std::mem::replace(&mut self.buf, rest);
                self.seen = 0;
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                if line.is_empty() {
                    continue;
                }
                return String::from_utf8(line).map_err(|_| bad("it sent something that isn't text"));
            }
            self.seen = self.buf.len();
            if self.buf.len() > MAX_LINE {
                return Err(bad("it sent a message that is too long"));
            }
            let mut b = [0u8; 8192];
            match st.read(&mut b, until)? {
                0 => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "it ended")),
                n => self.buf.extend_from_slice(&b[..n]),
            }
        }
    }
}

// ----- the one-time code -----------------------------------------------------

/// No letters or digits that look alike; 32 of them, so a byte's low bits pick evenly.
const CODE_CHARS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// A fresh code, "ABCDE-FGHJK": 50 random bits from the system.
pub fn new_code() -> io::Result<String> {
    let mut r = [0u8; 10];
    sys::random(&mut r)?;
    let c: Vec<char> = r.iter().map(|b| CODE_CHARS[(b & 31) as usize] as char).collect();
    Ok(format!("{}-{}", c[..5].iter().collect::<String>(), c[5..].iter().collect::<String>()))
}

/// Compared in full whatever differs (how long it takes tells nothing).
fn same_code(a: &str, b: &str) -> bool {
    let h = |t: &str| {
        let t: String = t.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect();
        (t.len() == 10, crate::app::passphrase::sha256(t.as_bytes()))
    };
    let ((la, ha), (lb, hb)) = (h(a), h(b));
    ha.iter().zip(&hb).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0 && la && lb
}

// ----- the door --------------------------------------------------------------

pub enum AtDoor {
    /// A wrong code; so many tries are left.
    Wrong(u32),
    /// Someone got in: the name it gives itself.
    In(String, Wire),
    /// Nobody can come any more (why).
    Shut(String),
}

/// Waiting for a program to connect. Dropped: the door is gone.
pub struct Door {
    rx: Receiver<AtDoor>,
    stop: Arc<AtomicBool>,
}

impl Door {
    /// Opens the door called `name` for `code`, for at most `secs` seconds.
    pub fn open(name: &str, code: &str, secs: u64) -> io::Result<Door> {
        let stop = Arc::new(AtomicBool::new(false));
        let listener = sys::Listener::new(name)?;
        let (tx, rx) = sync_channel(8);
        let (halt, code) = (stop.clone(), code.to_string());
        let until = Instant::now() + Duration::from_secs(secs);
        std::thread::spawn(move || {
            let mut left = TRIES;
            loop {
                let st = match listener.accept(&halt, until) {
                    Ok(Some(st)) => st,
                    Ok(None) => {
                        let _ = tx.send(AtDoor::Shut("nobody connected in time".into()));
                        return;
                    }
                    Err(e) => {
                        let _ = tx.send(AtDoor::Shut(e.to_string()));
                        return;
                    }
                };
                let hello = Lines::default().next(&*st, Some(Instant::now() + Duration::from_secs(HELLO_SECS)));
                // (Someone who says nothing, or nonsense, uses up a try like a wrong code.)
                let hello = hello.ok().and_then(|l| Json::parse(&l).ok());
                let said = hello.as_ref().and_then(|h| h.get("code")).and_then(Json::str).unwrap_or("");
                if same_code(said, &code) {
                    let name = hello.as_ref().and_then(|h| h.get("name")).and_then(Json::str).map(|n| clean(&one_line(n), 40)).filter(|n| !n.is_empty());
                    let yes = obj([("ok", Json::Bool(true))]).text() + "\n";
                    if st.write_all(yes.as_bytes()).is_err() {
                        let _ = tx.send(AtDoor::Shut("it left as it came in".into()));
                        return;
                    }
                    let _ = tx.send(AtDoor::In(name.unwrap_or_else(|| "A program".into()), Wire::start(st)));
                    return;
                }
                left -= 1;
                let no = obj([("ok", Json::Bool(false)), ("why", s("that isn't the code shown in Tiephoid"))]).text() + "\n";
                let _ = st.write_all(no.as_bytes());
                // (A moment to read it, and against guessing.)
                std::thread::sleep(Duration::from_millis(if cfg!(test) { 50 } else { 700 }));
                st.shut();
                drop(st);
                if left == 0 {
                    let _ = tx.send(AtDoor::Shut("too many wrong codes".into()));
                    return;
                }
                if tx.send(AtDoor::Wrong(left)).is_err() {
                    return;
                }
            }
        });
        Ok(Door { rx, stop })
    }

    pub fn poll(&self) -> Option<AtDoor> {
        match self.rx.try_recv() {
            Ok(m) => Some(m),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(AtDoor::Shut("the link stopped".into())),
        }
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// The name of this user's door.
pub fn door_name() -> io::Result<String> {
    // (Tests that press Connect have a door of their own, never the real one's name.)
    sys::door_name(&if cfg!(test) { format!("test-assistant-{}", std::process::id()) } else { "assistant".to_string() })
}

/// The other side: goes to the door, says the code and who it is.
pub fn knock(name: &str, code: &str, who: &str) -> Result<Arc<dyn Duplex>, String> {
    let st = sys::connect(name)?;
    let hello = obj([("code", s(code)), ("name", s(who))]).text() + "\n";
    st.write_all(hello.as_bytes()).map_err(|e| e.to_string())?;
    let a = Lines::default().next(&*st, Some(Instant::now() + Duration::from_secs(10))).map_err(|_| "Tiephoid didn't answer".to_string())?;
    let a = Json::parse(&a).map_err(|_| "Tiephoid's answer made no sense".to_string())?;
    if a.get("ok").and_then(Json::bool) == Some(true) {
        Ok(st)
    } else {
        Err(a.get("why").and_then(Json::str).unwrap_or("Tiephoid said no").to_string())
    }
}

const NOT_WAITING: &str = "Tiephoid isn't waiting for a connection. In Tiephoid: Options > Extensions, then Connect";
const NOT_US: &str = "The program waiting there isn't this copy of Tiephoid (use the command shown in Tiephoid under Options > Extensions)";
const TAKEN: &str = "another Tiephoid window (or another program) already holds the link: close it or disconnect there first";

#[cfg(windows)]
pub use win as sys;

/// Windows: a named pipe, open to this user only, not over the network.
#[cfg(windows)]
pub mod win {
    use super::Duplex;
    use std::ffi::c_void;
    use std::io;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Instant;

    pub type Handle = *mut c_void;
    pub const INVALID: Handle = -1isize as Handle;
    const PENDING: i32 = 997;

    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u64,
        event: Handle,
    }
    #[repr(C)]
    pub struct SecurityAttributes {
        pub len: u32,
        pub descriptor: *mut c_void,
        pub inherit: i32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateNamedPipeW(name: *const u16, open: u32, mode: u32, instances: u32, out: u32, inn: u32, timeout: u32, sa: *const SecurityAttributes) -> Handle;
        fn ConnectNamedPipe(h: Handle, o: *mut Overlapped) -> i32;
        fn DisconnectNamedPipe(h: Handle) -> i32;
        fn GetNamedPipeServerProcessId(h: Handle, pid: *mut u32) -> i32;
        pub fn CreateFileW(name: *const u16, access: u32, share: u32, sa: *const SecurityAttributes, how: u32, flags: u32, template: Handle) -> Handle;
        fn ReadFile(h: Handle, buf: *mut u8, len: u32, got: *mut u32, o: *mut Overlapped) -> i32;
        fn WriteFile(h: Handle, buf: *const u8, len: u32, put: *mut u32, o: *mut Overlapped) -> i32;
        fn GetOverlappedResult(h: Handle, o: *mut Overlapped, n: *mut u32, wait: i32) -> i32;
        fn CancelIoEx(h: Handle, o: *mut Overlapped) -> i32;
        fn CreateEventW(sa: *const SecurityAttributes, manual: i32, set: i32, name: *const u16) -> Handle;
        fn SetEvent(h: Handle) -> i32;
        fn WaitForMultipleObjects(n: u32, h: *const Handle, all: i32, ms: u32) -> u32;
        pub fn CloseHandle(h: Handle) -> i32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn QueryFullProcessImageNameW(h: Handle, flags: u32, name: *mut u16, len: *mut u32) -> i32;
        fn GetCurrentProcess() -> Handle;
        pub fn LocalFree(p: *mut c_void) -> *mut c_void;
    }
    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(p: Handle, access: u32, t: *mut Handle) -> i32;
        fn GetTokenInformation(t: Handle, class: i32, buf: *mut c_void, len: u32, need: *mut u32) -> i32;
        fn ConvertSidToStringSidW(sid: *mut c_void, out: *mut *mut u16) -> i32;
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(t: *const u16, rev: u32, out: *mut *mut c_void, len: *mut u32) -> i32;
    }
    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptGenRandom(alg: Handle, buf: *mut u8, len: u32, flags: u32) -> i32;
    }

    pub fn wide(t: &str) -> Vec<u16> {
        t.encode_utf16().chain([0]).collect()
    }

    /// Random bytes from the system.
    pub fn random(buf: &mut [u8]) -> io::Result<()> {
        // SAFETY: fills exactly buf; 2 = the system's preferred generator (no algorithm handle).
        let r = unsafe { BCryptGenRandom(std::ptr::null_mut(), buf.as_mut_ptr(), buf.len() as u32, 2) };
        if r == 0 {
            Ok(())
        } else {
            Err(io::Error::other("no random numbers from the system"))
        }
    }

    /// Closed when dropped.
    pub struct Owned(pub Handle);
    // SAFETY: kernel handles may be used from any thread.
    unsafe impl Send for Owned {}
    // SAFETY: as above; the handle itself never changes.
    unsafe impl Sync for Owned {}
    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: owned, closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    fn event() -> io::Result<Owned> {
        // SAFETY: a plain manual-reset event without a name.
        let h = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Owned(h))
    }

    /// A security id as text ("S-1-5-21-...").
    ///
    /// # Safety
    /// `sid` must point to a valid security id.
    pub unsafe fn sid_text(sid: *mut c_void) -> io::Result<String> {
        let mut out = std::ptr::null_mut();
        if ConvertSidToStringSidW(sid, &mut out) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut n = 0;
        while *out.add(n) != 0 {
            n += 1;
        }
        let r = String::from_utf16_lossy(std::slice::from_raw_parts(out, n));
        LocalFree(out.cast());
        Ok(r)
    }

    /// This user's id.
    pub fn user_sid() -> io::Result<String> {
        // SAFETY: the buffer is as large as said and aligned for a TOKEN_USER, whose first
        // field points to the id inside the same buffer.
        unsafe {
            let mut t = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), 8, &mut t) == 0 {
                return Err(io::Error::last_os_error());
            }
            let t = Owned(t);
            let mut buf = [0u64; 64];
            let mut need = 0;
            if GetTokenInformation(t.0, 1, buf.as_mut_ptr().cast(), 512, &mut need) == 0 {
                return Err(io::Error::last_os_error());
            }
            sid_text(buf.as_ptr().cast::<*mut c_void>().read())
        }
    }

    pub fn door_name(what: &str) -> io::Result<String> {
        Ok(format!(r"\\.\pipe\tiephoid-{what}-{}", user_sid()?))
    }

    /// A security descriptor from its text; freed when dropped.
    pub struct Descriptor(pub *mut c_void);
    impl Descriptor {
        pub fn new(text: &str) -> io::Result<Descriptor> {
            let t = wide(text);
            let mut sd = std::ptr::null_mut();
            // SAFETY: zero-ended text; the result is freed with LocalFree as documented.
            if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(t.as_ptr(), 1, &mut sd, std::ptr::null_mut()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Descriptor(sd))
        }
    }
    impl Drop for Descriptor {
        fn drop(&mut self) {
            // SAFETY: made by the system for us, freed once.
            unsafe { LocalFree(self.0) };
        }
    }

    /// A pipe end. Reads and writes go on at once and can both be ended by `shut`.
    struct Pipe {
        h: Owned,
        stop: Owned,
        server: bool,
        shut: AtomicBool,
    }

    impl Pipe {
        /// Waits for an operation that was started (`started`: what the call returned).
        fn finish(&self, o: &mut Overlapped, started: i32, until: Option<Instant>) -> io::Result<usize> {
            // SAFETY: `o` is the operation's own, alive until it is over: every way out of here
            // either saw it finish or cancelled it and waited for that.
            unsafe {
                if started == 0 {
                    let e = io::Error::last_os_error();
                    if e.raw_os_error() != Some(PENDING) {
                        return Err(e);
                    }
                    let ms = until.map_or(u32::MAX, |t| t.saturating_duration_since(Instant::now()).as_millis().min(1 << 30) as u32);
                    let w = WaitForMultipleObjects(2, [o.event, self.stop.0].as_ptr(), 0, ms);
                    if w != 0 {
                        CancelIoEx(self.h.0, o);
                        let mut n = 0;
                        GetOverlappedResult(self.h.0, o, &mut n, 1);
                        return Err(if w == 1 { io::Error::new(io::ErrorKind::UnexpectedEof, "it was ended") } else { io::Error::new(io::ErrorKind::TimedOut, "it took too long") });
                    }
                }
                let mut n = 0;
                if GetOverlappedResult(self.h.0, o, &mut n, 1) == 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(n as usize)
            }
        }
    }

    fn gone(e: io::Error) -> io::Error {
        // Broken / not connected / being closed: the other side left.
        match e.raw_os_error() {
            Some(109 | 232 | 233) => io::Error::new(io::ErrorKind::UnexpectedEof, "it ended"),
            _ => e,
        }
    }

    impl Duplex for Pipe {
        fn read(&self, buf: &mut [u8], until: Option<Instant>) -> io::Result<usize> {
            if self.shut.load(Ordering::Relaxed) {
                return Ok(0);
            }
            let ev = event()?;
            let mut o = Overlapped { internal: 0, internal_high: 0, offset: 0, event: ev.0 };
            // SAFETY: buf and o outlive the operation (finish waits for its end).
            let r = unsafe { ReadFile(self.h.0, buf.as_mut_ptr(), buf.len() as u32, std::ptr::null_mut(), &mut o) };
            self.finish(&mut o, r, until).map_err(gone)
        }

        fn write_all(&self, mut data: &[u8]) -> io::Result<()> {
            // (A program that doesn't read its answers for this long is let go.)
            let until = Instant::now() + std::time::Duration::from_secs(10);
            while !data.is_empty() {
                if self.shut.load(Ordering::Relaxed) {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                let ev = event()?;
                let mut o = Overlapped { internal: 0, internal_high: 0, offset: 0, event: ev.0 };
                let n = data.len().min(1 << 16);
                // SAFETY: as in read.
                let r = unsafe { WriteFile(self.h.0, data.as_ptr(), n as u32, std::ptr::null_mut(), &mut o) };
                let put = self.finish(&mut o, r, Some(until)).map_err(gone)?;
                data = &data[put..];
            }
            Ok(())
        }

        fn shut(&self) {
            if !self.shut.swap(true, Ordering::Relaxed) {
                // SAFETY: our own event and pipe, both open as long as self.
                unsafe {
                    SetEvent(self.stop.0);
                    if self.server {
                        DisconnectNamedPipe(self.h.0);
                    }
                }
            }
        }
    }

    pub struct Listener {
        name: Vec<u16>,
        /// The pipe for the next one to come (made at once, so the name is ours from the start).
        next: std::cell::RefCell<Option<Owned>>,
    }

    impl Listener {
        pub fn new(name: &str) -> io::Result<Listener> {
            let l = Listener { name: wide(name), next: Default::default() };
            let first = l.make()?;
            *l.next.borrow_mut() = Some(first);
            Ok(l)
        }

        fn make(&self) -> io::Result<Owned> {
            // Only this user; nobody over the network; nothing of lower rights (a boxed
            // extension, a web page's process) may read or write it.
            let sd = Descriptor::new(&format!("D:P(D;;GA;;;NU)(A;;GA;;;{})S:(ML;;NRNW;;;ME)", user_sid()?))?;
            let sa = SecurityAttributes { len: std::mem::size_of::<SecurityAttributes>() as u32, descriptor: sd.0, inherit: 0 };
            // Both ways (3), overlapped, the first of its name; bytes, no remote clients (8); one at a time.
            // SAFETY: the name ends with a zero; sa and its descriptor outlive the call.
            let h = unsafe { CreateNamedPipeW(self.name.as_ptr(), 3 | 0x4000_0000 | 0x0008_0000, 8, 1, 1 << 16, 1 << 16, 0, &sa) };
            if h == INVALID {
                let e = io::Error::last_os_error();
                return Err(match e.raw_os_error() {
                    // Access denied / all instances busy: someone has the name.
                    Some(5 | 231) => io::Error::other(super::TAKEN),
                    _ => e,
                });
            }
            Ok(Owned(h))
        }

        /// The next one to come; None when the time is up or `halt` is set.
        pub fn accept(&self, halt: &AtomicBool, until: Instant) -> io::Result<Option<Arc<dyn Duplex>>> {
            let h = match self.next.borrow_mut().take() {
                Some(h) => h,
                None => self.make()?,
            };
            let p = Pipe { h, stop: event()?, server: true, shut: AtomicBool::new(false) };
            let ev = event()?;
            let mut o = Overlapped { internal: 0, internal_high: 0, offset: 0, event: ev.0 };
            // SAFETY: o lives until the operation is over: finished, or cancelled and waited for.
            unsafe {
                if ConnectNamedPipe(p.h.0, &mut o) == 0 {
                    let e = io::Error::last_os_error();
                    match e.raw_os_error() {
                        Some(535) => {} // already there
                        Some(PENDING) => loop {
                            let mut n = 0;
                            if WaitForMultipleObjects(1, [ev.0].as_ptr(), 0, 100) == 0 {
                                if GetOverlappedResult(p.h.0, &mut o, &mut n, 1) == 0 {
                                    return Err(io::Error::last_os_error());
                                }
                                break;
                            }
                            if halt.load(Ordering::Relaxed) || Instant::now() >= until {
                                CancelIoEx(p.h.0, &mut o);
                                GetOverlappedResult(p.h.0, &mut o, &mut n, 1);
                                return Ok(None);
                            }
                        },
                        _ => return Err(e),
                    }
                }
            }
            Ok(Some(Arc::new(p)))
        }
    }

    /// The program file of a process.
    fn program_of(pid: u32) -> Option<std::path::PathBuf> {
        // SAFETY: the handle is closed by Owned; n is the buffer's size in characters.
        unsafe {
            let h = OpenProcess(0x1000, 0, pid);
            if h.is_null() {
                return None;
            }
            let h = Owned(h);
            let mut b = [0u16; 1024];
            let mut n = b.len() as u32;
            (QueryFullProcessImageNameW(h.0, 0, b.as_mut_ptr(), &mut n) != 0).then(|| String::from_utf16_lossy(&b[..n as usize]).into())
        }
    }

    pub fn connect(name: &str) -> Result<Arc<dyn Duplex>, String> {
        let w = wide(name);
        // Read + write, existing only, overlapped; the other side may learn who we are but not act as us.
        // SAFETY: a zero-ended name, no attributes, no template.
        let h = unsafe { CreateFileW(w.as_ptr(), 0xC000_0000, 0, std::ptr::null(), 3, 0x4000_0000 | 0x0010_0000 | 0x0001_0000, std::ptr::null_mut()) };
        if h == INVALID {
            return Err(super::NOT_WAITING.into());
        }
        let h = Owned(h);
        // The code goes to Tiephoid only: the program at the other end must be this very program.
        let mut pid = 0;
        // SAFETY: h is an open pipe.
        let known = unsafe { GetNamedPipeServerProcessId(h.0, &mut pid) } != 0;
        let file = |p: std::path::PathBuf| std::fs::canonicalize(&p).unwrap_or(p);
        let theirs = known.then(|| program_of(pid)).flatten().map(file);
        if theirs.is_none() || theirs != std::env::current_exe().ok().map(file) {
            return Err(super::NOT_US.into());
        }
        let stop = event().map_err(|e| e.to_string())?;
        Ok(Arc::new(Pipe { h, stop, server: false, shut: AtomicBool::new(false) }))
    }
}

#[cfg(unix)]
pub use unix as sys;

/// Linux: a socket in this user's own runtime folder, only for this user.
#[cfg(unix)]
pub mod unix {
    use super::Duplex;
    use std::io::{self, Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    extern "C" {
        fn geteuid() -> u32;
        fn getsockopt(fd: i32, level: i32, name: i32, val: *mut u8, len: *mut u32) -> i32;
    }

    fn me() -> u32 {
        // SAFETY: takes nothing, never fails.
        unsafe { geteuid() }
    }

    pub fn random(buf: &mut [u8]) -> io::Result<()> {
        std::fs::File::open("/dev/urandom")?.read_exact(buf)
    }

    pub fn door_name(what: &str) -> io::Result<String> {
        let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|d| d.is_absolute()).or_else(crate::app::prefs::config_dir);
        let dir = base.ok_or_else(|| io::Error::other("no folder for the link"))?.join("tiephoid-link");
        Ok(dir.join(format!("{what}.sock")).to_string_lossy().into_owned())
    }

    /// (process, user) at the other end.
    fn peer(s: &UnixStream) -> io::Result<(i32, u32)> {
        let mut c = [0u32; 3];
        let mut n = 12u32;
        // SAFETY: SOL_SOCKET (1), SO_PEERCRED (17) fills a struct of three 32-bit values.
        if unsafe { getsockopt(s.as_raw_fd(), 1, 17, c.as_mut_ptr().cast(), &mut n) } != 0 || n != 12 {
            return Err(io::Error::last_os_error());
        }
        Ok((c[0] as i32, c[1]))
    }

    struct Sock(UnixStream);

    impl Duplex for Sock {
        fn read(&self, buf: &mut [u8], until: Option<Instant>) -> io::Result<usize> {
            let left = until.map(|t| t.saturating_duration_since(Instant::now()).max(Duration::from_millis(1)));
            self.0.set_read_timeout(left)?;
            loop {
                match (&self.0).read(buf) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    r => return r,
                }
            }
        }
        fn write_all(&self, data: &[u8]) -> io::Result<()> {
            self.0.set_write_timeout(Some(Duration::from_secs(10)))?;
            (&self.0).write_all(data)
        }
        fn shut(&self) {
            let _ = self.0.shutdown(std::net::Shutdown::Both); // already gone: fine
        }
    }

    pub struct Listener(UnixListener, PathBuf);

    impl Listener {
        pub fn new(name: &str) -> io::Result<Listener> {
            let p = PathBuf::from(name);
            let dir = p.parent().ok_or_else(|| io::Error::other("no folder for the link"))?;
            std::fs::create_dir_all(dir)?;
            // The folder must really be ours, and closed to everyone else.
            let m = std::fs::symlink_metadata(dir)?;
            if !m.is_dir() || m.uid() != me() {
                return Err(io::Error::other("the folder for the link isn't private"));
            }
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
            if UnixStream::connect(&p).is_ok() {
                return Err(io::Error::other(super::TAKEN));
            }
            let _ = std::fs::remove_file(&p); // left over from a crash, or not there
            let l = UnixListener::bind(&p)?;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600))?;
            l.set_nonblocking(true)?;
            Ok(Listener(l, p))
        }

        pub fn accept(&self, halt: &AtomicBool, until: Instant) -> io::Result<Option<Arc<dyn Duplex>>> {
            loop {
                match self.0.accept() {
                    Ok((s, _)) => {
                        if peer(&s).map(|p| p.1).ok() != Some(me()) {
                            continue; // another user: not even a try
                        }
                        s.set_nonblocking(false)?;
                        return Ok(Some(Arc::new(Sock(s))));
                    }
                    Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {}
                    Err(e) => return Err(e),
                }
                if halt.load(Ordering::Relaxed) || Instant::now() >= until {
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.1); // best effort: the next door clears it
        }
    }

    pub fn connect(name: &str) -> Result<Arc<dyn Duplex>, String> {
        let s = UnixStream::connect(Path::new(name)).map_err(|_| super::NOT_WAITING.to_string())?;
        // The code goes to Tiephoid only: this user's, and this very program.
        let (pid, uid) = peer(&s).map_err(|e| e.to_string())?;
        let theirs = std::fs::read_link(format!("/proc/{pid}/exe")).ok();
        if uid != me() || theirs.is_none() || theirs != std::env::current_exe().ok() {
            return Err(super::NOT_US.into());
        }
        Ok(Arc::new(Sock(s)))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn wait<T>(mut f: impl FnMut() -> Option<T>) -> T {
        let t0 = Instant::now();
        loop {
            if let Some(v) = f() {
                return v;
            }
            assert!(t0.elapsed() < Duration::from_secs(15), "took too long");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    pub fn name(what: &str) -> String {
        sys::door_name(&format!("test-{what}-{}", std::process::id())).unwrap()
    }

    #[test]
    fn codes() {
        let (a, b) = (new_code().unwrap(), new_code().unwrap());
        assert_ne!(a, b);
        assert_eq!(a.len(), 11);
        assert!(same_code(&a, &a.to_lowercase().replace('-', " ")));
        assert!(!same_code(&a, &b) && !same_code("", "") && !same_code(&a, &a[..10]));
    }

    /// The right code gets in, lines go both ways at once, and the door is gone.
    #[test]
    fn one_program_gets_in_with_the_code() {
        let n = name("in");
        let door = Door::open(&n, "ABCDE-FGHJK", 60).unwrap();
        assert!(Door::open(&n, "ABCDE-FGHJK", 60).is_err(), "the name is taken");
        // (On Linux that look at the door was itself a visit, and used a try.)
        wait(|| knock(&n, "ABCDE-FGHJX", "x").err().filter(|e| e.starts_with("that isn't")));
        assert!(matches!(wait(|| door.poll()), AtDoor::Wrong(_)));
        let far = wait(|| knock(&n, "abcdefghjk", "A \u{202e}pro\ngram").ok());
        let (who, wire) = wait(|| match door.poll()? {
            AtDoor::In(w, wire) => Some((w, wire)),
            AtDoor::Wrong(_) => None,
            AtDoor::Shut(w) => panic!("{w}"),
        });
        assert_eq!(who, "A pro gram");
        // A read is waiting on our side while we write: neither holds the other up.
        wire.send(&s("hello"));
        assert_eq!(Lines::default().next(&*far, Some(Instant::now() + Duration::from_secs(5))).unwrap(), "\"hello\"");
        far.write_all(b"one\r\n\ntwo\n").unwrap();
        let line = || {
            wait(|| {
                wire.poll().map(|m| match m {
                    In::Line(l) => l,
                    In::Closed(w) => format!("closed: {w}"),
                })
            })
        };
        assert_eq!((line(), line()), ("one".into(), "two".into()));
        assert!(knock(&n, "abcdefghjk", "late").is_err(), "nobody else gets in");
        drop(wire);
        assert!(Lines::default().next(&*far, Some(Instant::now() + Duration::from_secs(5))).is_err(), "ended on the other side too");
    }

    #[test]
    fn wrong_codes_shut_the_door() {
        let n = name("wrong");
        let door = Door::open(&n, "ABCDE-FGHJK", 60).unwrap();
        for left in (0..TRIES).rev() {
            wait(|| knock(&n, "nope", "x").err().filter(|e| e.starts_with("that isn't")));
            let at = wait(|| door.poll());
            assert!(matches!(&at, AtDoor::Wrong(l) if *l == left) || matches!(&at, AtDoor::Shut(w) if left == 0 && w.contains("wrong")), "{left} left");
        }
        assert!(knock(&n, "ABCDE-FGHJK", "x").is_err(), "the right code is too late");
    }

    #[test]
    fn the_door_shuts_by_itself_and_when_dropped() {
        let n = name("time");
        let door = Door::open(&n, "ABCDE-FGHJK", 0).unwrap();
        assert!(matches!(wait(|| door.poll()), AtDoor::Shut(_)));
        drop(door);
        let door = wait(|| Door::open(&n, "ABCDE-FGHJK", 60).ok());
        drop(door);
        wait(|| Door::open(&n, "ABCDE-FGHJK", 60).ok());
    }

    #[test]
    fn too_long_a_line_ends_it() {
        let n = name("long");
        let door = Door::open(&n, "ABCDE-FGHJK", 60).unwrap();
        let far = knock(&n, "ABCDEFGHJK", "x").unwrap();
        let AtDoor::In(_, wire) = wait(|| door.poll()) else { panic!() };
        let _ = far.write_all(&vec![b'a'; MAX_LINE + 20_000]); // may be cut off half way
        assert!(matches!(wait(|| wire.poll()), In::Closed(w) if w.contains("too long")));
    }
}
