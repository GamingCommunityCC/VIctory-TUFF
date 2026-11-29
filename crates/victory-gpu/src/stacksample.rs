//! Diagnostics: a sampling profiler of the threads that record the title's
//! lists and of our own threads a frame waits for.
//! `VICTORY_SAMPLE=<from s>,<for s>,<file>`: from that many seconds after the
//! first list call on, for that long, every two milliseconds each such thread
//! is suspended, its stack walked (at most 32 frames, through code with
//! unwind data: ours and the system's) and resumed. At the end every sample
//! is written as a line of hex addresses (the thread, its kind, then the
//! frames, innermost first), and the modules the system knows with their
//! bases, for symbols offline.
//!
//! Between the suspension and the resumption nothing is allocated and no
//! lock is taken: the suspended thread may hold the heap's or any other.

use std::cell::Cell;
use std::sync::Mutex;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, CONTEXT_CONTROL_AMD64, CONTEXT_INTEGER_AMD64, GetThreadContext, RtlLookupFunctionEntry,
    RtlVirtualUnwind, UNW_FLAG_NHANDLER,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentThreadId, OpenThread, ResumeThread, SuspendThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION,
    THREAD_SUSPEND_RESUME,
};

struct Asked {
    from: std::time::Duration,
    span: std::time::Duration,
    file: String,
}

fn asked() -> Option<&'static Asked> {
    static ASKED: OnceLock<Option<Asked>> = OnceLock::new();
    ASKED
        .get_or_init(|| {
            let v = std::env::var("VICTORY_SAMPLE").ok()?;
            let mut p = v.splitn(3, ',');
            let from = p.next()?.trim().parse::<f64>().ok()?;
            let span = p.next()?.trim().parse::<f64>().ok()?;
            let file = p.next()?.trim().to_string();
            Some(Asked {
                from: std::time::Duration::from_secs_f64(from.max(0.0)),
                span: std::time::Duration::from_secs_f64(span.clamp(1.0, 600.0)),
                file,
            })
        })
        .as_ref()
}

/// Threads to sample: id and kind (0: records the title's lists, 1: ours).
static THREADS: Mutex<Vec<(u32, u8)>> = Mutex::new(Vec::new());
/// Their names, for the file.
static NAMES: Mutex<Vec<(u32, String)>> = Mutex::new(Vec::new());

thread_local! {
    static NOTED: Cell<bool> = const { Cell::new(false) };
}

/// The calling thread is one to sample (once per thread; nothing without
/// `VICTORY_SAMPLE`). The first call starts the sampling thread.
pub(crate) fn note_thread(kind: u8, what: &str) {
    let Some(asked) = asked() else { return };
    if NOTED.with(|n| n.replace(true)) {
        return;
    }
    // SAFETY: a plain call.
    let id = unsafe { GetCurrentThreadId() };
    THREADS.lock().unwrap_or_else(|e| e.into_inner()).push((id, kind));
    NAMES.lock().unwrap_or_else(|e| e.into_inner()).push((id, what.to_string()));
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let began = std::time::Instant::now();
        let _ = std::thread::Builder::new().name("victory-sampler".into()).spawn(move || run(asked, began));
    });
}

#[repr(C, align(16))]
struct Aligned(CONTEXT);

/// One thread's stack now, into `frames`; how many frames.
///
/// SAFETY: `thread` is a handle of another thread of this process with the
/// rights to suspend it and read its context.
unsafe fn walk(thread: HANDLE, frames: &mut [u64; 32], known: &[(u64, u64)]) -> usize {
    // SAFETY: as the function says.
    if unsafe { SuspendThread(thread) } == u32::MAX {
        return 0;
    }
    // SAFETY: zeroed is a valid CONTEXT.
    let mut ctx: Aligned = unsafe { std::mem::zeroed() };
    ctx.0.ContextFlags = CONTEXT_CONTROL_AMD64 | CONTEXT_INTEGER_AMD64;
    let mut n = 0;
    // SAFETY: a suspended thread of ours and an aligned context.
    if unsafe { GetThreadContext(thread, &mut ctx.0) } != 0 {
        // The committed part of the stack the thread is on: every step of
        // the walk stays in it and goes up (a step that read past it, from
        // a frame unwound wrong, faulted in the first run of this).
        // SAFETY: zeroed is a valid record; a query of an address.
        let mut mbi: windows_sys::Win32::System::Memory::MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        let got = unsafe {
            windows_sys::Win32::System::Memory::VirtualQuery(
                ctx.0.Rsp as *const core::ffi::c_void,
                &mut mbi,
                size_of::<windows_sys::Win32::System::Memory::MEMORY_BASIC_INFORMATION>(),
            )
        };
        let (lo, hi) = if got == 0 { (0, 0) } else { (mbi.BaseAddress as u64, mbi.BaseAddress as u64 + mbi.RegionSize as u64) };
        let inside = |at: u64| known.iter().any(|&(b, e)| at >= b && at < e);
        while n < frames.len() && ctx.0.Rip != 0 {
            frames[n] = ctx.0.Rip;
            n += 1;
            // Only code the system loaded (ours, its own, the driver's) is
            // unwound: the title's images are mapped by our loader.
            if !inside(ctx.0.Rip) || ctx.0.Rsp < lo || ctx.0.Rsp + 64 > hi {
                break;
            }
            let rsp_before = ctx.0.Rsp;
            let mut base = 0u64;
            // SAFETY: a lookup of an address; no lock but the loader's
            // table's, which no thread holds during play.
            let entry = unsafe { RtlLookupFunctionEntry(ctx.0.Rip, &mut base, std::ptr::null_mut()) };
            if entry.is_null() {
                // Code without unwind data (the title's, or a leaf): the
                // walk ends here, where it could not be followed.
                break;
            }
            let mut data = std::ptr::null_mut();
            let mut frame = 0u64;
            // SAFETY: the context of a suspended thread whose stack is
            // there; the entry the lookup gave for its address.
            unsafe {
                RtlVirtualUnwind(
                    UNW_FLAG_NHANDLER,
                    base,
                    ctx.0.Rip,
                    entry,
                    &mut ctx.0,
                    &mut data,
                    &mut frame,
                    std::ptr::null_mut(),
                )
            };
            if ctx.0.Rsp <= rsp_before || ctx.0.Rsp >= hi {
                break;
            }
        }
    }
    // SAFETY: suspended above.
    unsafe { ResumeThread(thread) };
    n
}

/// `VICTORY_SAMPLE_ALL=1`: every other thread of the process is sampled too
/// (kind 9), the title's own among them, named by its description if it has
/// one (else `other`).
fn add_every_thread() {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    // SAFETY: plain calls; the snapshot is closed below.
    unsafe {
        let me = GetCurrentProcessId();
        let sampler = GetCurrentThreadId();
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snap.is_null() || snap as isize == -1 {
            return;
        }
        let mut e: THREADENTRY32 = std::mem::zeroed();
        e.dwSize = size_of::<THREADENTRY32>() as u32;
        let mut ok = Thread32First(snap, &mut e) != 0;
        let mut threads = THREADS.lock().unwrap_or_else(|e| e.into_inner());
        let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
        while ok {
            if e.th32OwnerProcessID == me && e.th32ThreadID != sampler && !threads.iter().any(|t| t.0 == e.th32ThreadID) {
                threads.push((e.th32ThreadID, 9));
                let name = description(e.th32ThreadID).unwrap_or_else(|| "other".into());
                names.push((e.th32ThreadID, name));
            }
            ok = Thread32Next(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
}

/// A thread's description (`SetThreadDescription`), if it has one.
fn description(id: u32) -> Option<String> {
    use windows_sys::Win32::System::Threading::{GetThreadDescription, THREAD_QUERY_LIMITED_INFORMATION};
    // SAFETY: plain calls; the handle and the string are freed below.
    unsafe {
        let h = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, id);
        if h.is_null() {
            return None;
        }
        let mut text: windows_sys::core::PWSTR = std::ptr::null_mut();
        let got = GetThreadDescription(h, &mut text) >= 0 && !text.is_null();
        CloseHandle(h);
        if !got {
            return None;
        }
        let mut n = 0;
        while *text.add(n) != 0 {
            n += 1;
        }
        let name = String::from_utf16_lossy(std::slice::from_raw_parts(text, n));
        windows_sys::Win32::Foundation::LocalFree(text.cast());
        (!name.is_empty()).then_some(name)
    }
}

fn run(asked: &'static Asked, began: std::time::Instant) {
    while began.elapsed() < asked.from {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    tracing::info!(file = asked.file, "sampling the threads that record lists (VICTORY_SAMPLE)");
    if std::env::var_os("VICTORY_SAMPLE_ALL").is_some_and(|v| v == "1") {
        add_every_thread();
    }
    let mut out: Vec<u64> = Vec::with_capacity(8 << 20);
    let mut known: Vec<(u64, u64)> = modules().into_iter().map(|(_, b, n)| (b, b + n)).collect();
    known.sort_unstable();
    let mut handles: Vec<(u32, u8, HANDLE)> = Vec::new();
    let mut frames = [0u64; 32];
    let start = std::time::Instant::now();
    let mut rounds = 0u64;
    while start.elapsed() < asked.span && out.len() + 64 * 64 < out.capacity() {
        {
            let threads = THREADS.lock().unwrap_or_else(|e| e.into_inner());
            for &(id, kind) in threads.iter().skip(handles.len()) {
                // SAFETY: a plain call; null if the thread is gone.
                let h = unsafe {
                    OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, 0, id)
                };
                handles.push((id, kind, h));
            }
        }
        for &(id, kind, h) in &handles {
            if h.is_null() {
                continue;
            }
            // SAFETY: a handle of another thread of ours with those rights.
            let n = unsafe { walk(h, &mut frames, &known) };
            if n == 0 {
                continue;
            }
            out.push(u64::from(id));
            out.push(u64::from(kind) << 32 | n as u64);
            out.extend_from_slice(&frames[..n]);
        }
        rounds += 1;
        std::thread::sleep(std::time::Duration::from_micros(3500));
    }
    for &(_, _, h) in &handles {
        if !h.is_null() {
            // SAFETY: ours.
            unsafe { CloseHandle(h) };
        }
    }
    let mut text = String::with_capacity(out.len() * 14);
    use std::fmt::Write as _;
    for (name, base, size) in modules() {
        let _ = writeln!(text, "module {base:#x} {size:#x} {name}");
    }
    for (id, what) in NAMES.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        let _ = writeln!(text, "thread {id} {what}");
    }
    let mut at = 0;
    let mut samples = 0u64;
    while at + 2 <= out.len() {
        let id = out[at];
        let kind = out[at + 1] >> 32;
        let n = (out[at + 1] & 0xffff_ffff) as usize;
        let _ = write!(text, "s {id} {kind}");
        for f in &out[at + 2..at + 2 + n] {
            let _ = write!(text, " {f:x}");
        }
        text.push('\n');
        at += 2 + n;
        samples += 1;
    }
    let ok = std::fs::write(&asked.file, text).is_ok();
    tracing::info!(file = asked.file, rounds, samples, ok, "sampling done (VICTORY_SAMPLE)");
}

/// The modules the system knows of in this process: path, base, size.
fn modules() -> Vec<(String, u64, u64)> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
    };
    let mut all = Vec::new();
    // SAFETY: a snapshot of our own process.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, 0) };
    if snap.is_null() || snap as isize == -1 {
        return all;
    }
    // SAFETY: zeroed is a valid record; its size is set before the call.
    let mut entry: MODULEENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<MODULEENTRY32W>() as u32;
    // SAFETY: the snapshot and the record.
    let mut more = unsafe { Module32FirstW(snap, &mut entry) } != 0;
    while more {
        let len = entry.szExePath.iter().position(|&c| c == 0).unwrap_or(entry.szExePath.len());
        let path = String::from_utf16_lossy(&entry.szExePath[..len]);
        all.push((path, entry.modBaseAddr as u64, u64::from(entry.modBaseSize)));
        // SAFETY: as above.
        more = unsafe { Module32NextW(snap, &mut entry) } != 0;
    }
    // SAFETY: ours.
    unsafe { CloseHandle(snap) };
    all
}
