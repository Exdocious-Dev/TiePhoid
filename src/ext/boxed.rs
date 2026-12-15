//! Starts an extension's program in a box of its own.
//!
//! On Windows the box is an app container: the program can read its own folder
//! and what every boxed app may read of the system, and nothing of the
//! person's: no documents, no projects, no settings, no other programs. It has
//! a small folder of its own for what it wants to keep, deleted with it. No
//! internet unless that was allowed, no second program, no window tricks
//! (clipboard, other windows), limited memory, and it ends with Tiephoid. All
//! it has is its input and output, which lead to `rules`.
//!
//! Where there is no box (Linux, until one is written and proven there: kernel
//! file and system call limits), extensions aren't started at all.

use super::link::Duplex;
use std::path::Path;
use std::sync::Arc;

/// Whether this system has the box.
pub const HAVE: bool = cfg!(windows);

#[cfg(not(windows))]
pub fn start(_dir: &Path, _program: &str, _id: &str, _network: bool) -> Result<Arc<dyn Duplex>, String> {
    Err("Extensions can't be boxed in on this system yet, so they aren't started".into())
}

#[cfg(not(windows))]
pub fn forget(_dir: &Path, _id: &str) {}

#[cfg(windows)]
pub use win::{forget, start};

#[cfg(windows)]
mod win {
    use super::super::link::win::{sid_text, user_sid, wide, CreateFileW, Descriptor, Handle, Owned, SecurityAttributes, INVALID};
    use super::*;
    use std::ffi::c_void;
    use std::fs::File;
    use std::io::{self, Read, Write};
    use std::os::windows::io::FromRawHandle;
    use std::time::Instant;

    /// The most memory an extension may use.
    const MAX_MEMORY: usize = 1 << 30;

    #[repr(C)]
    struct StartupInfoEx {
        cb: u32,
        reserved: *mut u16,
        desktop: *mut u16,
        title: *mut u16,
        place: [u32; 7],
        flags: u32,
        show: u16,
        cb2: u16,
        reserved2: *mut u8,
        std_in: Handle,
        std_out: Handle,
        std_err: Handle,
        attributes: *mut c_void,
    }
    #[repr(C)]
    struct ProcessInfo {
        process: Handle,
        thread: Handle,
        pid: u32,
        tid: u32,
    }
    #[repr(C)]
    struct SidAndAttributes {
        sid: *mut c_void,
        attributes: u32,
    }
    #[repr(C)]
    struct Capabilities {
        container: *mut c_void,
        list: *mut SidAndAttributes,
        count: u32,
        reserved: u32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct JobLimits {
        process_time: i64,
        job_time: i64,
        flags: u32,
        min_set: usize,
        max_set: usize,
        active: u32,
        affinity: usize,
        priority: u32,
        scheduling: u32,
        io: [u64; 6],
        process_memory: usize,
        job_memory: usize,
        peak_process: usize,
        peak_job: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreatePipe(r: *mut Handle, w: *mut Handle, sa: *const SecurityAttributes, size: u32) -> i32;
        fn SetHandleInformation(h: Handle, mask: u32, flags: u32) -> i32;
        fn CreateJobObjectW(sa: *const SecurityAttributes, name: *const u16) -> Handle;
        fn SetInformationJobObject(job: Handle, class: i32, info: *const c_void, len: u32) -> i32;
        fn AssignProcessToJobObject(job: Handle, p: Handle) -> i32;
        fn TerminateJobObject(job: Handle, code: u32) -> i32;
        fn TerminateProcess(p: Handle, code: u32) -> i32;
        fn ResumeThread(t: Handle) -> u32;
        fn InitializeProcThreadAttributeList(l: *mut c_void, n: u32, flags: u32, size: *mut usize) -> i32;
        fn UpdateProcThreadAttribute(l: *mut c_void, flags: u32, what: usize, val: *const c_void, size: usize, prev: *mut c_void, ret: *mut usize) -> i32;
        fn DeleteProcThreadAttributeList(l: *mut c_void);
        fn CreateProcessW(app: *const u16, cmd: *mut u16, pa: *const c_void, ta: *const c_void, inherit: i32, flags: u32, env: *const c_void, dir: *const u16, si: *const StartupInfoEx, pi: *mut ProcessInfo) -> i32;
    }
    #[link(name = "advapi32")]
    extern "system" {
        fn CreateWellKnownSid(kind: i32, domain: *const c_void, sid: *mut c_void, len: *mut u32) -> i32;
        fn FreeSid(sid: *mut c_void) -> *mut c_void;
        fn GetSecurityDescriptorDacl(sd: *const c_void, present: *mut i32, acl: *mut *mut c_void, defaulted: *mut i32) -> i32;
        fn SetNamedSecurityInfoW(name: *const u16, kind: i32, what: u32, owner: *const c_void, group: *const c_void, dacl: *const c_void, sacl: *const c_void) -> u32;
    }
    #[link(name = "userenv")]
    extern "system" {
        fn CreateAppContainerProfile(name: *const u16, shown: *const u16, about: *const u16, caps: *const c_void, n: u32, sid: *mut *mut c_void) -> i32;
        fn DeriveAppContainerSidFromAppContainerName(name: *const u16, sid: *mut *mut c_void) -> i32;
        fn DeleteAppContainerProfile(name: *const u16) -> i32;
    }

    /// The container's security id, freed when dropped.
    struct Sid(*mut c_void);
    impl Drop for Sid {
        fn drop(&mut self) {
            // SAFETY: from DeriveAppContainerSidFromAppContainerName, freed once with FreeSid as documented.
            unsafe { FreeSid(self.0) };
        }
    }

    /// The running program: its input and output, and the job that ends it.
    struct Child {
        input: File,
        output: File,
        job: Owned,
    }

    impl Duplex for Child {
        fn read(&self, buf: &mut [u8], _until: Option<Instant>) -> io::Result<usize> {
            match (&self.output).read(buf) {
                Err(e) if e.raw_os_error() == Some(109) => Ok(0), // its end closed
                r => r,
            }
        }
        fn write_all(&self, data: &[u8]) -> io::Result<()> {
            (&self.input).write_all(data)
        }
        fn shut(&self) {
            // Ends it for good; its pipes close with it, which wakes a waiting read or write.
            // SAFETY: our own job handle, open as long as self.
            unsafe { TerminateJobObject(self.job.0, 1) };
        }
    }
    impl Drop for Child {
        fn drop(&mut self) {
            self.shut();
        }
    }

    fn os(what: &str) -> String {
        format!("The extension couldn't be boxed in, so it wasn't started ({what}: {})", io::Error::last_os_error())
    }

    /// A pipe whose `child` end (0: the reading one, 1: the writing one) can be given to the program.
    fn pipe(child: usize) -> Result<(Owned, Owned), String> {
        let sa = SecurityAttributes { len: std::mem::size_of::<SecurityAttributes>() as u32, descriptor: std::ptr::null_mut(), inherit: 1 };
        let (mut r, mut w) = (std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: both results are owned right away; our own end is taken off the inheritable ones.
        unsafe {
            if CreatePipe(&mut r, &mut w, &sa, 1 << 16) == 0 {
                return Err(os("pipe"));
            }
            let (r, w) = (Owned(r), Owned(w));
            if SetHandleInformation(if child == 0 { w.0 } else { r.0 }, 1, 0) == 0 {
                return Err(os("pipe"));
            }
            Ok((r, w))
        }
    }

    /// Our end of a pipe as a file.
    fn file(h: Owned) -> File {
        let raw = h.0;
        std::mem::forget(h);
        // SAFETY: the handle is ours alone; the File closes it.
        unsafe { File::from_raw_handle(raw) }
    }

    /// The box is named after the extension and its place, so two copies of Tiephoid don't share one.
    fn box_name(dir: &Path, id: &str) -> Vec<u16> {
        let place = crate::app::passphrase::sha256(dir.to_string_lossy().to_lowercase().as_bytes());
        // (64 characters at most: the id is 40 or less.)
        wide(&format!("Tiephoid.{id}.{:02x}{:02x}{:02x}{:02x}", place[0], place[1], place[2], place[3]))
    }

    /// The box and what the extension kept in it are deleted (it was removed).
    pub fn forget(dir: &Path, id: &str) {
        // SAFETY: a zero-ended name; a box that was never made is fine.
        unsafe { DeleteAppContainerProfile(box_name(dir, id).as_ptr()) };
    }

    /// Starts `program` in `dir`, boxed in. Nothing starts unless every wall of the box is up.
    pub fn start(dir: &Path, program: &str, id: &str, network: bool) -> Result<Arc<dyn Duplex>, String> {
        let name = box_name(dir, id);
        let shown = wide("Tiephoid extension");
        let mut sid = std::ptr::null_mut();
        // Registered with the system the first time (which gives it a small folder of its own to
        // keep things in), known from then on.
        // SAFETY: zero-ended texts, no capabilities yet; the id is freed by Sid.
        unsafe {
            let made = CreateAppContainerProfile(name.as_ptr(), shown.as_ptr(), shown.as_ptr(), std::ptr::null(), 0, &mut sid);
            if made as u32 == 0x8007_00B7 && DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid) != 0 || sid.is_null() {
                return Err(format!("The extension couldn't be boxed in, so it wasn't started (its name: {:08x})", made));
            }
        }
        let sid = Sid(sid);

        // Its own folder: it may read and run what is there, not write; you keep all rights.
        // SAFETY: a valid id from above.
        let box_id = unsafe { sid_text(sid.0) }.map_err(|e| e.to_string())?;
        let you = user_sid().map_err(|e| e.to_string())?;
        let sd = Descriptor::new(&format!("D:AI(A;OICI;0x1200a9;;;{box_id})(A;OICI;FA;;;{you})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)")).map_err(|e| e.to_string())?;
        let folder = wide(&dir.to_string_lossy());
        // SAFETY: the access list lives inside sd, which outlives the calls; kind 1 = a file, 4 = its access list.
        unsafe {
            let (mut present, mut acl, mut def) = (0, std::ptr::null_mut(), 0);
            if GetSecurityDescriptorDacl(sd.0, &mut present, &mut acl, &mut def) == 0 || present == 0 || acl.is_null() {
                return Err(os("its folder"));
            }
            let e = SetNamedSecurityInfoW(folder.as_ptr(), 1, 4, std::ptr::null(), std::ptr::null(), acl, std::ptr::null());
            if e != 0 {
                return Err(format!("The extension's folder couldn't be opened to it: {}", io::Error::from_raw_os_error(e as i32)));
            }
        }

        // The job: ends with Tiephoid, one program, limited memory, nothing with other windows.
        // SAFETY: plain structures of the documented layout and size.
        let job = unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err(os("job"));
            }
            let job = Owned(job);
            // kill on close, die on an unhandled error, active count, process memory
            let lim = JobLimits { flags: 0x2000 | 0x400 | 0x8 | 0x100, active: 1, process_memory: MAX_MEMORY, ..Default::default() };
            if SetInformationJobObject(job.0, 9, (&lim as *const JobLimits).cast(), std::mem::size_of::<JobLimits>() as u32) == 0 {
                return Err(os("limits"));
            }
            // Other programs' handles, clipboard, system settings, display, atoms, desktops, shutting down.
            let ui: u32 = 0xFF;
            if SetInformationJobObject(job.0, 4, (&ui as *const u32).cast(), 4) == 0 {
                return Err(os("window limits"));
            }
            job
        };

        let (child_in, our_in) = pipe(0)?;
        let (our_out, child_out) = pipe(1)?;
        let sa = SecurityAttributes { len: std::mem::size_of::<SecurityAttributes>() as u32, descriptor: std::ptr::null_mut(), inherit: 1 };
        let nul = wide("NUL");
        // SAFETY: opens the null device for writing, inheritable.
        let nul = unsafe { CreateFileW(nul.as_ptr(), 0x4000_0000, 3, &sa, 3, 0, std::ptr::null_mut()) };
        if nul == INVALID {
            return Err(os("its messages"));
        }
        let nul = Owned(nul);

        // The internet, only if allowed (85 = WinCapabilityInternetClientSid: outgoing only).
        let mut net_sid = [0u64; 9];
        let mut n = 72u32;
        // SAFETY: the buffer is SECURITY_MAX_SID_SIZE (68) or more, aligned.
        if network && unsafe { CreateWellKnownSid(85, std::ptr::null(), net_sid.as_mut_ptr().cast(), &mut n) } == 0 {
            return Err(os("the internet"));
        }
        let mut caps = [SidAndAttributes { sid: net_sid.as_mut_ptr().cast(), attributes: 4 }];
        let sec = Capabilities { container: sid.0, list: if network { caps.as_mut_ptr() } else { std::ptr::null_mut() }, count: network as u32, reserved: 0 };
        // Only these three handles reach the program.
        let handles = [child_in.0, child_out.0, nul.0];
        let no_children: u32 = 1;

        let exe = dir.join(program);
        let app = wide(&exe.to_string_lossy());
        let mut cmd = wide(&format!("\"{}\"", exe.to_string_lossy()));
        // Its surroundings: where Windows is. (LOCALAPPDATA has to be named: the system turns it
        // into the box's own folder.)
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let drive = root.get(..2).unwrap_or("C:").to_string();
        let mut env: Vec<u16> = Vec::new();
        let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
        for (k, v) in [("LOCALAPPDATA", local), ("PATH", format!(r"{root}\System32")), ("SystemDrive", drive), ("SystemRoot", root), ("TIEPHOID_EXTENSION", "1".to_string())] {
            env.extend(wide(&format!("{k}={v}")));
        }
        env.push(0);

        // SAFETY: the attribute list has the size the system asked for, and everything it points
        // to (sec, caps, handles, no_children) lives until after CreateProcessW; every handle the
        // call gives back is owned at once; the program stays stopped until the job holds it.
        unsafe {
            let mut size = 0usize;
            InitializeProcThreadAttributeList(std::ptr::null_mut(), 3, 0, &mut size);
            let mut room = vec![0u64; size.div_ceil(8).max(1)];
            let list: *mut c_void = room.as_mut_ptr().cast();
            if InitializeProcThreadAttributeList(list, 3, 0, &mut size) == 0 {
                return Err(os("walls"));
            }
            let set = |what: usize, val: *const c_void, len: usize| UpdateProcThreadAttribute(list, 0, what, val, len, std::ptr::null_mut(), std::ptr::null_mut()) != 0;
            // Security capabilities (9), the handle list (2), no child processes (14).
            let walls = set(0x20009, (&sec as *const Capabilities).cast(), std::mem::size_of::<Capabilities>())
                && set(0x20002, handles.as_ptr().cast(), std::mem::size_of_val(&handles))
                && set(0x2000E, (&no_children as *const u32).cast(), 4);
            if !walls {
                let e = os("walls");
                DeleteProcThreadAttributeList(list);
                return Err(e);
            }
            let si = StartupInfoEx {
                cb: std::mem::size_of::<StartupInfoEx>() as u32,
                reserved: std::ptr::null_mut(),
                desktop: std::ptr::null_mut(),
                title: std::ptr::null_mut(),
                place: [0; 7],
                flags: 0x100, // the three handles below
                show: 0,
                cb2: 0,
                reserved2: std::ptr::null_mut(),
                std_in: child_in.0,
                std_out: child_out.0,
                std_err: nul.0,
                attributes: list,
            };
            let mut pi = ProcessInfo { process: std::ptr::null_mut(), thread: std::ptr::null_mut(), pid: 0, tid: 0 };
            // Stopped (4), no console (8), UTF-16 surroundings (0x400), attributes (0x80000).
            let ok = CreateProcessW(app.as_ptr(), cmd.as_mut_ptr(), std::ptr::null(), std::ptr::null(), 1, 0x4 | 0x8 | 0x400 | 0x8_0000, env.as_ptr().cast(), folder.as_ptr(), &si, &mut pi);
            let e = os("start");
            DeleteProcThreadAttributeList(list);
            if ok == 0 {
                return Err(e);
            }
            let (process, thread) = (Owned(pi.process), Owned(pi.thread));
            if AssignProcessToJobObject(job.0, process.0) == 0 || ResumeThread(thread.0) == u32::MAX {
                let e = os("job");
                TerminateProcess(process.0, 1);
                return Err(e);
            }
        }
        Ok(Arc::new(Child { input: file(our_in), output: file(our_out), job }))
    }
}
