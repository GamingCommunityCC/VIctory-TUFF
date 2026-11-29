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
//!   heal on repeat, never wanted is wanted-down on repeat).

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

/// Cheats asked for and not run yet (handler offsets).
static ASKED: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

/// Cheats on repeat, with when each last ran.
static REPEATING: std::sync::Mutex<Vec<(u32, std::time::Instant)>> = std::sync::Mutex::new(Vec::new());

/// How often a cheat on repeat runs.
const EVERY: std::time::Duration = std::time::Duration::from_millis(500);

/// The cheats asked for since the last call, and those on repeat that are
/// due: the title's input poll runs them on its own thread.
pub fn take_cheats() -> Vec<u32> {
    let mut out = std::mem::take(&mut *ASKED.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
    let now = std::time::Instant::now();
    for (at, last) in REPEATING.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter_mut() {
        if now.duration_since(*last) >= EVERY {
            *last = now;
            out.push(*at);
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
            format!("ok fps={fps:.1} async={compute} panel={} fpsline={} fg={fg} repeat={rep}", u8::from(panel), u8::from(line))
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
                ASKED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(at);
                format!("ok {what}")
            }
            None => format!("err no cheat {n}"),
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
    use super::answer;

    #[test]
    fn commands_are_answered() {
        assert!(answer("hello").starts_with("ok VIctory-TUFF"));
        assert!(answer("status").starts_with("ok fps="));
        assert!(answer("set VICTORY_SOMETHING 1").starts_with("err"));
        assert!(answer("fly").starts_with("err unknown"));
        assert!(answer("cheat 5").starts_with("err"));
        assert_eq!(answer("cheat 2"), "ok heal, armor, clean");
        assert_eq!(super::take_cheats(), vec![0x0301_19e0]);
        assert!(answer("repeat 4 on").starts_with("ok"));
        assert!(answer("status").ends_with("repeat=4"));
        assert_eq!(super::take_cheats(), vec![0x0301_1c00]);
        assert!(super::take_cheats().is_empty());
        assert!(answer("repeat 4 off").starts_with("ok"));
    }
}
