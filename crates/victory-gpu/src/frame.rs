//! Frame pacing: the title sets a frame interval and waits for each frame
//! to begin. Ours is a clock started by the first interval set, ticking
//! once per interval; the token is the frame number. Each event kind
//! (origin, vblank, flip) happens once per tick, so two waits for the same
//! kind never end on the same tick: the title polls the origin
//! with "token on time-out" (starting its next frame at once) and is paced
//! by a blocking wait for the flip before each present.
//!
//! shortcut: event offsets are ignored (every event is at the tick); tie
//! the clock to presentation if a title paces by them.
//!
//! `VICTORY_FRAME_INTERVAL_MS=<ms>` ticks at that interval whatever the
//! title sets (16.667: 60 a second; 0: no wait at all, every wait ends at
//! once); unset, the title's interval as before. The loader gives the title
//! the matching frame rate too (`victory_loader::frame_rate`), as the title
//! would otherwise keep to its 30 with a limiter of its own.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::object::{HRESULT, S_FALSE, S_OK, This};

/// What a wait returns when its time is up first.
const TIMEOUT: HRESULT = S_FALSE;
/// The frame-origin event: the one that starts frames and makes tokens.
const ORIGIN: u32 = 0;
/// Make the frame's token even if the wait times out (the title starts the
/// frame early).
const TOKEN_ON_TIMEOUT: u32 = 2;
const SIXTIETH: Duration = Duration::from_micros(16_667);

/// `VICTORY_FRAME_INTERVAL_MS`: the interval asked for in place of the
/// title's (zero: no wait). Read once.
fn asked() -> Option<Duration> {
    static ASKED: std::sync::OnceLock<Option<Duration>> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| {
        let spec = std::env::var("VICTORY_FRAME_INTERVAL_MS").ok()?;
        let ms = parse_ms(&spec);
        match ms {
            Some(d) => tracing::info!(interval = ?d, "frame interval of ours in place of the title's (VICTORY_FRAME_INTERVAL_MS)"),
            None => tracing::warn!(spec, "VICTORY_FRAME_INTERVAL_MS: expected milliseconds from 0 to 1000; the title's interval kept"),
        }
        ms
    })
}

/// `16.667` → 16,667 us; 0 → zero; negative, more than a second or not a
/// number → `None`.
fn parse_ms(spec: &str) -> Option<Duration> {
    let ms = spec.trim().parse::<f64>().ok().filter(|ms| ms.is_finite() && (0.0..=1000.0).contains(ms))?;
    Some(Duration::from_nanos((ms * 1e6).round() as u64))
}

struct Clock {
    start: Instant,
    interval: Duration,
    /// The tick number at `start` (ticks go on across interval changes).
    first: u64,
}

static CLOCK: Mutex<Option<Clock>> = Mutex::new(None);
static FRAME: AtomicU64 = AtomicU64::new(0);

fn clock() -> std::sync::MutexGuard<'static, Option<Clock>> {
    CLOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// `VICTORY_FRAME_INTERVAL_US=<n>`: frames begin every `n` microseconds
/// whatever interval the title sets (16667: 60 a second, 8333: 120, 1000:
/// as fast as frames are made). The title sets 33,333 us (30 a second)
/// against the 60 Hz mode it is offered; it times its own frames with the
/// performance counter, so a shorter interval is a higher frame rate, not a
/// faster game. Values outside 1,000..=1,000,000 are ignored.
fn interval_override() -> Option<Duration> {
    static OVERRIDE: std::sync::OnceLock<Option<Duration>> = std::sync::OnceLock::new();
    *OVERRIDE.get_or_init(|| {
        let us = std::env::var("VICTORY_FRAME_INTERVAL_US").ok()?.trim().parse::<u64>().ok()?;
        let interval = (1_000..=1_000_000).contains(&us).then(|| Duration::from_micros(us));
        match interval {
            Some(interval) => tracing::info!(?interval, "VICTORY_FRAME_INTERVAL_US: frame interval overridden"),
            None => tracing::warn!(us, "VICTORY_FRAME_INTERVAL_US outside 1000..=1000000: ignored"),
        }
        interval
    })
}

/// Device method: a frame every `length` microseconds. The period is how
/// many intervals a frame may take to reach the display (pipeline depth),
/// not part of the rate.
pub(crate) extern "system" fn set_interval(
    _: This,
    _output: This,
    length: u32,
    period: u32,
    flags: u32,
) -> HRESULT {
    let asked_by_title = match length {
        0 => SIXTIETH,
        us => Duration::from_micros(u64::from(us)),
    };
    // VICTORY_FRAME_INTERVAL_MS (with the title's own rate patched to match)
    // first, then VICTORY_FRAME_INTERVAL_US (our clock alone).
    let interval = asked().or_else(interval_override).unwrap_or(asked_by_title);
    tracing::info!(?interval, title = ?asked_by_title, period, flags, "frame interval");
    // A new interval starts from now, after the last tick handed out.
    let first = LAST
        .iter()
        .map(|t| t.load(Ordering::Relaxed))
        .max()
        .unwrap_or(0);
    *clock() = Some(Clock {
        start: Instant::now(),
        interval,
        first,
    });
    S_OK
}

/// Device method: events are scheduled at every tick.
pub(crate) extern "system" fn schedule(
    _: This,
    _kind: u32,
    _offset: u32,
    _list: *const u8,
    _flags: u32,
) -> HRESULT {
    S_OK
}

/// Frames begun so far (frame waits that ended).
pub(crate) fn current() -> u64 {
    FRAME.load(Ordering::Relaxed)
}

/// For tests of what is done once a frame.
#[cfg(test)]
pub(crate) fn test_advance() {
    FRAME.fetch_add(1, Ordering::Relaxed);
}

/// Per event kind (origin, vblank, flip and later kinds): the last tick a
/// wait for it ended on.
static LAST: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn last(kind: u32) -> &'static AtomicU64 {
    &LAST[(kind as usize).min(LAST.len() - 1)]
}

/// The next tick after now and after the last one a wait for `kind` ended
/// on (an event happens once per tick: a wait woken a little early must not
/// let the next one end on the same tick), and how long until it.
fn next_tick(kind: u32) -> (u64, Duration) {
    let mut clock = clock();
    let c = clock.get_or_insert_with(|| Clock {
        start: Instant::now(),
        interval: asked().or_else(interval_override).unwrap_or(SIXTIETH),
        first: 0,
    });
    if c.interval.is_zero() {
        // No wait: every wait ends at once, on a tick of its own.
        let tick = last(kind).load(Ordering::Relaxed) + 1;
        return (tick, Duration::ZERO);
    }
    let elapsed = c.start.elapsed().as_nanos();
    let interval = c.interval.as_nanos().max(1);
    let tick =
        (c.first + (elapsed / interval + 1) as u64).max(last(kind).load(Ordering::Relaxed) + 1);
    let at = u128::from(tick - c.first) * interval;
    (
        tick,
        Duration::from_nanos(at.saturating_sub(elapsed) as u64),
    )
}

/// Device method: blocks until the next tick (or the time-out); an origin
/// wait then hands out the new frame's token. Other events keep the token
/// the title passes. Ticks are absolute (start plus whole intervals), so
/// lateness never accumulates.
pub(crate) extern "system" fn wait(
    _: This,
    kind: u32,
    timeout_ms: u32,
    _list: *const u8,
    flags: u32,
    token: *mut u64,
) -> HRESULT {
    let origin = kind == ORIGIN;
    let (mut tick, mut wait) = next_tick(kind);
    let limit = Duration::from_millis(u64::from(timeout_ms));
    // A blocking wait for an event that has happened since the last wait
    // for it ended (a frame took longer than a tick) ends at once, on the
    // tick that passed: sleeping on to the next one cost 17 ms of every
    // 730 ms frame (run 58: "2.0 frame waits sleeping 16.8 ms"). Polls (a
    // time-out shorter than a tick) answer as before.
    // `VICTORY_LATE_WAITS=1` sleeps to the next tick, as before.
    static SLEEP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*SLEEP.get_or_init(|| std::env::var_os("VICTORY_LATE_WAITS").is_some_and(|v| v == "1"))
        && limit >= wait
        && tick > last(kind).load(Ordering::Relaxed) + 1
    {
        tick -= 1;
        wait = Duration::ZERO;
    }
    let _called = crate::timeline::span("the title's frame wait");
    let hr = if wait > limit {
        std::thread::sleep(limit);
        TIMEOUT
    } else {
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
        last(kind).fetch_max(tick, Ordering::Relaxed);
        S_OK
    };
    #[cfg(all(windows, feature = "diagnostics"))]
    {
        use crate::copystat::{C, add};
        add(C::PaceWaits, 1);
        add(C::PaceUs, wait.min(limit).as_micros() as u64);
    }
    // A frame begun on a time-out takes no tick: its flip still does.
    if origin && (hr == S_OK || flags & TOKEN_ON_TIMEOUT != 0) {
        // Tokens count frames (consecutive), not ticks.
        let frame = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
        pacing::frame();
        pace::begun();
        if !token.is_null() {
            // SAFETY: checked non-null; the title passes its token.
            unsafe { token.write(frame) };
        }
    }
    #[cfg(feature = "diagnostics")]
    tracing::debug!(
        kind,
        timeout_ms,
        flags,
        hr,
        tick,
        wait_us = wait.as_micros() as u64,
        frame = current(),
        "frame wait"
    );
    hr
}

/// How even the frames are (`VICTORY_TIMER_LOG=1`): the times between frame
/// beginnings, logged every 5 s by bands, with the pairs of a short frame
/// next to a long one (a 16/33 alternation shows as many of them).
mod pace {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// Upper edges of the bands, in milliseconds (the last band is open).
    const BANDS: [f64; 6] = [12.0, 20.0, 28.0, 38.0, 55.0, 70.0];

    struct Stats {
        since: Instant,
        last: Option<Instant>,
        last_ms: f64,
        bands: [u32; 7],
        sum_ms: f64,
        max_ms: f64,
        n: u32,
        alternations: u32,
    }

    static STATS: Mutex<Option<Stats>> = Mutex::new(None);

    fn on() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var("VICTORY_TIMER_LOG").is_ok_and(|v| v.trim() == "1"))
    }

    pub(super) fn begun() {
        if !on() {
            return;
        }
        let now = Instant::now();
        let mut stats = STATS.lock().unwrap_or_else(|e| e.into_inner());
        let s = stats.get_or_insert_with(|| Stats {
            since: now,
            last: None,
            last_ms: 0.0,
            bands: [0; 7],
            sum_ms: 0.0,
            max_ms: 0.0,
            n: 0,
            alternations: 0,
        });
        if let Some(last) = s.last.replace(now) {
            let ms = (now - last).as_secs_f64() * 1e3;
            let band = BANDS.iter().position(|&edge| ms < edge).unwrap_or(BANDS.len());
            s.bands[band] += 1;
            s.sum_ms += ms;
            s.max_ms = s.max_ms.max(ms);
            if s.n > 0 && (ms < 20.0 && s.last_ms > 28.0 || ms > 28.0 && s.last_ms < 20.0) {
                s.alternations += 1;
            }
            s.last_ms = ms;
            s.n += 1;
        }
        if now - s.since >= Duration::from_secs(5) && s.n > 0 {
            tracing::info!(
                frames = s.n,
                mean_ms = format_args!("{:.2}", s.sum_ms / f64::from(s.n)),
                max_ms = format_args!("{:.1}", s.max_ms),
                bands = ?s.bands,
                alternations = s.alternations,
                "frame pacing: times between frame beginnings (bands <12, <20, <28, <38, <55, <70, more ms)"
            );
            s.since = now;
            s.bands = [0; 7];
            s.sum_ms = 0.0;
            s.max_ms = 0.0;
            s.n = 0;
            s.alternations = 0;
        }
    }
}

/// Device method: no statistics are kept, so none are returned.
pub(crate) extern "system" fn statistics(
    _: This,
    _token: u64,
    _kinds: u32,
    count: *mut u32,
    _out: *mut u8,
) -> HRESULT {
    if !count.is_null() {
        // SAFETY: checked non-null.
        unsafe { count.write(0) };
    }
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_reads_milliseconds() {
        assert_eq!(parse_ms("16.667"), Some(Duration::from_micros(16_667)));
        assert_eq!(parse_ms(" 8.333 "), Some(Duration::from_micros(8_333)));
        assert_eq!(parse_ms("0"), Some(Duration::ZERO));
        assert_eq!(parse_ms("-1"), None);
        assert_eq!(parse_ms("1001"), None);
        assert_eq!(parse_ms("NaN"), None);
        assert_eq!(parse_ms("fast"), None);
    }

    #[test]
    fn waits_end_on_ticks_and_count_frames() {
        let null = std::ptr::null();
        assert_eq!(set_interval(null, null, 2_000, 1, 0), S_OK);
        let mut first = 0;
        assert_eq!(wait(null, 0, 1_000, std::ptr::null(), 0, &mut first), S_OK);
        let before = Instant::now();
        let mut second = 0;
        assert_eq!(wait(null, 0, 1_000, std::ptr::null(), 0, &mut second), S_OK);
        assert!(second > first);
        // At the tick, not at the time-out (a busy PC may wake it late).
        assert!(before.elapsed() <= Duration::from_millis(500));
        assert_eq!(wait(null, 0, 0, std::ptr::null(), 0, &mut second), TIMEOUT);
        // Tokens count frames, a frame started early on a time-out too.
        let mut early = 0;
        let flags = TOKEN_ON_TIMEOUT;
        assert_eq!(
            wait(null, 0, 0, std::ptr::null(), flags, &mut early),
            TIMEOUT
        );
        let mut next = 0;
        assert_eq!(wait(null, 0, 1_000, std::ptr::null(), 0, &mut next), S_OK);
        assert!(early == second + 1 && next == early + 1);
        assert!(LAST[0].load(Ordering::Relaxed) >= 2);

        // The title's loop (the clock is global, so in the same test): an
        // origin poll that times out (and starts the frame), then a
        // blocking flip wait. Each flip takes its own tick.
        const FLIP: u32 = 2;
        // (The ticks are far apart, and it may take a few tries: a busy PC
        // wakes a wait tens of milliseconds late at times.)
        assert_eq!(set_interval(null, null, 60_000, 3, 0), S_OK);
        let mut token = 0;
        let mut four = || -> Vec<u64> {
            (0..4)
                .map(|_| {
                    let _ = wait(null, 0, 0, std::ptr::null(), TOKEN_ON_TIMEOUT, &mut token);
                    assert_eq!(
                        wait(null, FLIP, u32::MAX, std::ptr::null(), 0, &mut token),
                        S_OK
                    );
                    LAST[2].load(Ordering::Relaxed)
                })
                .collect()
        };
        let mut flips = four();
        for _ in 0..10 {
            if flips.windows(2).all(|w| w[1] == w[0] + 1) {
                break;
            }
            flips = four();
        }
        assert!(flips.windows(2).all(|w| w[1] == w[0] + 1), "{flips:?}");
        // Even when a flip wait begins on the tick another just ended on.
        let (tick, _) = next_tick(FLIP);
        assert!(tick > flips[3]);
    }
}

/// What a frame spent waiting on, for the slow-frame report of [`pacing`]:
/// new memory made resident and mapped ([`crate::host::resident`],
/// [`crate::host::mapped`]) and pipelines loaded or compiled, each counted on
/// all threads and on the title's frame thread (the one that waits for the
/// frame's origin) apart.
pub(crate) mod spike {
    use std::cell::Cell;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    /// What is counted.
    #[derive(Clone, Copy)]
    pub(crate) enum K {
        Resident = 0,
        Mapped = 1,
        Pipeline = 2,
    }
    pub(crate) const KINDS: usize = 3;

    /// `[kind][0: all threads, 1: the frame thread][0: times, 1: µs]`.
    static AT: [[[AtomicU64; 2]; 2]; KINDS] = [const { [const { [const { AtomicU64::new(0) }; 2] }; 2] }; KINDS];

    thread_local!(static FRAME_THREAD: Cell<bool> = const { Cell::new(false) });

    pub(crate) fn on() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var_os("VICTORY_SLOW_FRAMES").is_none_or(|v| v != "0"))
    }

    /// The calling thread is the one frames are counted on.
    pub(super) fn mark_frame_thread() {
        FRAME_THREAD.with(|c| c.set(true));
    }

    pub(crate) fn add(k: K, us: u64) {
        if !on() {
            return;
        }
        let at = &AT[k as usize];
        at[0][0].fetch_add(1, Relaxed);
        at[0][1].fetch_add(us, Relaxed);
        if FRAME_THREAD.with(Cell::get) {
            at[1][0].fetch_add(1, Relaxed);
            at[1][1].fetch_add(us, Relaxed);
        }
    }

    /// The counts since the last take, zeroed.
    pub(super) fn take() -> [[[u64; 2]; 2]; KINDS] {
        let mut out = [[[0; 2]; 2]; KINDS];
        for (k, at) in AT.iter().enumerate() {
            for t in 0..2 {
                for v in 0..2 {
                    out[k][t][v] = at[t][v].swap(0, Relaxed);
                }
            }
        }
        out
    }

    /// The process's page faults so far (soft and hard: Windows counts both).
    pub(super) fn page_faults() -> u64 {
        use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let mut c = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
        // SAFETY: our own process and a sized structure.
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
        u64::from(c.PageFaultCount)
    }
}

/// The title's frame times and how even they are: every 10 s the average
/// frame rate, the 10 % low and the 1 % low (the rate of the average of the
/// slowest tenth and hundredth of the frames), and the longest frame. Only
/// frames that drew the world count, by the time between origin waits.
pub(crate) mod pacing {
    use std::sync::Mutex;
    use std::time::Instant;

    struct Window {
        last: Option<Instant>,
        started: Option<Instant>,
        ms: Vec<f32>,
        /// Page faults at the last frame.
        faults: u64,
        /// Sums over the window's frames of what [`super::spike`] took:
        /// `[kind][thread][times, µs]`, and page faults.
        sum: [[[u64; 2]; 2]; super::spike::KINDS],
        sum_faults: u64,
        /// Slow frames reported in this window.
        told: u32,
    }

    static WINDOW: Mutex<Window> = Mutex::new(Window {
        last: None,
        started: None,
        ms: Vec::new(),
        faults: 0,
        sum: [[[0; 2]; 2]; super::spike::KINDS],
        sum_faults: 0,
        told: 0,
    });

    /// A frame at least this long is reported with what it waited on
    /// (`VICTORY_SLOW_FRAME_MS`, 150 by default).
    fn slow_ms() -> f32 {
        static MS: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
        *MS.get_or_init(|| std::env::var("VICTORY_SLOW_FRAME_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(150.0))
    }

    /// `n waits µs` as `n in x ms (m in y ms on the frame thread)`.
    fn said(at: [[u64; 2]; 2]) -> String {
        format!(
            "{} in {:.1} ms ({} in {:.1} ms on the frame thread)",
            at[0][0],
            at[0][1] as f64 / 1e3,
            at[1][0],
            at[1][1] as f64 / 1e3
        )
    }

    pub(crate) fn frame() {
        crate::host::two_queues::ab_frame(crate::draw::drawn());
        crate::host::modmenu::start();
        let now = Instant::now();
        let spikes = super::spike::on();
        let mut w = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        if spikes {
            super::spike::mark_frame_thread();
        }
        let (took, faults) = if spikes {
            let f = super::spike::page_faults();
            let d = f.saturating_sub(w.faults);
            w.faults = f;
            (super::spike::take(), d)
        } else {
            Default::default()
        };
        if let Some(last) = w.last.replace(now) {
            let ms = now.duration_since(last).as_secs_f32() * 1e3;
            // (menus, loading and pauses longer than 2 s are not play)
            if ms < 2000.0 {
                w.ms.push(ms);
                if spikes {
                    for (k, at) in took.iter().enumerate() {
                        for t in 0..2 {
                            for v in 0..2 {
                                w.sum[k][t][v] += at[t][v];
                            }
                        }
                    }
                    w.sum_faults += faults;
                    if ms >= slow_ms() && w.told < 30 {
                        w.told += 1;
                        use super::spike::K;
                        tracing::info!(
                            "slow frame of {ms:.0} ms (VICTORY_SLOW_FRAMES): new memory made resident {}; new card memory mapped {}; pipelines loaded or made {}; page faults {faults}",
                            said(took[K::Resident as usize]),
                            said(took[K::Mapped as usize]),
                            said(took[K::Pipeline as usize]),
                        );
                    }
                }
            }
        }
        let started = *w.started.get_or_insert(now);
        if now.duration_since(started).as_secs() < 10 {
            return;
        }
        let mut ms = std::mem::take(&mut w.ms);
        w.started = Some(now);
        let sum = std::mem::take(&mut w.sum);
        let sum_faults = std::mem::take(&mut w.sum_faults);
        let told = std::mem::take(&mut w.told);
        drop(w);
        if ms.len() < 20 {
            return;
        }
        if spikes {
            use super::spike::K;
            let n = ms.len() as f64;
            let per = |at: [[u64; 2]; 2]| {
                format!(
                    "{:.2} in {:.2} ms ({:.2} in {:.2} ms on the frame thread)",
                    at[0][0] as f64 / n,
                    at[0][1] as f64 / n / 1e3,
                    at[1][0] as f64 / n,
                    at[1][1] as f64 / n / 1e3
                )
            };
            tracing::info!(
                "an average frame of the last 10 s (VICTORY_SLOW_FRAMES), to set the slow frames against: new memory made resident {}; new card memory mapped {}; pipelines loaded or made {}; page faults {:.0}; slow frames told {told}",
                per(sum[K::Resident as usize]),
                per(sum[K::Mapped as usize]),
                per(sum[K::Pipeline as usize]),
                sum_faults as f64 / n,
            );
        }
        ms.sort_unstable_by(|a, b| b.total_cmp(a));
        let rate = |slice: &[f32]| 1000.0 * slice.len() as f32 / slice.iter().sum::<f32>().max(1e-3);
        let n = ms.len();
        let tenth = &ms[..(n / 10).max(1)];
        let hundredth = &ms[..(n / 100).max(1)];
        let over = |limit: f32| ms.iter().filter(|&&m| m > limit).count();
        tracing::info!(
            frames = n,
            "frame pacing, last 10 s: {:.1} fps average, 10% low {:.1}, 1% low {:.1}, longest frame {:.0} ms; frames over 50 ms {}, over 100 ms {}",
            rate(&ms),
            rate(tenth),
            rate(hundredth),
            ms[0],
            over(50.0),
            over(100.0)
        );
    }
}
