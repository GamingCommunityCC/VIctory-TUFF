//! The Swave mod menu's way in (`SwaveModMenu.exe`, apps/swave-menu): a
//! line-based command server on 127.0.0.1 (port [`PORT`]; this machine only)
//! that the external menu attaches to. Off with `VICTORY_MOD_MENU=0`.
//!
//! Commands, one a line, each answered with one line (`ok ...` or `err ...`):
//! - `hello`: the server's name and version;
//! - `status`: `ok fps=<rendered a second> async=<on|off|none> panel=<0|1> fpsline=<0|1>`;
//! - `set <VAR> <value>`: a live setting of the F1 menu's (`VICTORY_FPS_LINE`,
//!   `VICTORY_PANEL`, `VICTORY_MENU_FRAMEGEN`);
//! - `async on|off`: the title's compute work on the compute queue or not;
//! - `shot`: one picture of the next frame into Pictures\Swave Mod Menu;
//! - `cheat <n>`: one of the title's own debug cheats (see [`CHEATS`]), run on
//!   the title's input thread at its next input poll;
//! - `repeat <n> on|off`: that cheat again every half second (god mode is
//!   heal on repeat, never wanted is wanted-down on repeat);
//! - `wanted max|clear`: six stars, or none;
//! - `time <h> [m]`: the clock set; `freeze on|off`: the clock held or not;
//! - `weather <0-167>|natural`: one weather type kept, or the natural cycle;
//! - `money keep on|off`, `money set <n>`: purchases paid back, cash set;
//! - `become lucia|jason`: request the game's own story-character switch.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::Ordering;

/// The port the menu attaches to.
pub(crate) const PORT: u16 = 47823;

/// The external menu said hello: Insert is its key from then on (the built-in
/// trainer keeps F1).
static ATTACHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The title's debug cheats (`CHEAT<n>` notifications), by number: the
/// handler's offset from the image start (game_scarlett_master.exe,
/// preferred base 0x140000000) and what it does.
pub const CHEATS: [(u8, u32, &str); 13] = [
    (2, 0x0301_19e0, "heal, armor, clean"),
    (3, 0x0301_1bc0, "wanted level up"),
    (4, 0x0301_1c00, "wanted level down"),
    (6, 0x0301_1cb0, "next weather"),
    (7, 0x0301_1ce0, "vehicle 1"),
    (8, 0x0301_3300, "vehicle 2"),
    (9, 0x0301_3330, "vehicle 3"),
    (10, 0x0301_3360, "vehicle 4"),
    (11, 0x0301_33b0, "vehicle 5"),
    (12, 0x0301_33e0, "vehicle 6"),
    (13, 0x0301_3410, "vehicle 7"),
    (14, 0x0301_3440, "vehicle 8"),
    (15, 0x0301_3470, "vehicle 9"),
];

/// The title's clock setter `(hours, minutes, seconds)` (what loading a save
/// calls), by offset from the image start.
pub const SET_CLOCK: u32 = 0x01ab_9b20;
/// The title's "weather now and kept" `(type, flags)`.
pub const SET_WEATHER: u32 = 0x0237_1e60;
/// Weather types the title knows (its own bound for [`SET_WEATHER`]).
pub const WEATHER_TYPES: u32 = 168;
/// The kept weather (-1: the natural cycle) and the forced one (-1: none).
pub const WEATHER_KEPT: u32 = 0x0ab4_61cc;
pub const WEATHER_FORCED: u32 = 0x0ab4_6418;

/// What the title's input thread does for the menu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Job {
    /// The title function at this offset, with up to three integer arguments.
    Call(u32, [u64; 3]),
    /// A 32-bit value written at this offset.
    Write(u32, u32),
    /// The clock held where it is now (`true`) or let run.
    Freeze(bool),
    /// Cash kept from dropping (purchases paid back at once) or not.
    KeepMoney(bool),
    /// Cash set to this.
    SetMoney(i32),
    /// The game's registered story character ID.
    StorySwitch(u32),
    /// Removes worn clothing items (`tops_only` keeps lower garments & footwear).
    ClearClothes { tops_only: bool },
}

const STORY_CHARACTERS: [(&str, u32); 2] = [("lucia", 0xd058_819f), ("jason", 0x072b_3ff4)];

/// Whether cash is kept (as asked; the input thread does the keeping).
static MONEY_KEPT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Jobs asked for and not run yet.
static ASKED: std::sync::Mutex<Vec<Job>> = std::sync::Mutex::new(Vec::new());

/// Whether the clock is held (as asked; the input thread does the holding).
static FROZEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn ask(jobs: &[Job]) {
    ASKED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).extend_from_slice(jobs);
}

/// Cheats on repeat, with when each last ran.
static REPEATING: std::sync::Mutex<Vec<(u32, std::time::Instant)>> = std::sync::Mutex::new(Vec::new());

/// How often a cheat on repeat runs.
const EVERY: std::time::Duration = std::time::Duration::from_millis(500);

/// The cheats asked for since the last call, and those on repeat that are
/// due: the title's input poll runs them on its own thread.
pub fn take_jobs() -> Vec<Job> {
    let mut out = std::mem::take(&mut *ASKED.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
    let now = std::time::Instant::now();
    for (at, last) in REPEATING.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter_mut() {
        if now.duration_since(*last) >= EVERY {
            *last = now;
            out.push(Job::Call(*at, [0; 3]));
        }
    }
    out
}

/// The cheat numbers on repeat now.
fn repeating() -> Vec<u8> {
    let list = REPEATING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    CHEATS.iter().filter(|c| list.iter().any(|r| r.0 == c.1)).map(|c| c.0).collect()
}

pub(crate) fn attached() -> bool {
    ATTACHED.load(Ordering::Relaxed)
}

/// Starts the server, once (from the first title frame on).
pub(crate) fn start() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if std::env::var_os("VICTORY_MOD_MENU").is_some_and(|v| v == "0") {
            return;
        }
        let listener = match TcpListener::bind(("127.0.0.1", PORT)) {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!(error = %e, port = PORT, "the Swave mod menu's server did not start");
                return;
            }
        };
        tracing::info!(port = PORT, "the Swave mod menu can attach (127.0.0.1)");
        let spawned = std::thread::Builder::new().name("victory-mod-menu".into()).spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = std::thread::Builder::new().name("victory-mod-menu-client".into()).spawn(move || serve(stream));
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "no thread for the Swave mod menu's server");
        }
    });
}

fn serve(stream: TcpStream) {
    let Ok(mut out) = stream.try_clone() else { return };
    let reader = BufReader::new(stream);
    for line in reader.lines() {
        let Ok(line) = line else { return };
        let reply = answer(line.trim());
        if out.write_all(reply.as_bytes()).and_then(|()| out.write_all(b"\n")).is_err() {
            return;
        }
    }
}

/// The reply to one command.
pub(crate) fn answer(line: &str) -> String {
    let mut words = line.split_whitespace();
    match (words.next(), words.next(), words.next()) {
        (Some("hello"), ..) => {
            ATTACHED.store(true, Ordering::Relaxed);
            format!("ok VIctory-TUFF {}", env!("CARGO_PKG_VERSION"))
        }
        (Some("status"), ..) => {
            let fps = f64::from(super::METER_FPS_TENTHS.load(Ordering::Relaxed)) / 10.0;
            let compute = match super::host() {
                Some(h) if h.compute.is_some() => {
                    if super::two_queues::active() {
                        "on"
                    } else {
                        "off"
                    }
                }
                _ => "none",
            };
            let (line, panel) = super::menu::shown_now();
            let fg = if crate::streamline::framegen_live() { crate::streamline::shown_per_frame().to_string() } else { "none".to_owned() };
            let rep: Vec<String> = repeating().iter().map(u8::to_string).collect();
            let rep = if rep.is_empty() { "none".to_owned() } else { rep.join(",") };
            format!("ok fps={fps:.1} async={compute} panel={} fpsline={} fg={fg} repeat={rep} freeze={} money={}", u8::from(panel), u8::from(line), u8::from(FROZEN.load(Ordering::Relaxed)), u8::from(MONEY_KEPT.load(Ordering::Relaxed)))
        }
        (Some("set"), Some(var), value) => {
            const LIVE: [&str; 3] = ["VICTORY_FPS_LINE", "VICTORY_PANEL", "VICTORY_MENU_FRAMEGEN"];
            if !LIVE.contains(&var) {
                return format!("err {var} is not a live setting");
            }
            super::menu::set_live(var, value.unwrap_or(""));
            "ok".to_owned()
        }
        (Some("async"), Some(on @ ("on" | "off")), _) => {
            if super::host().is_none_or(|h| h.compute.is_none()) {
                return "err the compute queue is off in this run (VICTORY_ASYNC_QUEUE=1 starts it)".to_owned();
            }
            super::two_queues::set_active(on == "on");
            "ok".to_owned()
        }
        (Some("shot"), ..) => {
            crate::capture::ask_shot();
            "ok".to_owned()
        }
        (Some("cheat"), Some(n), _) => match CHEATS.iter().find(|c| n.parse() == Ok(c.0)) {
            Some(&(_, at, what)) => {
                ask(&[Job::Call(at, [0; 3])]);
                format!("ok {what}")
            }
            None => format!("err no cheat {n}"),
        },
        (Some("wanted"), Some(to @ ("max" | "clear")), _) => {
            // The cheats move one star at a time, within the title's 0-6.
            let at = if to == "max" { 0x0301_1bc0 } else { 0x0301_1c00 };
            ask(&[Job::Call(at, [0; 3]); 6]);
            format!("ok wanted {to}")
        }
        (Some("time"), Some(h), m) => match (h.parse::<u64>(), m.unwrap_or("0").parse::<u64>()) {
            (Ok(h), Ok(m)) if h < 24 && m < 60 => {
                ask(&[Job::Call(SET_CLOCK, [h, m, 0])]);
                if FROZEN.load(Ordering::Relaxed) {
                    // Held at the new time from now on.
                    ask(&[Job::Freeze(true)]);
                }
                format!("ok time {h:02}:{m:02}")
            }
            _ => "err time <0-23> [0-59]".to_owned(),
        },
        (Some("freeze"), Some(on @ ("on" | "off")), _) => {
            FROZEN.store(on == "on", Ordering::Relaxed);
            ask(&[Job::Freeze(on == "on")]);
            format!("ok freeze {on}")
        }
        (Some("money"), Some("keep"), Some(on @ ("on" | "off"))) => {
            MONEY_KEPT.store(on == "on", Ordering::Relaxed);
            ask(&[Job::KeepMoney(on == "on")]);
            format!("ok money keep {on}")
        }
        (Some("money"), Some("set"), Some(n)) => match n.parse::<i32>() {
            Ok(n) if n >= 0 => {
                ask(&[Job::SetMoney(n)]);
                if MONEY_KEPT.load(Ordering::Relaxed) {
                    ask(&[Job::KeepMoney(true)]);
                }
                format!("ok money {n}")
            }
            _ => "err money set <amount>".to_owned(),
        },
        (Some("become"), Some(name), None) => {
            let Some(&(_, id)) = STORY_CHARACTERS.iter().find(|(character, _)| *character == name) else {
                return "err become lucia|jason".to_owned();
            };
            ask(&[Job::StorySwitch(id)]);
            format!("ok requested story switch to {name}")
        }
        (Some("clothes"), Some("clear"), None) => {
            ask(&[Job::ClearClothes { tops_only: false }]);
            "ok clearing worn clothes".to_owned()
        }
        (Some("clothes"), Some("clear"), Some("tops")) => {
            ask(&[Job::ClearClothes { tops_only: true }]);
            "ok clearing top clothes".to_owned()
        }
        (Some("clothes"), ..) => "err clothes clear [tops]".to_owned(),
        (Some("possess" | "unpossess"), ..) => "err raw NPC possession disabled".to_owned(),
        (Some("weather"), Some("natural"), _) => {
            ask(&[Job::Write(WEATHER_KEPT, u32::MAX), Job::Write(WEATHER_FORCED, u32::MAX)]);
            "ok weather natural".to_owned()
        }
        (Some("weather"), Some(n), _) => match n.parse::<u32>() {
            Ok(n) if n < WEATHER_TYPES => {
                ask(&[Job::Call(SET_WEATHER, [u64::from(n), 0, 0])]);
                format!("ok weather {n}")
            }
            _ => format!("err weather natural|<0-{}>", WEATHER_TYPES - 1),
        },
        (Some("repeat"), Some(n), Some(on @ ("on" | "off"))) => match CHEATS.iter().find(|c| n.parse() == Ok(c.0)) {
            Some(&(_, at, what)) => {
                let mut list = REPEATING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                list.retain(|r| r.0 != at);
                if on == "on" {
                    let due = std::time::Instant::now().checked_sub(EVERY).unwrap_or_else(std::time::Instant::now);
                    list.push((at, due));
                }
                format!("ok {what} on repeat: {on}")
            }
            None => format!("err no cheat {n}"),
        },
        _ => format!("err unknown command: {line}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_answered() {
        assert!(answer("hello").starts_with("ok VIctory-TUFF"));
        assert!(answer("status").starts_with("ok fps="));
        assert!(answer("set VICTORY_SOMETHING 1").starts_with("err"));
        assert!(answer("fly").starts_with("err unknown"));
        assert!(answer("cheat 5").starts_with("err"));
        assert_eq!(answer("cheat 2"), "ok heal, armor, clean");
        assert_eq!(take_jobs(), vec![Job::Call(0x0301_19e0, [0; 3])]);
        assert!(answer("repeat 4 on").starts_with("ok"));
        assert!(answer("status").contains("repeat=4"));
        assert_eq!(take_jobs(), vec![Job::Call(0x0301_1c00, [0; 3])]);
        assert!(take_jobs().is_empty());
        assert!(answer("repeat 4 off").starts_with("ok"));
        assert_eq!(answer("time 7 30"), "ok time 07:30");
        assert_eq!(take_jobs(), vec![Job::Call(SET_CLOCK, [7, 30, 0])]);
        assert!(answer("time 24").starts_with("err"));
        assert_eq!(answer("weather 48"), "ok weather 48");
        assert!(answer("weather 168").starts_with("err"));
        answer("weather natural");
        answer("wanted max");
        assert_eq!(take_jobs().len(), 1 + 2 + 6);
        assert!(answer("freeze on").starts_with("ok"));
        assert!(answer("status").contains("freeze=1"));
        assert_eq!(take_jobs(), vec![Job::Freeze(true)]);
        answer("freeze off");
        take_jobs();
        assert_eq!(answer("money set 1000000"), "ok money 1000000");
        assert!(answer("money keep on").starts_with("ok"));
        assert!(answer("status").ends_with("money=1"));
        assert_eq!(take_jobs(), vec![Job::SetMoney(1_000_000), Job::KeepMoney(true)]);
        answer("money keep off");
        assert_eq!(take_jobs(), vec![Job::KeepMoney(false)]);
        assert_eq!(answer("possess"), "err raw NPC possession disabled");
        assert_eq!(answer("unpossess"), "err raw NPC possession disabled");
        assert!(answer("become other").starts_with("err"));
        assert!(take_jobs().is_empty());
        assert_eq!(answer("become lucia"), "ok requested story switch to lucia");
        assert_eq!(answer("become jason"), "ok requested story switch to jason");
        assert_eq!(take_jobs(), STORY_CHARACTERS.map(|(_, id)| Job::StorySwitch(id)));
        assert_eq!(answer("clothes clear"), "ok clearing worn clothes");
        assert_eq!(answer("clothes clear tops"), "ok clearing top clothes");
        assert!(answer("clothes bad").starts_with("err"));
        assert_eq!(
            take_jobs(),
            vec![Job::ClearClothes { tops_only: false }, Job::ClearClothes { tops_only: true }]
        );
    }
}
