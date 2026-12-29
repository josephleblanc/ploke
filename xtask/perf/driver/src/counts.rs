//! Counts of what this process does, taken where ploke cannot go around them: in the patched
//! Cozo, in the allocator, where the standard library opens files, and in the kernel.
//!
//! inotify alone cannot count opened files. It works on the build machine's overlay file system,
//! but the kernel merges an event with an equal one before it, so a file that is opened again
//! while it is still open counts once. Counting only what the standard library opens
//! would miss other ways. So that is counted, and inotify must not have seen more.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_char, c_int};
use std::io;
use std::mem::take;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};

use serde::Serialize;

use crate::Meter;
use crate::parts::Spent;

#[derive(Debug, thiserror::Error)]
pub enum CountError {
    #[error("{what}: {source}")]
    System {
        what: &'static str,
        source: io::Error,
    },
    #[error("no `rchar` in /proc/self/io")]
    BytesRead,
    #[error("the queue of inotify overflowed, so opened files were lost")]
    Overflow,
    #[error("{file} was opened {seen} times, but only {counted} times by the standard library")]
    OpenedAround {
        file: PathBuf,
        seen: u64,
        counted: u64,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct Counts {
    pub databases: u64,
    pub scripts: u64,
    pub imports: u64,
    pub visited: u64,
    pub written: u64,
    /// How often each file of the package was opened.
    pub opens: BTreeMap<PathBuf, u64>,
    pub bytes_read: u64,
    pub allocations: u64,
    pub allocated_bytes: u64,
    /// The most heap in use at one time.
    pub peak_bytes: u64,
    /// Heap in use at the end.
    pub live_bytes: u64,
    /// Branches and calls executed: see [`steps`].
    pub steps: u64,
}

/// The time between `open` and `close`, in which the work of the whole process is counted.
/// Only one can be open at a time.
pub struct Window {
    package: PathBuf,
    watch: Watch,
    start: Totals,
}

impl Window {
    /// `package` must be absolute and without symbolic links.
    pub fn open(package: &Path) -> Result<Self, CountError> {
        let mut files = BTreeMap::new();
        let mut folders = Vec::new();
        list(package, &mut folders, &mut files)?;
        let watch = Watch::new(folders)?;
        *OPENS.write().unwrap() = files;
        let package = package.to_path_buf();
        let (read_before, read_here) = bytes_read()?;
        PEAK_BYTES.store(LIVE_BYTES.load(Relaxed), Relaxed);
        let start = Totals {
            bytes_read: read_before + read_here,
            ..Totals::now()
        };
        Ok(Self {
            package,
            watch,
            start,
        })
    }

    pub fn close(self) -> Result<Counts, CountError> {
        let (start, end) = (&self.start, Totals::now());
        let peak_bytes = PEAK_BYTES.load(Relaxed) as u64;
        let live_bytes = LIVE_BYTES.load(Relaxed) as u64;
        let (bytes_read, _) = bytes_read()?;
        let files = take(&mut *OPENS.write().unwrap());
        let mut opens = BTreeMap::new();
        for (file, count) in files {
            let count = count.into_inner();
            if count > 0 {
                opens.insert(path(&file), count);
            }
        }
        for (file, seen) in self.watch.opened()? {
            let counted = opens.get(&file).copied().unwrap_or(0);
            if seen > counted {
                return Err(CountError::OpenedAround {
                    file,
                    seen,
                    counted,
                });
            }
        }
        let inside = |file: PathBuf| file.strip_prefix(&self.package).unwrap().to_path_buf();
        Ok(Counts {
            databases: end.databases - start.databases,
            scripts: end.scripts - start.scripts,
            imports: end.imports - start.imports,
            visited: end.visited - start.visited,
            written: end.written - start.written,
            opens: opens.into_iter().map(|(f, n)| (inside(f), n)).collect(),
            bytes_read: bytes_read - start.bytes_read,
            allocations: end.allocations - start.allocations,
            allocated_bytes: end.allocated_bytes - start.allocated_bytes,
            peak_bytes,
            live_bytes,
            steps: end.steps - start.steps,
        })
    }
}

impl Meter for Window {
    type Reading = Counts;
    type Error = CountError;
    const REPEATS: usize = 1;

    fn start(folder: &Path) -> Result<Self, CountError> {
        Self::open(folder)
    }

    fn stop(self) -> Result<Counts, CountError> {
        self.close()
    }

    fn spent() -> Spent {
        Spent {
            visited: cozo::counts::VISITED.get(),
            steps: steps(),
            allocated_bytes: ALLOCATED_BYTES.load(Relaxed),
            ..Spent::default()
        }
    }

    fn middle(mut readings: Vec<Counts>) -> Counts {
        readings.pop().expect("asked at least once")
    }
}

/// The totals since the start of the process.
struct Totals {
    databases: u64,
    scripts: u64,
    imports: u64,
    visited: u64,
    written: u64,
    bytes_read: u64,
    allocations: u64,
    allocated_bytes: u64,
    steps: u64,
}

impl Totals {
    /// Leaves out the bytes read. Finding them reads and allocates, so the caller decides when.
    fn now() -> Self {
        use cozo::counts::{DATABASES, IMPORTS, SCRIPTS, VISITED, WRITTEN};
        Self {
            databases: DATABASES.get(),
            scripts: SCRIPTS.get(),
            imports: IMPORTS.get(),
            visited: VISITED.get(),
            written: WRITTEN.get(),
            bytes_read: 0,
            allocations: ALLOCATIONS.load(Relaxed),
            allocated_bytes: ALLOCATED_BYTES.load(Relaxed),
            steps: steps(),
        }
    }
}

/// How often the counters were passed that `-C instrument-coverage` puts into the branches of all
/// packages. They stand in for instructions, which a virtual machine does not count. The standard
/// library and C code have none, so work that is only there does not show.
pub fn steps() -> u64 {
    // From the runtime that the compiler links in for that option.
    unsafe extern "C" {
        fn __llvm_profile_begin_counters() -> *const u64;
        fn __llvm_profile_end_counters() -> *const u64;
    }
    // SAFETY: these are the ends of one array. Other threads may write to it meanwhile. The
    // compiler's own additions to it are as little synchronized as this.
    let counters = unsafe {
        let first = __llvm_profile_begin_counters();
        let length = __llvm_profile_end_counters().offset_from(first) as usize;
        std::slice::from_raw_parts(first.cast::<Cell<u64>>(), length)
    };
    // A loop or a closure would be counted itself.
    counters.iter().map(Cell::get).sum()
}

/// The bytes that this process has read before this call, and those that the call itself read.
fn bytes_read() -> Result<(u64, u64), CountError> {
    let io = std::fs::read_to_string("/proc/self/io")
        .map_err(|source| system("/proc/self/io", source))?;
    let before = io
        .lines()
        .find_map(|line| line.strip_prefix("rchar: ")?.parse().ok())
        .ok_or(CountError::BytesRead)?;
    Ok((before, io.len() as u64))
}

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
static ALLOCATED_BYTES: AtomicU64 = AtomicU64::new(0);
static LIVE_BYTES: AtomicI64 = AtomicI64::new(0);
static PEAK_BYTES: AtomicI64 = AtomicI64::new(0);

/// The system's allocator. A block that grows or shrinks counts as a new one.
pub struct Heap;

fn allocated(bytes: usize, freed: usize) {
    ALLOCATIONS.fetch_add(1, Relaxed);
    ALLOCATED_BYTES.fetch_add(bytes as u64, Relaxed);
    let change = bytes as i64 - freed as i64;
    let live = LIVE_BYTES.fetch_add(change, Relaxed) + change;
    PEAK_BYTES.fetch_max(live, Relaxed);
}

// SAFETY: every call is passed on to `System` unchanged.
unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        allocated(layout.size(), 0);
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        allocated(layout.size(), 0);
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        allocated(size, layout.size());
        unsafe { System.realloc(block, layout, size) }
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        LIVE_BYTES.fetch_sub(layout.size() as i64, Relaxed);
        unsafe { System.dealloc(block, layout) }
    }
}

/// How often each file of the package was opened in the current window.
static OPENS: RwLock<BTreeMap<CString, AtomicU64>> = RwLock::new(BTreeMap::new());

/// Takes the place of the C library's function, which the standard library calls to open a file.
/// In C, `mode` is optional; on Linux an argument that was not passed is an unused register.
///
/// # Safety
/// As for `open64` in the C library.
#[unsafe(no_mangle)]
unsafe extern "C" fn open64(file: *const c_char, flags: c_int, mode: libc::mode_t) -> c_int {
    let call = libc::SYS_openat;
    let result = unsafe { libc::syscall(call, libc::AT_FDCWD, file, flags, mode) } as c_int;
    if result >= 0
        && let Some(count) = OPENS.read().unwrap().get(unsafe { CStr::from_ptr(file) })
    {
        count.fetch_add(1, Relaxed);
    }
    result
}

/// The files that inotify saw being opened in the folders of the package.
struct Watch {
    queue: OwnedFd,
    folders: BTreeMap<c_int, PathBuf>,
}

impl Watch {
    fn new(folders: Vec<PathBuf>) -> Result<Self, CountError> {
        let failed = |what| system(what, io::Error::last_os_error());
        let queue = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if queue < 0 {
            return Err(failed("inotify_init1"));
        }
        // SAFETY: the descriptor is new and nothing else owns it.
        let queue = unsafe { OwnedFd::from_raw_fd(queue) };
        let mut watched = BTreeMap::new();
        for folder in folders {
            // An event for closing keeps those for opening the same file again apart.
            let events = libc::IN_OPEN | libc::IN_CLOSE;
            let name = text(&folder);
            let id = unsafe { libc::inotify_add_watch(queue.as_raw_fd(), name.as_ptr(), events) };
            if id < 0 {
                return Err(failed("inotify_add_watch"));
            }
            watched.insert(id, folder);
        }
        Ok(Self {
            queue,
            folders: watched,
        })
    }

    fn opened(&self) -> Result<BTreeMap<PathBuf, u64>, CountError> {
        const HEAD: usize = size_of::<libc::inotify_event>();
        let mut opened = BTreeMap::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let queue = self.queue.as_raw_fd();
            let length = unsafe { libc::read(queue, buffer.as_mut_ptr().cast(), buffer.len()) };
            if length < 0 {
                let source = io::Error::last_os_error();
                return match source.kind() {
                    io::ErrorKind::WouldBlock => Ok(opened),
                    _ => Err(system("read of inotify", source)),
                };
            }
            let mut events = &buffer[..length as usize];
            while !events.is_empty() {
                // SAFETY: the kernel writes whole events, each a head and `len` bytes of name.
                let event: libc::inotify_event =
                    unsafe { std::ptr::read_unaligned(events.as_ptr().cast()) };
                let (this, rest) = events.split_at(HEAD + event.len as usize);
                events = rest;
                if event.mask & libc::IN_Q_OVERFLOW != 0 {
                    return Err(CountError::Overflow);
                }
                if event.mask & libc::IN_OPEN != 0 && event.mask & libc::IN_ISDIR == 0 {
                    let name = this[HEAD..].split(|byte| *byte == 0).next().unwrap();
                    let name = std::ffi::OsStr::from_bytes(name);
                    *opened
                        .entry(self.folders[&event.wd].join(name))
                        .or_default() += 1;
                }
            }
        }
    }
}

fn list(
    folder: &Path,
    folders: &mut Vec<PathBuf>,
    files: &mut BTreeMap<CString, AtomicU64>,
) -> Result<(), CountError> {
    let failed = |source| system("listing the package", source);
    folders.push(folder.to_path_buf());
    for entry in std::fs::read_dir(folder).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        if entry.file_type().map_err(failed)?.is_dir() {
            list(&entry.path(), folders, files)?;
        } else {
            files.insert(text(&entry.path()), AtomicU64::new(0));
        }
    }
    Ok(())
}

fn system(what: &'static str, source: io::Error) -> CountError {
    CountError::System { what, source }
}

fn text(path: &Path) -> CString {
    CString::new(path.as_os_str().as_bytes()).expect("a path from the system has no zero byte")
}

fn path(text: &CStr) -> PathBuf {
    PathBuf::from(std::ffi::OsStr::from_bytes(text.to_bytes()))
}
