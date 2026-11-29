//! SwaveDump: a read-only offset dumper for the title running inside
//! `victory.exe`. It finds the title's code in the process (by matching bytes
//! of `game_scarlett_master.exe`'s .text) and scans all other committed memory
//! for tables of pointers into that code: runs of consecutive handlers, RAGE
//! native-registration blocks (7 handlers), and (value, handler) pair tables.
//! Every code address is printed as Ghidra sees it (image base 0x140000000).
//!
//! Usage: `SwaveDump.exe [path\to\game_scarlett_master.exe] [report.txt]`.
//! Nothing is written to the game; it is not paused.

use std::collections::{BTreeMap, HashMap};
use std::ffi::c_void;

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_IMAGE, MEMORY_BASIC_INFORMATION, PAGE_GUARD, PAGE_NOACCESS, VirtualQueryEx};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE};
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, PAGE_READWRITE, PAGE_WRITECOPY};

const GHIDRA_BASE: u64 = 0x1_4000_0000;
const CHUNK: usize = 16 << 20;

#[derive(Clone, Copy)]
struct Process(usize);

impl Process {
    fn read(self, at: u64, buf: &mut [u8]) -> usize {
        let mut got = 0usize;
        // SAFETY: reads another process's memory into our buffer.
        unsafe { ReadProcessMemory(self.0 as _, at as *const c_void, buf.as_mut_ptr().cast(), buf.len(), &mut got) };
        got
    }

    /// Committed, readable regions: (start, size, is the image of a module).
    fn regions(self) -> Vec<(u64, u64, bool)> {
        let mut out = Vec::new();
        let mut at = 0u64;
        loop {
            // SAFETY: plain query into a zeroed structure.
            let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
            let n = unsafe { VirtualQueryEx(self.0 as _, at as *const c_void, &mut m, size_of::<MEMORY_BASIC_INFORMATION>()) };
            if n == 0 {
                break;
            }
            let (base, size) = (m.BaseAddress as u64, m.RegionSize as u64);
            if m.State == MEM_COMMIT && m.Protect & (PAGE_GUARD | PAGE_NOACCESS) == 0 && m.Protect != 0 {
                out.push((base, size, m.Type == MEM_IMAGE));
            }
            at = base + size;
            if at >= 0x7fff_ffff_ffff {
                break;
            }
        }
        out
    }
}

fn find_pid(name: &str) -> Option<u32> {
    // SAFETY: a process snapshot, walked and closed here.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        let mut found = None;
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            if String::from_utf16_lossy(&e.szExeFile[..len]).eq_ignore_ascii_case(name) {
                found = Some(e.th32ProcessID);
                break;
            }
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
        found
    }
}

/// The title file's .text: (virtual address, virtual size, file offset).
fn text_of(file: &[u8]) -> Option<(u64, u64, usize)> {
    let pe = u32::from_le_bytes(file.get(0x3c..0x40)?.try_into().ok()?) as usize;
    let sections = u16::from_le_bytes(file.get(pe + 6..pe + 8)?.try_into().ok()?) as usize;
    let opt = u16::from_le_bytes(file.get(pe + 20..pe + 22)?.try_into().ok()?) as usize;
    for i in 0..sections {
        let s = pe + 24 + opt + i * 40;
        if file.get(s..s + 5)? == b".text" {
            let u = |o: usize| u32::from_le_bytes(file[s + o..s + o + 4].try_into().unwrap()) as u64;
            return Some((u(12), u(8), u(20) as usize));
        }
    }
    None
}

struct Found {
    /// Runs of consecutive code pointers: (address, length).
    runs: Vec<(u64, usize)>,
    /// Pair tables (stride 16, code pointer in the second slot): (address, entries).
    pairs: Vec<(u64, usize)>,
    /// Runs of 32-bit offsets into .text from the image base, 4-byte aligned: (address, length).
    offsets: Vec<(u64, usize)>,
}

fn scan(p: Process, regions: &[(u64, u64)], lo: u64, hi: u64, rva: (u32, u32)) -> Found {
    let mut found = Found { runs: Vec::new(), pairs: Vec::new(), offsets: Vec::new() };
    let mut buf = vec![0u8; CHUNK];
    for &(base, size) in regions {
        let mut off = 0;
        while off < size {
            let n = p.read(base + off, &mut buf[..(size - off).min(CHUNK as u64) as usize]);
            if n < 8 {
                break;
            }
            let q: Vec<u64> = buf[..n / 8 * 8].chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect();
            let code = |v: u64| (lo..hi).contains(&v);
            let mut run = 0;
            for (i, &v) in q.iter().enumerate() {
                if code(v) {
                    run += 1;
                } else {
                    if run >= 4 {
                        found.runs.push((base + off + (i - run) as u64 * 8, run));
                    }
                    run = 0;
                }
            }
            // 32-bit offsets into .text, in long runs (stride 4 or, as (hash, offset), 8).
            for stride in [1usize, 2] {
                let d: Vec<u32> = buf[..n / 4 * 4].chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
                for phase in 0..stride {
                    let mut run = 0;
                    let mut i = phase + stride - 1;
                    while i < d.len() {
                        if (rva.0..rva.1).contains(&d[i]) && d[i] & 0xf == 0 {
                            run += 1;
                        } else {
                            if run >= 256 {
                                found.offsets.push((base + off + ((i - run * stride) * 4) as u64, run * 10 + stride));
                            }
                            run = 0;
                        }
                        i += stride;
                    }
                }
            }
            // (value, handler) pairs: code in odd slots, not in even ones.
            for phase in 0..2 {
                let mut run = 0;
                let mut i = phase;
                while i + 1 < q.len() {
                    if code(q[i + 1]) && !code(q[i]) && q[i] != 0 {
                        run += 1;
                    } else {
                        if run >= 64 {
                            found.pairs.push((base + off + (i - run * 2) as u64 * 8, run));
                        }
                        run = 0;
                    }
                    i += 2;
                }
            }
            off += n as u64;
        }
    }
    found
}

/// Value hunting (like a cheat table, offline play): `find <n>` lists every
/// aligned 32-bit `n` in writable memory, `next <n>` keeps those that now hold
/// `n`, `set <n>` writes `n` to the ones left. The list is `swave-values.txt`.
fn values(args: &[String]) {
    const LIST: &str = "swave-values.txt";
    let mode = args[1].as_str();
    let n: i64 = args.get(2).and_then(|v| v.parse().ok()).expect("a number");
    let pid = find_pid("victory.exe").expect("victory.exe is not running");
    // SAFETY: the game's process, opened for reading (and writing for `set`).
    let h = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ | PROCESS_VM_WRITE | PROCESS_VM_OPERATION, 0, pid) };
    let p = Process(h as usize);
    let v = (n as i32).to_le_bytes();
    match mode {
        "find" => {
            let writable: Vec<(u64, u64)> = {
                let mut out = Vec::new();
                let mut at = 0u64;
                loop {
                    let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
                    if unsafe { VirtualQueryEx(h, at as *const c_void, &mut m, size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
                        break;
                    }
                    let w = m.Protect & (PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE) != 0 && m.Protect & PAGE_GUARD == 0;
                    if m.State == MEM_COMMIT && w {
                        out.push((m.BaseAddress as u64, m.RegionSize as u64));
                    }
                    at = m.BaseAddress as u64 + m.RegionSize as u64;
                    if at >= 0x7fff_ffff_ffff {
                        break;
                    }
                }
                out
            };
            let threads = std::thread::available_parallelism().map_or(8, |t| t.get());
            let hits: Vec<u64> = std::thread::scope(|s| {
                let hs: Vec<_> = (0..threads)
                    .map(|t| {
                        let part: Vec<(u64, u64)> = writable.iter().copied().skip(t).step_by(threads).collect();
                        s.spawn(move || {
                            let mut out = Vec::new();
                            let mut buf = vec![0u8; CHUNK];
                            for (base, size) in part {
                                let mut off = 0;
                                while off < size {
                                    let got = p.read(base + off, &mut buf[..(size - off).min(CHUNK as u64) as usize]);
                                    if got < 4 {
                                        break;
                                    }
                                    for (i, c) in buf[..got / 4 * 4].chunks_exact(4).enumerate() {
                                        if c == v {
                                            out.push(base + off + i as u64 * 4);
                                        }
                                    }
                                    off += got as u64;
                                }
                            }
                            out
                        })
                    })
                    .collect();
                hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
            });
            println!("{} places hold {n}", hits.len());
            let text: String = hits.iter().map(|a| format!("{a:#x}
")).collect();
            std::fs::write(LIST, text).unwrap();
        }
        "next" | "set" => {
            let list = std::fs::read_to_string(LIST).expect("run `find` first");
            let addrs: Vec<u64> = list.lines().filter_map(|l| u64::from_str_radix(l.trim_start_matches("0x"), 16).ok()).collect();
            if mode == "next" {
                let mut keep = Vec::new();
                let mut b = [0u8; 4];
                for a in addrs {
                    if p.read(a, &mut b) == 4 && b == v {
                        keep.push(a);
                    }
                }
                println!("{} places now hold {n}", keep.len());
                for a in keep.iter().take(20) {
                    println!("  {a:#x}");
                }
                std::fs::write(LIST, keep.iter().map(|a| format!("{a:#x}
")).collect::<String>()).unwrap();
            } else {
                let mut wrote = 0;
                for a in &addrs {
                    let mut done = 0usize;
                    // SAFETY: writes 4 bytes the value hunt found in the game's memory.
                    if unsafe { WriteProcessMemory(h, *a as *const c_void, v.as_ptr().cast(), 4, &mut done) } != 0 && done == 4 {
                        wrote += 1;
                    }
                }
                println!("wrote {n} to {wrote} of {} places", addrs.len());
            }
        }
        _ => {}
    }
}

/// `ptr`: for each address left by the value hunt, places in the title
/// image's data (fixed from one start to the next) that point at most 0x2000
/// below it (one level); if none, heap objects pointing there and image data
/// pointing at those (two levels).
fn pointers() {
    let list = std::fs::read_to_string("swave-values.txt").expect("run `find` first");
    let targets: Vec<u64> = list.lines().filter_map(|l| u64::from_str_radix(l.trim_start_matches("0x"), 16).ok()).collect();
    let pid = find_pid("victory.exe").expect("victory.exe is not running");
    // SAFETY: read-only.
    let h = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid) };
    let p = Process(h as usize);
    let file = std::fs::read(r"C:\Users\ysssw\Downloads\file\game_scarlett_master.exe").unwrap();
    let (text_va, _, text_raw) = text_of(&file).unwrap();
    let probe = &file[text_raw + 0x10_0000..text_raw + 0x10_0000 + 32];
    let regions = p.regions();
    let mut image = 0u64;
    let mut chunk = vec![0u8; CHUNK];
    for &(base, size, img) in &regions {
        if !img {
            continue;
        }
        let n = p.read(base, &mut chunk[..size.min(CHUNK as u64) as usize]);
        if let Some(i) = chunk[..n].windows(32).position(|w| w == probe) {
            image = base + i as u64 - 0x10_0000 - text_va;
            break;
        }
    }
    let data: Vec<(u64, u64)> = regions.iter().filter(|r| r.2 && r.0 >= image && r.0 < image + 0x1000_0000).map(|r| (r.0, r.1)).collect();
    let all: Vec<(u64, u64)> = regions.iter().filter(|r| !r.2).map(|r| (r.0, r.1)).collect();
    const REACH: u64 = 0x2000;
    let scan = |regions: &[(u64, u64)], wanted: &[u64]| -> Vec<(u64, u64, u64)> {
        let mut sorted = wanted.to_vec();
        sorted.sort_unstable();
        let threads = std::thread::available_parallelism().map_or(8, |t| t.get());
        std::thread::scope(|s| {
            let hs: Vec<_> = (0..threads)
                .map(|t| {
                    let part: Vec<(u64, u64)> = regions.iter().copied().skip(t).step_by(threads).collect();
                    let sorted = &sorted;
                    s.spawn(move || {
                        let mut out = Vec::new();
                        let mut buf = vec![0u8; CHUNK];
                        for (base, size) in part {
                            let mut off = 0;
                            while off < size {
                                let n = p.read(base + off, &mut buf[..(size - off).min(CHUNK as u64) as usize]);
                                if n < 8 {
                                    break;
                                }
                                for (i, c) in buf[..n / 8 * 8].chunks_exact(8).enumerate() {
                                    let v = u64::from_le_bytes(c.try_into().unwrap());
                                    // The first wanted address at or above v, within reach.
                                    let k = sorted.partition_point(|&t| t < v);
                                    if let Some(&t) = sorted.get(k)
                                        && t - v < REACH
                                    {
                                        out.push((base + off + i as u64 * 8, v, t));
                                    }
                                }
                                off += n as u64;
                            }
                        }
                        out
                    })
                })
                .collect();
            hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
        })
    };
    println!("title image at {image:#x}");
    let mut saved = String::new();
    let level1 = scan(&data, &targets);
    println!("level 1 (title data -> object holding the value): {}", level1.len());
    for (at, v, t) in level1.iter().take(30) {
        println!("  [title+{:#x}] + {:#x} -> {t:#x}", at - image, t - v);
    }
    for (at, v, t) in &level1 {
        saved.push_str(&format!("{:#x} {:#x}\n", at - image, t - v));
    }
    let heap1 = scan(&all, &targets);
    println!("heap pointers near the value: {}", heap1.len());
    let mids: Vec<u64> = heap1.iter().map(|x| x.0).take(50_000).collect();
    let level2 = scan(&data, &mids);
    println!("level 2 (title data -> heap object -> object holding the value): {}", level2.len());
    for (at, v, mid) in level2.iter().take(40) {
        if let Some((_, v1, t)) = heap1.iter().find(|x| x.0 == *mid) {
            println!("  [[title+{:#x}] + {:#x}] + {:#x} -> {t:#x}", at - image, mid - v, t - v1);
        }
    }
    for (at, v, mid) in &level2 {
        if let Some((_, v1, t)) = heap1.iter().find(|x| x.0 == *mid) {
            saved.push_str(&format!("{:#x} {:#x} {:#x}\n", at - image, mid - v, t - v1));
        }
    }
    std::fs::write("swave-paths.txt", saved).unwrap();
    println!("paths saved to swave-paths.txt: after a restart, `SwaveDump check <money>` says which still lead there");
}

/// The title image's base in this run (by a probe of its .text).
fn image_base(p: Process) -> u64 {
    let file = std::fs::read(r"C:\Users\ysssw\Downloads\file\game_scarlett_master.exe").unwrap();
    let (text_va, _, text_raw) = text_of(&file).unwrap();
    let probe = &file[text_raw + 0x10_0000..text_raw + 0x10_0000 + 32];
    let mut chunk = vec![0u8; CHUNK];
    for (base, size, img) in p.regions() {
        if !img {
            continue;
        }
        let got = p.read(base, &mut chunk[..size.min(CHUNK as u64) as usize]);
        if let Some(i) = chunk[..got].windows(32).position(|w| w == probe) {
            return base + i as u64 - 0x10_0000 - text_va;
        }
    }
    0
}

/// `check <n>`: follows every saved path in this run; those that reach `n`
/// are the value's stable paths.
fn check(n: i64) {
    let pid = find_pid("victory.exe").expect("victory.exe is not running");
    // SAFETY: read-only.
    let h = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid) };
    let p = Process(h as usize);
    let image = image_base(p);
    let q = |at: u64| {
        let mut b = [0u8; 8];
        (p.read(at, &mut b) == 8).then(|| u64::from_le_bytes(b))
    };
    let list = std::fs::read_to_string("swave-paths.txt").expect("run `ptr` first");
    let mut good = 0;
    for line in list.lines() {
        let v: Vec<u64> = line.split_whitespace().filter_map(|x| u64::from_str_radix(x.trim_start_matches("0x"), 16).ok()).collect();
        let mut at = image + v[0];
        let mut ok = true;
        for &step in &v[1..] {
            match q(at) {
                Some(next) => at = next + step,
                None => ok = false,
            }
        }
        let mut b = [0u8; 4];
        if ok && p.read(at, &mut b) == 4 && i64::from(i32::from_le_bytes(b)) == n {
            println!("STABLE: {line}  (value at {at:#x})");
            good += 1;
        }
    }
    println!("{good} of {} paths reach {n}", list.lines().count());
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("check") {
        check(args.get(2).and_then(|v| v.parse().ok()).expect("a number"));
        return;
    }
    if args.get(1).map(String::as_str) == Some("ptr") {
        pointers();
        return;
    }
    if matches!(args.get(1).map(String::as_str), Some("find" | "next" | "set")) {
        values(&args);
        return;
    }
    let exe = args.get(1).cloned().unwrap_or_else(|| r"C:\Users\ysssw\Downloads\file\game_scarlett_master.exe".into());
    let out_path = args.get(2).cloned().unwrap_or_else(|| "swave-dump.txt".into());
    let mut report = String::new();
    macro_rules! say { ($($t:tt)*) => {{ let line = format!($($t)*); println!("{line}"); report.push_str(&line); report.push('\n'); }} }

    let Some(pid) = find_pid("victory.exe") else {
        eprintln!("victory.exe is not running: start the game first");
        std::process::exit(1);
    };
    // SAFETY: read-only access to the game's process.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid) };
    if handle.is_null() {
        eprintln!("could not open victory.exe (pid {pid})");
        std::process::exit(1);
    }
    let p = Process(handle as usize);
    let file = std::fs::read(&exe).expect("the title's exe");
    let (text_va, text_size, text_raw) = text_of(&file).expect("a .text section");
    let probe = &file[text_raw + 0x10_0000..text_raw + 0x10_0000 + 32];

    let regions = p.regions();
    // The title's code: an image region holding the probe at the same place.
    let mut image_base = None;
    let mut buf = vec![0u8; 32];
    for &(base, size, image) in &regions {
        if !image || size < text_va + 0x10_0020 {
            continue;
        }
        for cand in [base, base.wrapping_sub(0x1000)] {
            if p.read(cand + text_va + 0x10_0000, &mut buf) == 32 && buf == probe {
                image_base = Some(cand);
            }
        }
    }
    let image_base = image_base.unwrap_or_else(|| {
        // Not a region start: search all image memory for the probe.
        let mut chunk = vec![0u8; CHUNK];
        for &(base, size, image) in &regions {
            if !image {
                continue;
            }
            let n = p.read(base, &mut chunk[..size.min(CHUNK as u64) as usize]);
            if let Some(i) = chunk[..n].windows(32).position(|w| w == probe) {
                return base + i as u64 - 0x10_0000 - text_va;
            }
        }
        eprintln!("the title's code was not found in victory.exe");
        std::process::exit(1);
    });
    let (lo, hi) = (image_base + text_va, image_base + text_va + text_size);
    let ghidra = |v: u64| v - image_base + GHIDRA_BASE;
    say!("victory.exe pid {pid}; title image at {image_base:#x} (Ghidra {GHIDRA_BASE:#x}); .text {lo:#x}..{hi:#x}");

    // Everything else, scanned on all cores.
    // Everything but code: the heaps, and the title image's data (not its .text).
    let heap: Vec<(u64, u64)> = regions
        .iter()
        .filter(|r| !r.2 || (r.0 >= image_base && r.0 < image_base + 0x1000_0000 && !(r.0 < hi && r.0 + r.1 > lo)))
        .map(|r| (r.0, r.1))
        .collect();
    let total: u64 = heap.iter().map(|r| r.1).sum();
    say!("scanning {} regions, {:.1} GB", heap.len(), total as f64 / 1e9);
    let threads = std::thread::available_parallelism().map_or(8, |n| n.get());
    let mut parts: Vec<Vec<(u64, u64)>> = vec![Vec::new(); threads];
    for (i, r) in heap.iter().enumerate() {
        parts[i % threads].push(*r);
    }
    let started = std::time::Instant::now();
    let results: Vec<Found> = std::thread::scope(|s| {
        let hs: Vec<_> = parts.iter().map(|part| s.spawn(move || scan(p, part, lo, hi, ((text_va + 0x10_0000) as u32, (text_va + text_size) as u32)))).collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut runs: Vec<(u64, usize)> = results.iter().flat_map(|f| f.runs.iter().copied()).collect();
    let mut pairs: Vec<(u64, usize)> = results.iter().flat_map(|f| f.pairs.iter().copied()).collect();
    let mut offsets: Vec<(u64, usize)> = results.iter().flat_map(|f| f.offsets.iter().copied()).collect();
    offsets.sort_by(|a, b| b.1.cmp(&a.1));
    say!("runs of 256+ 16-aligned 32-bit offsets into .text: {}", offsets.len());
    for &(at, code) in offsets.iter().take(12) {
        let (n, stride) = (code / 10, code % 10);
        let mut d = [0u8; 32];
        p.read(at, &mut d);
        let w: Vec<String> = d.chunks(4).map(|c| format!("{:#x}", u32::from_le_bytes(c.try_into().unwrap()))).collect();
        let place = if at >= image_base && at < image_base + 0x1000_0000 { format!(" (Ghidra {:#x})", ghidra(at)) } else { String::new() };
        say!("  {at:#x}{place}: {n} entries, stride {} bytes, first words {}", stride * 4, w.join(" "));
    }
    say!("scanned in {:.1} s", started.elapsed().as_secs_f64());

    let mut by_len: BTreeMap<usize, usize> = BTreeMap::new();
    for &(_, n) in &runs {
        *by_len.entry(n.min(64)).or_default() += 1;
    }
    say!("runs of code pointers by length (64 = 64 or more): {by_len:?}");

    runs.sort_by(|a, b| b.1.cmp(&a.1));
    say!("longest runs:");
    for &(at, n) in runs.iter().take(15) {
        let mut first = [0u8; 32];
        p.read(at, &mut first);
        let ptrs: Vec<String> = first.chunks(8).map(|c| format!("{:#x}", ghidra(u64::from_le_bytes(c.try_into().unwrap())))).collect();
        say!("  {at:#x}: {n} pointers, first {}", ptrs.join(" "));
    }

    // RAGE native registration blocks: 7 handlers, then a count, then 7 hashes.
    let sevens: Vec<u64> = runs.iter().filter(|r| r.1 == 7).map(|r| r.0).collect();
    say!("blocks of exactly 7 handlers: {}", sevens.len());
    let mut shown = 0;
    for &at in &sevens {
        let mut d = [0u8; 16 + 56 + 8 + 56];
        p.read(at - 16, &mut d);
        let u = |o: usize| u64::from_le_bytes(d[o..o + 8].try_into().unwrap());
        let count = u32::from_le_bytes(d[72..76].try_into().unwrap());
        if (1..=7).contains(&count) && shown < 6 {
            let hashes: Vec<String> = (0..7).map(|k| format!("{:#018x}", u(80 + k * 8))).collect();
            say!("  {at:#x}: before {:#x} {:#x}; count {count}; handlers {:#x}..; hashes {}", u(0), u(8), ghidra(u(16)), hashes.join(" "));
            shown += 1;
        }
    }

    pairs.sort_by(|a, b| b.1.cmp(&a.1));
    say!("(value, handler) pair tables of 64+ entries: {}", pairs.len());
    for &(at, n) in pairs.iter().take(10) {
        let mut d = [0u8; 64];
        p.read(at, &mut d);
        let u = |o: usize| u64::from_le_bytes(d[o..o + 8].try_into().unwrap());
        say!("  {at:#x}: {n} entries; first {:#018x} -> {:#x}, {:#018x} -> {:#x}", u(0), ghidra(u(8)), u(16), ghidra(u(24)));
    }

    // The handlers seen most often across all tables (shared stubs vs. distinct natives).
    let mut targets: HashMap<u64, u32> = HashMap::new();
    for &(at, n) in runs.iter().filter(|r| r.1 >= 7).take(2000) {
        let mut d = vec![0u8; n.min(4096) * 8];
        p.read(at, &mut d);
        for c in d.chunks(8) {
            *targets.entry(ghidra(u64::from_le_bytes(c.try_into().unwrap()))).or_default() += 1;
        }
    }
    let mut common: Vec<(u64, u32)> = targets.into_iter().collect();
    common.sort_by(|a, b| b.1.cmp(&a.1));
    let top: Vec<String> = common.iter().take(12).map(|(a, n)| format!("{a:#x}x{n}")).collect();
    say!("most shared targets in long runs: {}", top.join(" "));

    let _ = std::fs::write(&out_path, &report);
    eprintln!("report written to {out_path}");
    // SAFETY: our handle.
    unsafe { CloseHandle(p.0 as _) };
}
