//! The link to the game's command server (127.0.0.1:47823): a thread of its
//! own keeps it, asks for the game's state twice a second and sends what the
//! menu asks for, so the menu never waits on the game.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Mutex;
use std::time::Duration;

const ADDRESS: ([u8; 4], u16) = ([127, 0, 0, 1], 47823);

/// What the menu knows of the game.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub attached: bool,
    pub fps: f32,
    /// `None`: the run has no compute queue.
    pub async_on: Option<bool>,
    pub panel: bool,
    pub fps_line: bool,
    /// Frames shown per rendered one, `None`: frame generation cannot change in this run.
    pub frame_gen: Option<u32>,
    /// Cheats the game runs on repeat (god mode, never wanted).
    pub repeat: Vec<u8>,
    /// The clock held.
    pub freeze: bool,
    /// Cash kept from dropping.
    pub money: bool,
    /// The game's answer to the last command, if it was an error.
    pub error: Option<String>,
}

static STATE: Mutex<State> = Mutex::new(State {
    attached: false,
    fps: 0.0,
    async_on: None,
    panel: false,
    fps_line: false,
    frame_gen: None,
    repeat: Vec::new(),
    freeze: false,
    money: false,
    error: None,
});
static QUEUE: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

pub fn state() -> State {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Sends `command` as soon as the game is attached.
pub fn send(command: String) {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push_back(command);
}

/// Parses `ok fps=.. async=.. panel=.. fpsline=..`.
pub fn parse_status(line: &str, state: &mut State) -> bool {
    let Some(rest) = line.strip_prefix("ok ") else { return false };
    for word in rest.split_whitespace() {
        match word.split_once('=') {
            Some(("fps", v)) => state.fps = v.parse().unwrap_or(0.0),
            Some(("async", v)) => {
                state.async_on = match v {
                    "on" => Some(true),
                    "off" => Some(false),
                    _ => None,
                }
            }
            Some(("panel", v)) => state.panel = v == "1",
            Some(("fpsline", v)) => state.fps_line = v == "1",
            Some(("fg", v)) => state.frame_gen = v.parse().ok(),
            Some(("freeze", v)) => state.freeze = v == "1",
            Some(("money", v)) => state.money = v == "1",
            Some(("repeat", v)) => state.repeat = v.split(',').filter_map(|n| n.parse().ok()).collect(),
            _ => {}
        }
    }
    true
}

fn ask(stream: &mut TcpStream, reader: &mut BufReader<TcpStream>, command: &str) -> Option<String> {
    stream.write_all(command.as_bytes()).ok()?;
    stream.write_all(b"\n").ok()?;
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    (!line.is_empty()).then(|| line.trim().to_owned())
}

pub fn start() {
    let _ = std::thread::Builder::new().name("swave-link".into()).spawn(|| {
        let address = SocketAddr::from(ADDRESS);
        loop {
            let Ok(mut stream) = TcpStream::connect_timeout(&address, Duration::from_millis(500)) else {
                STATE.lock().unwrap_or_else(|e| e.into_inner()).attached = false;
                std::thread::sleep(Duration::from_secs(1));
                continue;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
            let Ok(clone) = stream.try_clone() else { continue };
            let mut reader = BufReader::new(clone);
            if ask(&mut stream, &mut reader, "hello").is_none() {
                continue;
            }
            loop {
                let pending: Vec<String> = QUEUE.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect();
                let mut failed = false;
                for command in pending {
                    match ask(&mut stream, &mut reader, &command) {
                        Some(reply) => {
                            let error = reply.strip_prefix("err ").map(str::to_owned);
                            STATE.lock().unwrap_or_else(|e| e.into_inner()).error = error;
                        }
                        None => failed = true,
                    }
                }
                let mut fresh = state();
                match ask(&mut stream, &mut reader, "status") {
                    Some(line) if !failed && parse_status(&line, &mut fresh) => {
                        fresh.attached = true;
                        *STATE.lock().unwrap_or_else(|e| e.into_inner()) = fresh;
                    }
                    _ => break,
                }
                std::thread::sleep(Duration::from_millis(300));
            }
            STATE.lock().unwrap_or_else(|e| e.into_inner()).attached = false;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_is_read() {
        let mut s = State::default();
        assert!(parse_status("ok fps=17.5 async=off panel=1 fpsline=0", &mut s));
        assert_eq!((s.fps, s.async_on, s.panel, s.fps_line), (17.5, Some(false), true, false));
        assert!(!parse_status("err no", &mut s));
    }
}
