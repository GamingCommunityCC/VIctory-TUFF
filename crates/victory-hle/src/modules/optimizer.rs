//! Ghidra-reconstructed runtime engine optimizer for `game_scarlett_master.exe`.
//!
//! Instead of forcing `--series-s` globally (which drops output to 720p and shrinks
//! the VRAM streaming pools in `FUN_142479690` from ~6.1 GB to ~3.9 GB), this module
//! keeps Series X memory budgets and PC output resolution while selectively patching
//! Xbox-to-PC render/simulation hotspots discovered in Ghidra:
//!
//! - `RENDER_FLAGS_PRIMARY` (`0x076b_8fe0`) & `RENDER_FLAGS_SHADOW` (`0x076b_8fe4`):
//!   Initialized in `FUN_141ca31f0` to `0xde4f` and queried via `FUN_14522dda0(mask)`.
//!   Bit `0x2000` (`FUN_1408dfe20`) feeds `FUN_1408dfb70` -> `DAT_1478a9bc0`, which
//!   routes secondary/RT command recording (`FUN_141fab480`, `FUN_141fab500`,
//!   `FUN_140035cd0`, `FUN_1427c2270`). Clearing bit `0x2000` avoids CPU recording
//!   of dead RT passes when BVH structure building is off.
//! - `DYNAMIC_DOWNSCALE_ACTIVE` (`0x078a_9ba4`):
//!   Read by `FUN_1455b2210` -> `FUN_1427c15a0` to engage the engine's own dynamic
//!   workload reduction tier.
//! - `LOD_STEP_INTERVALS` (`0x06c6_fa48..50`):
//!   Set by `FUN_14402a770` (`IsSeriesS()` branch): Series S uses `[1/30, 1/15, 1.5]`
//!   (`0x3d08_8889`, `0x3d88_8889`, `0x3fc0_0000`).
//! - `HALF_RATE_PATCH_AT` (`0x0377_4647` inside `FUN_143774630`):
//!   Verifies stock `84 c0 75 0a` (`test al, al; jnz +0x0a`) and patches `75 -> eb`
//!   (`jmp +0x0a`) to take the `0.5` factor path.
//! - `DENSITY_FLOATS` (`0x0a4a_7d14..28`):
//!   Pedestrian, traffic, and parked-vehicle density multipliers, governed dynamically
//!   by live FPS (`victory_gpu::live_fps_tenths()`).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

const RENDER_FLAGS_PRIMARY: usize = 0x076b_8fe0;
const RENDER_FLAGS_SHADOW: usize = 0x076b_8fe4;
const RT_QUEUE_GATE_BIT: u32 = 0x2000;

const DYNAMIC_DOWNSCALE_ACTIVE: usize = 0x078a_9ba4;
const LOD_STEP_INTERVALS: usize = 0x06c6_fa48; // 3 x f32: [1/30, 1/15, 1.5]
const SERIES_S_STEPS: [f32; 3] = [1.0 / 30.0, 1.0 / 15.0, 1.5];

const HALF_RATE_PATCH_AT: usize = 0x0377_4647;
const HALF_RATE_STOCK: [u8; 4] = [0x84, 0xc0, 0x75, 0x0a];

const DENSITY_FLOATS: [usize; 6] = [
    0x0a4a_7d14,
    0x0a4a_7d18,
    0x0a4a_7d1c,
    0x0a4a_7d20,
    0x0a4a_7d24,
    0x0a4a_7d28,
];

struct Config {
    perf_mode: bool,
    rt_gate_cut: bool,
    code_patches: bool,
    target_fps: u32,
}

fn config() -> &'static Config {
    static CFG: OnceLock<Config> = OnceLock::new();
    CFG.get_or_init(|| {
        let perf_mode = std::env::var_os("VICTORY_PERF_MODE").is_some_and(|v| v == "1");
        let rt_gate_cut = std::env::var("VICTORY_OPT_RT_GATE")
            .ok()
            .is_some_and(|v| v == "1");
        let code_patches = std::env::var("VICTORY_OPT_PATCHES")
            .ok()
            .map_or(perf_mode, |v| v == "1");
        let target_fps = std::env::var("VICTORY_ADAPTIVE_FPS")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|&f| (1..=240).contains(&f))
            .unwrap_or(if perf_mode { 45 } else { 0 });
        Config {
            perf_mode,
            rt_gate_cut,
            code_patches,
            target_fps,
        }
    })
}

fn peek<T: Copy>(addr: usize) -> Option<T> {
    let mut val = std::mem::MaybeUninit::<T>::zeroed();
    let mut read = 0usize;
    // SAFETY: kernel safely probes `addr` into stack storage; fails cleanly if unmapped.
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            addr as *const _,
            val.as_mut_ptr().cast(),
            std::mem::size_of::<T>(),
            &mut read,
        )
    };
    if ok != 0 && read == std::mem::size_of::<T>() {
        // SAFETY: `ReadProcessMemory` initialized all bytes of `val`.
        Some(unsafe { val.assume_init() })
    } else {
        None
    }
}

fn poke<T: Copy>(addr: usize, val: T) {
    if peek::<T>(addr).is_some() {
        // SAFETY: `peek` verified the page is readable and mapped in our image.
        unsafe { std::ptr::write_unaligned(addr as *mut T, val) };
    }
}

fn apply_code_patch(base: usize) {
    static PATCHED: AtomicBool = AtomicBool::new(false);
    if PATCHED.load(Ordering::Relaxed) {
        return;
    }
    let addr = base + HALF_RATE_PATCH_AT;
    let Some(bytes) = peek::<[u8; 4]>(addr) else {
        return;
    };
    if bytes == [0x84, 0xc0, 0xeb, 0x0a] {
        PATCHED.store(true, Ordering::Relaxed);
        return;
    }
    if bytes != HALF_RATE_STOCK {
        PATCHED.store(true, Ordering::Relaxed);
        return;
    }
    let mut old = 0u32;
    // SAFETY: modifying a verified 4-byte branch inside the loaded title image.
    let ok = unsafe { VirtualProtect(addr as *const _, 4, PAGE_EXECUTE_READWRITE, &mut old) };
    if ok != 0 {
        poke(addr + 2, 0xebu8);
        let mut dummy = 0u32;
        // SAFETY: restore original page protection.
        unsafe { VirtualProtect(addr as *const _, 4, old, &mut dummy) };
        PATCHED.store(true, Ordering::Relaxed);
        tracing::info!("victory-hle optimizer: patched FUN_143774630 to lightweight 0.5x tier");
    }
}

/// Runs periodically (~every 500 ms) from `trainer::tick` with negligible overhead.
pub(crate) fn tick(base: usize, no_npcs: bool) {
    let cfg = config();
    if !cfg.perf_mode && !cfg.rt_gate_cut && !cfg.code_patches && cfg.target_fps == 0 {
        return;
    }

    static LAST_RUN_MS: AtomicU32 = AtomicU32::new(0);
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    let elapsed_ms = EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u32;
    let prev_ms = LAST_RUN_MS.load(Ordering::Relaxed);
    if elapsed_ms.saturating_sub(prev_ms) < 500 {
        return;
    }
    if LAST_RUN_MS
        .compare_exchange(prev_ms, elapsed_ms, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        return;
    }

    if cfg.code_patches {
        apply_code_patch(base);
    }

    // Clear the secondary/RT queue gate bit `0x2000` once `FUN_141ca31f0` has initialized it.
    if cfg.rt_gate_cut {
        static LOGGED_RT: AtomicBool = AtomicBool::new(false);
        for off in [RENDER_FLAGS_PRIMARY, RENDER_FLAGS_SHADOW] {
            if let Some(flags) = peek::<u32>(base + off)
                && (flags & RT_QUEUE_GATE_BIT) != 0
            {
                poke(base + off, flags & !RT_QUEUE_GATE_BIT);
                if !LOGGED_RT.swap(true, Ordering::Relaxed) {
                    tracing::info!(
                        before = format_args!("{flags:#x}"),
                        after = format_args!("{:#x}", flags & !RT_QUEUE_GATE_BIT),
                        "victory-hle optimizer: cleared secondary RT queue gate bit (0x2000)"
                    );
                }
            }
        }
    }

    // Closed-loop adaptive governor driven by `victory_gpu::live_fps_tenths()`.
    if cfg.target_fps > 0 {
        static DENSITY_MILLI: AtomicU32 = AtomicU32::new(550);
        let live_tenths = victory_gpu::live_fps_tenths();
        if live_tenths > 0 {
            let target_tenths = cfg.target_fps * 10;
            let mut density = DENSITY_MILLI.load(Ordering::Relaxed);
            if live_tenths + 20 < target_tenths {
                density = density.saturating_sub(75).max(250);
                poke(base + DYNAMIC_DOWNSCALE_ACTIVE, 1u8);
                poke(base + LOD_STEP_INTERVALS, SERIES_S_STEPS);
            } else if live_tenths > target_tenths + 40 {
                density = (density + 50).min(850);
                if density >= 750 {
                    poke(base + DYNAMIC_DOWNSCALE_ACTIVE, 0u8);
                }
            }
            let prev = DENSITY_MILLI.swap(density, Ordering::Relaxed);
            if prev != density {
                tracing::info!(
                    live_fps = format_args!("{:.1}", f64::from(live_tenths) / 10.0),
                    target_fps = cfg.target_fps,
                    density = format_args!("{:.2}", f64::from(density) / 1000.0),
                    "victory-hle optimizer: adjusted adaptive simulation/LOD tier"
                );
            }
            if !no_npcs {
                let f = density as f32 / 1000.0;
                for off in DENSITY_FLOATS {
                    poke(base + off, f);
                }
            }
        } else if cfg.perf_mode && !no_npcs {
            for off in DENSITY_FLOATS {
                poke(base + off, 0.45f32);
            }
        }
    } else if cfg.perf_mode && !no_npcs {
        for off in DENSITY_FLOATS {
            poke(base + off, 0.45f32);
        }
    }
    let _ = Duration::from_millis(0);
}
