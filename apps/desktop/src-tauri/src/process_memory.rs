//! What the process takes of the machine's memory: a counting allocator for
//! the program's own share, the system's number for a process, and the
//! processes of the web view.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

/// The system's allocator, counting the bytes in use ([`live_bytes`]).
pub(crate) struct Counting;

/// The count is spread over cells a cache line apart, so threads that
/// allocate at the same time do not wait for each other.
const CELLS: usize = 32;

#[repr(align(128))]
struct Live(AtomicI64);

static LIVE: [Live; CELLS] = [const { Live(AtomicI64::new(0)) }; CELLS];

fn count(bytes: i64) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    thread_local! {
        static CELL: Cell<Option<usize>> = const { Cell::new(None) };
    }
    // A thread that is ending has no cell any more: the first one will do.
    let cell = CELL
        .try_with(|cell| {
            cell.get().unwrap_or_else(|| {
                let next = NEXT.fetch_add(1, Ordering::Relaxed) % CELLS;
                cell.set(Some(next));
                next
            })
        })
        .unwrap_or(0);
    LIVE[cell].0.fetch_add(bytes, Ordering::Relaxed);
}

/// The bytes the program holds from its allocator now.
pub(crate) fn live_bytes() -> u64 {
    let sum: i64 = LIVE.iter().map(|cell| cell.0.load(Ordering::Relaxed)).sum();
    // The cells are not read at one instant, so a sum near zero can be off.
    sum.max(0).unsigned_abs()
}

// SAFETY: every call goes to the system's allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            count(layout.size() as i64);
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            count(layout.size() as i64);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        count(-(layout.size() as i64));
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new = unsafe { System.realloc(ptr, layout, new_size) };
        if !new.is_null() {
            count(new_size as i64 - layout.size() as i64);
        }
        new
    }
}

/// The memory of process `pid` in bytes, as the system's own monitor shows
/// it: files it only reads through a mapping do not count.
pub(crate) fn process_bytes(pid: u32) -> Option<u64> {
    platform::process_bytes(pid)
}

/// The machine's memory in bytes.
pub(crate) fn machine_bytes() -> Option<u64> {
    platform::machine_bytes()
}

/// The processes that draw this program's pages.
pub(crate) fn web_view_processes() -> Vec<u32> {
    platform::web_view_processes(std::process::id())
}

/// Asks the allocator to give the memory it keeps after a large job back to
/// the system. macOS does so by itself and has no working request for it.
pub(crate) fn give_back() {
    platform::give_back();
}

/// The processes below `root` in `parents` (`(pid, parent)` pairs).
#[cfg(any(windows, target_os = "linux", test))]
fn descendants(root: u32, parents: &[(u32, u32)]) -> Vec<u32> {
    let mut found = vec![root];
    let mut next = 0;
    while let Some(&parent) = found.get(next) {
        next += 1;
        for &(pid, of) in parents {
            // A process whose parent ended may name a number used again.
            if of == parent && !found.contains(&pid) {
                found.push(pid);
            }
        }
    }
    found.split_off(1)
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::{CStr, c_int, c_void};

    pub fn process_bytes(pid: u32) -> Option<u64> {
        let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
        // SAFETY: the buffer has the size the flavour asks for.
        let status = unsafe {
            libc::proc_pid_rusage(
                c_int::try_from(pid).ok()?,
                libc::RUSAGE_INFO_V4,
                usage.as_mut_ptr().cast(),
            )
        };
        // SAFETY: zeroed is a valid value of the plain struct, filled or not.
        (status == 0).then(|| unsafe { usage.assume_init() }.ri_phys_footprint)
    }

    pub fn machine_bytes() -> Option<u64> {
        let mut bytes = 0u64;
        let mut size = size_of::<u64>();
        // SAFETY: `hw.memsize` is a u64, and `size` says so.
        let status = unsafe {
            libc::sysctlbyname(
                c"hw.memsize".as_ptr(),
                (&raw mut bytes).cast(),
                &raw mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        (status == 0).then_some(bytes)
    }

    /// The pages run in processes the system starts, not in children of this
    /// one. Which program they work for is asked with a function that is no
    /// public interface: without it there are none to show.
    pub fn web_view_processes(root: u32) -> Vec<u32> {
        type Responsible = unsafe extern "C" fn(c_int) -> c_int;
        // SAFETY: a lookup by name; the symbol has had this form since 10.14.
        let responsible = unsafe {
            let found = libc::dlsym(
                libc::RTLD_DEFAULT,
                c"responsibility_get_pid_responsible_for_pid".as_ptr(),
            );
            if found.is_null() {
                return Vec::new();
            }
            std::mem::transmute::<*mut c_void, Responsible>(found)
        };
        let Ok(root) = c_int::try_from(root) else {
            return Vec::new();
        };
        // SAFETY: asked for the size first, then given that much and more for
        // processes started in between.
        let pids = unsafe {
            let count = libc::proc_listallpids(std::ptr::null_mut(), 0);
            let mut pids = vec![0 as c_int; usize::try_from(count).unwrap_or(0) + 64];
            let size = c_int::try_from(size_of_val(&pids[..])).unwrap_or(0);
            let count = libc::proc_listallpids(pids.as_mut_ptr().cast(), size);
            pids.truncate(usize::try_from(count).unwrap_or(0));
            pids
        };
        let is_web = |pid: c_int| {
            let mut path = [0u8; 4096];
            // SAFETY: the buffer's own size, which is the largest one taken.
            let len = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), 4096) };
            len > 0
                && CStr::from_bytes_until_nul(&path).is_ok_and(|path| {
                    path.to_bytes()
                        .windows(16)
                        .any(|w| w == b"com.apple.WebKit")
                })
        };
        pids.into_iter()
            // SAFETY: takes any process number.
            .filter(|&pid| pid != root && unsafe { responsible(pid) } == root && is_web(pid))
            .filter_map(|pid| u32::try_from(pid).ok())
            .collect()
    }

    pub fn give_back() {}
}

#[cfg(target_os = "linux")]
mod platform {
    /// The number of kB on `key`'s line.
    fn kilobytes(text: &str, key: &str) -> Option<u64> {
        let line = text.lines().find_map(|line| line.strip_prefix(key))?;
        let kilobytes: u64 = line.split_whitespace().next()?.parse().ok()?;
        Some(kilobytes * 1024)
    }

    pub fn process_bytes(pid: u32) -> Option<u64> {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        let held = kilobytes(&status, "RssAnon:").or_else(|| kilobytes(&status, "VmRSS:"))?;
        Some(held + kilobytes(&status, "VmSwap:").unwrap_or(0))
    }

    pub fn machine_bytes() -> Option<u64> {
        kilobytes(&std::fs::read_to_string("/proc/meminfo").ok()?, "MemTotal:")
    }

    pub fn web_view_processes(root: u32) -> Vec<u32> {
        let parents: Vec<(u32, u32)> = std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let pid = entry.ok()?.file_name().to_str()?.parse().ok()?;
                let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
                let parent = status.lines().find_map(|line| line.strip_prefix("PPid:"))?;
                Some((pid, parent.trim().parse().ok()?))
            })
            .collect();
        super::descendants(root, &parents)
            .into_iter()
            .filter(|pid| {
                std::fs::read_to_string(format!("/proc/{pid}/comm"))
                    .is_ok_and(|name| name.starts_with("WebKit"))
            })
            .collect()
    }

    pub fn give_back() {
        #[cfg(target_env = "gnu")]
        // SAFETY: touches only free memory of the allocator.
        unsafe {
            libc::malloc_trim(0);
        }
    }
}

#[cfg(windows)]
mod platform {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
    use windows::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
        PROCESS_MEMORY_COUNTERS_EX2,
    };
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    struct Owned(HANDLE);

    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: a handle this module opened, closed once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    /// `T`'s counters of `process`, when this Windows knows them.
    fn counters<T: Default>(process: &Owned) -> Option<T> {
        let mut counters = T::default();
        // SAFETY: each struct begins with the one the call names, and its own
        // size says which it is.
        unsafe {
            GetProcessMemoryInfo(
                process.0,
                (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
                size_of::<T>() as u32,
            )
        }
        .ok()?;
        Some(counters)
    }

    /// The private working set, which the Task Manager shows; before Windows
    /// 10 22H2, which does not tell it, the committed private bytes.
    pub fn process_bytes(pid: u32) -> Option<u64> {
        // SAFETY: plain values.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) };
        let process = Owned(process.ok()?);
        counters::<PROCESS_MEMORY_COUNTERS_EX2>(&process)
            .map(|c| c.PrivateWorkingSetSize as u64)
            .filter(|&bytes| bytes > 0)
            .or_else(|| {
                counters::<PROCESS_MEMORY_COUNTERS_EX>(&process).map(|c| c.PrivateUsage as u64)
            })
    }

    pub fn machine_bytes() -> Option<u64> {
        let mut status = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: `dwLength` holds the struct's size.
        unsafe { GlobalMemoryStatusEx(&raw mut status) }.ok()?;
        Some(status.ullTotalPhys)
    }

    pub fn web_view_processes(root: u32) -> Vec<u32> {
        // SAFETY: a snapshot of every process, closed when `list` ends.
        let Ok(list) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
            return Vec::new();
        };
        let list = Owned(list);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut parents = Vec::new();
        let mut web = Vec::new();
        // SAFETY: `dwSize` holds the struct's size.
        let mut more = unsafe { Process32FirstW(list.0, &raw mut entry) }.is_ok();
        while more {
            parents.push((entry.th32ProcessID, entry.th32ParentProcessID));
            let name = String::from_utf16_lossy(&entry.szExeFile);
            if name
                .trim_end_matches('\0')
                .eq_ignore_ascii_case("msedgewebview2.exe")
            {
                web.push(entry.th32ProcessID);
            }
            // SAFETY: as above.
            more = unsafe { Process32NextW(list.0, &raw mut entry) }.is_ok();
        }
        let below = super::descendants(root, &parents);
        web.retain(|pid| below.contains(pid));
        web
    }

    pub fn give_back() {
        /// `HEAP_OPTIMIZE_RESOURCES_INFORMATION`, which `windows` leaves out.
        #[repr(C)]
        struct Request {
            version: u32,
            flags: u32,
        }
        let request = Request {
            version: 1,
            flags: 0,
        };
        // SAFETY: no heap named means every heap of the process; the request
        // is a plain value of the size given.
        let done = unsafe {
            HeapSetInformation(
                None,
                HeapOptimizeResources,
                Some((&raw const request).cast()),
                size_of_val(&request),
            )
        };
        if let Err(err) = done {
            log::debug!("memory: the heaps give nothing back: {err}");
        }
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod platform {
    pub fn process_bytes(_: u32) -> Option<u64> {
        None
    }

    pub fn machine_bytes() -> Option<u64> {
        None
    }

    pub fn web_view_processes(_: u32) -> Vec<u32> {
        Vec::new()
    }

    pub fn give_back() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_allocator_counts_what_is_held() {
        // Other tests of this binary allocate too: far less than this.
        const SIZE: usize = 256 << 20;
        let near = |bytes: u64, want: u64| bytes.abs_diff(want) < (SIZE / 4) as u64;
        let before = live_bytes();
        let mut held: Vec<u8> = Vec::with_capacity(SIZE);
        assert!(near(live_bytes(), before + SIZE as u64));
        held.push(1);
        held.shrink_to(SIZE / 2);
        assert!(near(live_bytes(), before + (SIZE / 2) as u64));
        // Freed by another thread, which counts in another cell.
        std::thread::spawn(move || drop(held)).join().unwrap();
        assert!(near(live_bytes(), before));
        let zeroed = vec![0u8; SIZE];
        assert!(near(live_bytes(), before + zeroed.len() as u64));
    }

    #[test]
    fn descendants_are_found_through_their_parents() {
        let parents = [(2, 1), (3, 1), (4, 3), (5, 4), (6, 7), (1, 5), (8, 6)];
        let mut found = descendants(1, &parents);
        found.sort_unstable();
        assert_eq!(found, [2, 3, 4, 5]);
        assert!(descendants(9, &parents).is_empty());
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[test]
    fn the_system_says_what_the_process_takes() {
        let machine = machine_bytes().unwrap();
        assert!(machine > 1 << 29);
        let own = std::process::id();
        let before = process_bytes(own).unwrap();
        assert!(before > 1 << 20 && before < machine);
        // Memory counts once it is written.
        let written = vec![1u8; 48 << 20];
        let after = process_bytes(own).unwrap();
        assert!(after > before + (32 << 20), "{before} -> {after}");
        assert_eq!(std::hint::black_box(&written)[7], 1);
        assert!(process_bytes(u32::MAX).is_none());
        // A test has no page.
        assert!(web_view_processes().is_empty());
        give_back();
    }
}
