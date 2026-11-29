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
//! - `shot`: one picture of the next frame into Pictures\Swave Mod Menu.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::Ordering;

/// The port the menu attaches to.
pub(crate) const PORT: u16 = 47823;

/// The external menu said hello: Insert is its key from then on (the built-in
/// trainer keeps F1).
static ATTACHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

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
            format!("ok fps={fps:.1} async={compute} panel={} fpsline={} fg={fg}", u8::from(panel), u8::from(line))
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
    }
}
