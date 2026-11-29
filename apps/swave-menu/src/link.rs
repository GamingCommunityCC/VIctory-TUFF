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
    /// Active trainer feature bitmask (`Feature::bit()`).
    pub toggles: u32,
    /// Relationship lock preset (`0..=5`).
    pub rel_mode: u8,
    /// Criminal profile lock preset (`0..=6`).
    pub crim_mode: u8,
    /// Live appearance items `(hex_id, label, worn, remembered)`.
    pub clothes: Vec<(String, String, bool, bool)>,
    /// Filtered vehicle list `(hex64, label)`.
    pub vehicles: Vec<(String, String)>,
    /// Filtered weapon list `(hex32, label)`.
    pub weapons: Vec<(String, String)>,
    /// Saved people `(slot_idx, label)`.
    pub people: Vec<(usize, String)>,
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
    toggles: 1 << 11,
    rel_mode: 0,
    crim_mode: 0,
    clothes: Vec::new(),
    vehicles: Vec::new(),
    weapons: Vec::new(),
    people: Vec::new(),
    error: None,
});
static QUEUE: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
static LIST_WANT: Mutex<(String, String, String)> = Mutex::new((String::new(), String::new(), String::new()));

pub fn state() -> State {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Sends `command` as soon as the game is attached.
pub fn send(command: String) {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push_back(command);
}

/// Sets the search filter for `clothes`, `vehicles`, or `weapons`.
pub fn set_filter(kind: &str, filter: &str) {
    let mut want = LIST_WANT.lock().unwrap_or_else(|e| e.into_inner());
    match kind {
        "clothes" => want.0 = filter.to_owned(),
        "vehicles" => want.1 = filter.to_owned(),
        "weapons" => want.2 = filter.to_owned(),
        _ => {}
    }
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
            Some(("toggles", v)) => state.toggles = u32::from_str_radix(v, 16).unwrap_or(state.toggles),
            Some(("rel", v)) => state.rel_mode = v.parse().unwrap_or(0),
            Some(("crim", v)) => state.crim_mode = v.parse().unwrap_or(0),
            _ => {}
        }
    }
    true
}

fn parse_clothes_list(line: &str) -> Vec<(String, String, bool, bool)> {
    let Some(rest) = line.strip_prefix("ok") else { return Vec::new() };
    rest.trim_start()
        .split('\t')
        .filter(|s| !s.is_empty())
        .filter_map(|rec| {
            let mut p = rec.splitn(4, '|');
            Some((p.next()?.to_owned(), p.next()?.to_owned(), p.next()? == "1", p.next()? == "1"))
        })
        .collect()
}

fn parse_pair_list(line: &str) -> Vec<(String, String)> {
    let Some(rest) = line.strip_prefix("ok") else { return Vec::new() };
    rest.trim_start()
        .split('\t')
        .filter(|s| !s.is_empty())
        .filter_map(|rec| {
            let (id, name) = rec.split_once('|')?;
            Some((id.to_owned(), name.to_owned()))
        })
        .collect()
}

fn parse_people_list(line: &str) -> Vec<(usize, String)> {
    let Some(rest) = line.strip_prefix("ok") else { return Vec::new() };
    rest.trim_start()
        .split('\t')
        .filter(|s| !s.is_empty())
        .filter_map(|rec| {
            let mut p = rec.splitn(3, '|');
            Some((p.next()?.parse().ok()?, p.next()?.to_owned()))
        })
        .collect()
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
                        let (cf, vf, wf) = LIST_WANT.lock().unwrap_or_else(|e| e.into_inner()).clone();
                        let q = |kind: &str, f: &str| {
                            if f.is_empty() { format!("list {kind}") } else { format!("list {kind} {f}") }
                        };
                        if let Some(l) = ask(&mut stream, &mut reader, &q("clothes", &cf)) {
                            fresh.clothes = parse_clothes_list(&l);
                        }
                        if let Some(l) = ask(&mut stream, &mut reader, &q("vehicles", &vf)) {
                            fresh.vehicles = parse_pair_list(&l);
                        }
                        if let Some(l) = ask(&mut stream, &mut reader, &q("weapons", &wf)) {
                            fresh.weapons = parse_pair_list(&l);
                        }
                        if let Some(l) = ask(&mut stream, &mut reader, "list people") {
                            fresh.people = parse_people_list(&l);
                        }
                        *STATE.lock().unwrap_or_else(|e| e.into_inner()) = fresh;
                    }
                    _ => break,
                }
                std::thread::sleep(Duration::from_millis(250));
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
